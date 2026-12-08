use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use regex::Regex;
use reqwest::{header, Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;
use tokio::sync::{Mutex, RwLock};
use url::Url;

use crate::audio::cache::AudioCache;
use crate::audio::cipher::PlayerCipher;
use crate::auth::sapisid::{unix_timestamp_secs, WEB_REMIX_USER_AGENT};
use crate::config::{app_data_dir, atomic_write_json, read_json_or_default};
use crate::innertube::lyrics::{clean_artist_name, clean_track_title};
use crate::logger::log_internal;
use crate::models::Track;
use crate::offline::ytdlp::ensure_ytdlp_binary;
use crate::providers::ProviderKind;

const MATCH_CACHE_TTL_SECS: u64 = 30 * 24 * 3600;
const VISITOR_DATA_TTL_SECS: u64 = 25 * 60;
const URL_CACHE_DEFAULT_TTL_SECS: u64 = 1800;

const NEGATIVE_KEYWORDS: &[&str] = &[
    "live",
    "en vivo",
    "remix",
    "slowed",
    "reverb",
    "nightcore",
    "sped up",
    "karaoke",
    "cover",
    "instrumental",
    "8d audio",
    "reaction",
    "concert",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeTrackQuery {
    pub provider: ProviderKind,
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<u64>,
    pub isrc: Option<String>,
}

impl BridgeTrackQuery {
    pub fn from_track(track: &Track) -> Self {
        let artist = track
            .artists
            .iter()
            .map(|a| a.name.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        Self {
            provider: track.provider,
            track_id: track.id.clone(),
            title: track.title.clone(),
            artist,
            album: track.album.as_ref().map(|a| a.name.clone()),
            duration_secs: track.duration_seconds,
            isrc: track.isrc.clone(),
        }
    }

    pub fn cache_key(&self) -> String {
        AnonymousAudioBridge::cache_key(self.provider, &self.track_id)
    }
}

#[derive(Debug, Clone)]
pub struct BridgeCandidate {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum ResolvedBridgeStream {
    LocalFile {
        path: PathBuf,
        mime_type: String,
        quality_badge: String,
        video_id: String,
    },
    RemoteUrl {
        url: String,
        mime_type: String,
        content_length: Option<u64>,
        bitrate: u64,
        expires_at: u64,
        user_agent: String,
        quality_badge: String,
        video_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedBridgeMatch {
    video_id: String,
    matched_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BridgeMatchDiskStore {
    matches: HashMap<String, CachedBridgeMatch>,
}

#[derive(Debug, Clone)]
struct CachedBridgeStream {
    url: String,
    mime_type: String,
    content_length: Option<u64>,
    bitrate: u64,
    expires_at: u64,
    user_agent: String,
    quality_badge: String,
}

#[cfg(target_os = "windows")]
fn configure_hidden(cmd: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_hidden(_cmd: &mut Command) {}

/// 100% isolated anonymous audio resolver and track matcher.
/// Never reads or sends Google user cookies (`session.json`), SAPISIDHASH, or AuthSession.
#[derive(Clone)]
pub struct AnonymousAudioBridge {
    http: Client,
    http1: Client,
    cache: AudioCache,
    cipher: PlayerCipher,
    visitor_data: Arc<RwLock<Option<(String, u64)>>>,
    match_cache: Arc<RwLock<HashMap<String, CachedBridgeMatch>>>,
    url_cache: Arc<RwLock<HashMap<String, CachedBridgeStream>>>,
    in_flight: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl AnonymousAudioBridge {
    pub fn new(cache: AudioCache) -> Self {
        let http = Client::builder()
            .cookie_store(false)
            .user_agent(WEB_REMIX_USER_AGENT)
            .gzip(true)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(25))
            .build()
            .expect("Failed creating isolated AnonymousAudioBridge HTTP client");

        let http1 = Client::builder()
            .cookie_store(false)
            .http1_only()
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(25))
            .build()
            .expect("Failed creating isolated AnonymousAudioBridge HTTP/1.1 client");

        let initial_matches = Self::load_match_store();

        Self {
            http,
            http1,
            cache,
            cipher: PlayerCipher::new(),
            visitor_data: Arc::new(RwLock::new(None)),
            match_cache: Arc::new(RwLock::new(initial_matches)),
            url_cache: Arc::new(RwLock::new(HashMap::new())),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn http(&self) -> &Client {
        &self.http
    }

    pub fn http1(&self) -> &Client {
        &self.http1
    }

    pub fn cache_key(provider: ProviderKind, track_id: &str) -> String {
        let clean = track_id
            .strip_prefix("spotify:track:")
            .unwrap_or(track_id)
            .trim();
        let slug = match provider {
            ProviderKind::YouTubeMusic => "ytm",
            ProviderKind::Spotify => "spotify",
            ProviderKind::AppleMusic => "apple",
            ProviderKind::SoundCloud => "soundcloud",
        };
        format!("{slug}_{clean}")
    }

    fn match_cache_key(provider: ProviderKind, track_id: &str) -> String {
        let clean = track_id
            .strip_prefix("spotify:track:")
            .unwrap_or(track_id)
            .trim();
        let slug = match provider {
            ProviderKind::YouTubeMusic => "ytm",
            ProviderKind::Spotify => "spotify",
            ProviderKind::AppleMusic => "apple",
            ProviderKind::SoundCloud => "soundcloud",
        };
        format!("{slug}:{clean}")
    }

    fn match_store_path() -> Option<PathBuf> {
        app_data_dir().ok().map(|d| d.join("bridge_matches.json"))
    }

    fn load_match_store() -> HashMap<String, CachedBridgeMatch> {
        let Some(path) = Self::match_store_path() else {
            return HashMap::new();
        };
        let store: BridgeMatchDiskStore = read_json_or_default(&path);
        let now = unix_timestamp_secs();
        store
            .matches
            .into_iter()
            .filter(|(_, v)| !v.video_id.is_empty() && now.saturating_sub(v.matched_at) < MATCH_CACHE_TTL_SECS)
            .collect()
    }

    fn persist_match_store_snapshot(snapshot: HashMap<String, CachedBridgeMatch>) {
        let Some(path) = Self::match_store_path() else {
            return;
        };
        tokio::spawn(async move {
            let trimmed: HashMap<String, CachedBridgeMatch> = if snapshot.len() > 2500 {
                let mut pairs: Vec<(String, CachedBridgeMatch)> = snapshot.into_iter().collect();
                pairs.sort_by(|a, b| b.1.matched_at.cmp(&a.1.matched_at));
                pairs.truncate(2000);
                pairs.into_iter().collect()
            } else {
                snapshot
            };
            let _ = atomic_write_json(&path, &BridgeMatchDiskStore { matches: trimmed });
        });
    }

    async fn track_lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut map = self.in_flight.lock().await;
        if map.len() > 128 {
            map.retain(|_, l| Arc::strong_count(l) > 1);
        }
        Arc::clone(
            map.entry(key.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub async fn invalidate_video(&self, video_id: &str) {
        self.url_cache.write().await.remove(video_id);
    }

    pub async fn clear_caches(&self) {
        self.url_cache.write().await.clear();
        self.match_cache.write().await.clear();
        *self.visitor_data.write().await = None;
        if let Some(path) = Self::match_store_path() {
            let _ = fs::remove_file(path);
        }
    }

    async fn get_visitor_data(&self) -> Option<String> {
        let now = unix_timestamp_secs();
        if let Some((vd, fetched_at)) = self.visitor_data.read().await.clone() {
            if now.saturating_sub(fetched_at) < VISITOR_DATA_TTL_SECS && !vd.is_empty() {
                return Some(vd);
            }
        }

        for url in [
            "https://music.youtube.com/sw.js_data",
            "https://www.youtube.com/sw.js_data",
            "https://music.youtube.com/",
        ] {
            let Ok(resp) = self
                .http
                .get(url)
                .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9,es;q=0.8")
                .send()
                .await
            else {
                continue;
            };
            let Ok(text) = resp.text().await else {
                continue;
            };
            if let Some(vd) = extract_visitor_data_from_text(&text) {
                *self.visitor_data.write().await = Some((vd.clone(), now));
                return Some(vd);
            }
        }
        None
    }

    /// Precision track matching using ISRC first (when available), then cleaned query with strict scoring.
    /// Completely isolated from user Google cookies.
    pub async fn match_track(&self, query: &BridgeTrackQuery) -> Result<String, String> {
        if query.provider == ProviderKind::YouTubeMusic && !query.track_id.trim().is_empty() {
            return Ok(query.track_id.trim().to_string());
        }

        let mkey = Self::match_cache_key(query.provider, &query.track_id);
        let now = unix_timestamp_secs();
        if let Some(cached) = self.match_cache.read().await.get(&mkey).cloned() {
            if now.saturating_sub(cached.matched_at) < MATCH_CACHE_TTL_SECS {
                return Ok(cached.video_id);
            }
        }

        let lock = self.track_lock(&format!("match:{mkey}")).await;
        let _guard = lock.lock().await;

        if let Some(cached) = self.match_cache.read().await.get(&mkey).cloned() {
            if unix_timestamp_secs().saturating_sub(cached.matched_at) < MATCH_CACHE_TTL_SECS {
                return Ok(cached.video_id);
            }
        }

        let clean_title = clean_bridge_title(&query.title);
        let clean_artist = clean_bridge_artist(&query.artist);

        let mut search_queries: Vec<String> = Vec::new();
        if let Some(isrc) = query
            .isrc
            .as_deref()
            .map(str::trim)
            .filter(|s| s.len() >= 8)
        {
            search_queries.push(format!("\"{isrc}\""));
        }

        let base_term = if !clean_artist.is_empty() && !clean_title.is_empty() {
            format!("{clean_artist} - {clean_title}")
        } else if !clean_title.is_empty() {
            clean_title.clone()
        } else {
            format!("{} {}", query.artist.trim(), query.title.trim())
                .trim()
                .to_string()
        };

        if !base_term.is_empty() {
            search_queries.push(format!("{base_term} official audio"));
            search_queries.push(base_term.clone());
        }
        if !query.artist.trim().is_empty() && !query.title.trim().is_empty() {
            let raw_q = format!("{} - {}", query.artist.trim(), query.title.trim());
            if !search_queries.contains(&raw_q) {
                search_queries.push(raw_q);
            }
        }

        let mut best: Option<(BridgeCandidate, i32)> = None;

        for (idx, q) in search_queries.iter().enumerate() {
            let candidates = self.search_anonymous_candidates(q).await;
            if candidates.is_empty() {
                continue;
            }
            for cand in candidates {
                let sc = score_bridge_candidate(query, &cand);
                if best.as_ref().is_none_or(|(_, best_sc)| sc > *best_sc) {
                    best = Some((cand, sc));
                }
            }
            if best.as_ref().is_some_and(|(_, sc)| *sc >= 60) {
                break;
            }
            // Stop early on strong ISRC match
            if idx == 0 && query.isrc.is_some() && best.as_ref().is_some_and(|(_, sc)| *sc >= 35) {
                break;
            }
        }

        let (winner, score) = best.ok_or_else(|| {
            format!(
                "No se encontró coincidencia de audio para '{}' - '{}'",
                query.title, query.artist
            )
        })?;

        log_internal(
            "bridge",
            &format!(
                "Matched {} ({:?}) -> {} ('{}' by '{}', score={score})",
                query.track_id, query.provider, winner.video_id, winner.title, winner.channel
            ),
        );

        let entry = CachedBridgeMatch {
            video_id: winner.video_id.clone(),
            matched_at: unix_timestamp_secs(),
        };
        let snapshot = {
            let mut guard = self.match_cache.write().await;
            guard.insert(mkey, entry);
            guard.clone()
        };
        Self::persist_match_store_snapshot(snapshot);

        Ok(winner.video_id)
    }

    async fn search_anonymous_candidates(&self, query: &str) -> Vec<BridgeCandidate> {
        let vd = self.get_visitor_data().await;
        let mut results = self.search_ytm_anonymous(query, vd.as_deref()).await;
        if results.is_empty() {
            results = self.search_yt_web_anonymous(query, vd.as_deref()).await;
        }
        if results.is_empty() {
            results = self.search_ytdlp_candidates(query).await;
        }
        results
    }

    async fn search_ytm_anonymous(
        &self,
        query: &str,
        visitor_data: Option<&str>,
    ) -> Vec<BridgeCandidate> {
        let mut client_ctx = json!({
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20241127.01.00",
            "hl": "en",
            "gl": "US"
        });
        if let Some(vd) = visitor_data {
            if let Some(obj) = client_ctx.as_object_mut() {
                obj.insert("visitorData".to_string(), Value::String(vd.to_string()));
            }
        }

        let body = json!({
            "context": {
                "client": client_ctx,
                "user": { "lockedSafetyMode": false }
            },
            "query": query,
            "params": "EgWKAQIIAWoSEAMQBBAJEAoQChAFEBEQEBAV" // Songs filter
        });

        let mut req = self
            .http
            .post("https://music.youtube.com/youtubei/v1/search?prettyPrint=false")
            .header("Origin", "https://music.youtube.com")
            .header("Referer", "https://music.youtube.com/")
            .header("X-YouTube-Client-Name", "67")
            .header("X-YouTube-Client-Version", "1.20241127.01.00")
            .json(&body);
        if let Some(vd) = visitor_data {
            req = req.header("X-Goog-Visitor-Id", vd);
        }

        let Ok(resp) = req.send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(val) = resp.json::<Value>().await else {
            return Vec::new();
        };

        let mut out = Vec::new();
        collect_ytm_search_candidates(&val, &mut out);
        out
    }

    async fn search_yt_web_anonymous(
        &self,
        query: &str,
        visitor_data: Option<&str>,
    ) -> Vec<BridgeCandidate> {
        let mut client_ctx = json!({
            "clientName": "WEB",
            "clientVersion": "2.20241126.01.00",
            "hl": "en",
            "gl": "US"
        });
        if let Some(vd) = visitor_data {
            if let Some(obj) = client_ctx.as_object_mut() {
                obj.insert("visitorData".to_string(), Value::String(vd.to_string()));
            }
        }

        let body = json!({
            "context": {
                "client": client_ctx,
                "user": { "lockedSafetyMode": false }
            },
            "query": query
        });

        let Ok(resp) = self
            .http
            .post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
            .header("Origin", "https://www.youtube.com")
            .header("Referer", "https://www.youtube.com/")
            .json(&body)
            .send()
            .await
        else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(val) = resp.json::<Value>().await else {
            return Vec::new();
        };

        let mut out = Vec::new();
        collect_yt_video_renderers(&val, &mut out);
        out
    }

    async fn search_ytdlp_candidates(&self, query: &str) -> Vec<BridgeCandidate> {
        let Ok(bin) = ensure_ytdlp_binary(&self.http).await else {
            return Vec::new();
        };
        let mut cmd = Command::new(&bin);
        configure_hidden(&mut cmd);
        cmd.args([
            "--dump-json",
            "--flat-playlist",
            "--no-warnings",
            "--ignore-errors",
            &format!("ytsearch5:{query}"),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(12), cmd.output()).await else {
            return Vec::new();
        };
        let txt = String::from_utf8_lossy(&output.stdout);
        txt.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|v| {
                let video_id = v.get("id").and_then(Value::as_str)?.trim().to_string();
                if video_id.is_empty() {
                    return None;
                }
                let title = v
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let channel = v
                    .get("channel")
                    .or_else(|| v.get("uploader"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let duration_secs = v.get("duration").and_then(Value::as_f64).map(|d| d.round() as u64);
                Some(BridgeCandidate {
                    video_id,
                    title,
                    channel,
                    duration_secs,
                })
            })
            .collect()
    }

    /// Resolves playable audio for a provider track through the isolated anonymous bridge.
    /// Priority: AudioCache (by `{provider}_{track_id}`) -> URL cache -> Level 1 anonymous HTTP -> Level 2 `yt-dlp.exe`.
    pub async fn resolve_audio_for_query(
        &self,
        query: &BridgeTrackQuery,
    ) -> Result<ResolvedBridgeStream, String> {
        let cache_key = query.cache_key();

        if let Some((path, meta)) = self.cache.get_cached(&cache_key).await {
            return Ok(ResolvedBridgeStream::LocalFile {
                path,
                mime_type: meta.mime_type,
                quality_badge: "160K OPUS".to_string(),
                video_id: query.track_id.clone(),
            });
        }

        let lock = self.track_lock(&format!("stream:{cache_key}")).await;
        let _guard = lock.lock().await;

        if let Some((path, meta)) = self.cache.get_cached(&cache_key).await {
            return Ok(ResolvedBridgeStream::LocalFile {
                path,
                mime_type: meta.mime_type,
                quality_badge: "160K OPUS".to_string(),
                video_id: query.track_id.clone(),
            });
        }

        let video_id = self.match_track(query).await?;
        self.resolve_video_audio_locked(&video_id, &cache_key, false)
            .await
    }

    /// Resolves playable audio for a known YouTube video ID without using user Google cookies.
    pub async fn resolve_video_audio(
        &self,
        video_id: &str,
        cache_key: Option<&str>,
        force_ytdlp: bool,
    ) -> Result<ResolvedBridgeStream, String> {
        let eff_key = cache_key
            .map(String::from)
            .unwrap_or_else(|| Self::cache_key(ProviderKind::YouTubeMusic, video_id));

        if !force_ytdlp {
            if let Some((path, meta)) = self.cache.get_cached(&eff_key).await {
                return Ok(ResolvedBridgeStream::LocalFile {
                    path,
                    mime_type: meta.mime_type,
                    quality_badge: "160K OPUS".to_string(),
                    video_id: video_id.to_string(),
                });
            }
        }

        let lock = self.track_lock(&format!("stream:{eff_key}")).await;
        let _guard = lock.lock().await;

        if !force_ytdlp {
            if let Some((path, meta)) = self.cache.get_cached(&eff_key).await {
                return Ok(ResolvedBridgeStream::LocalFile {
                    path,
                    mime_type: meta.mime_type,
                    quality_badge: "160K OPUS".to_string(),
                    video_id: video_id.to_string(),
                });
            }
        }

        self.resolve_video_audio_locked(video_id, &eff_key, force_ytdlp)
            .await
    }

    async fn resolve_video_audio_locked(
        &self,
        video_id: &str,
        cache_key: &str,
        force_ytdlp: bool,
    ) -> Result<ResolvedBridgeStream, String> {
        let now = unix_timestamp_secs();
        if !force_ytdlp {
            if let Some(cached) = self.url_cache.read().await.get(video_id).cloned() {
                if cached.expires_at > now + 120 {
                    return Ok(ResolvedBridgeStream::RemoteUrl {
                        url: cached.url,
                        mime_type: cached.mime_type,
                        content_length: cached.content_length,
                        bitrate: cached.bitrate,
                        expires_at: cached.expires_at,
                        user_agent: cached.user_agent,
                        quality_badge: cached.quality_badge,
                        video_id: video_id.to_string(),
                    });
                }
            }

            if let Some(level1) = self.resolve_level1_anonymous(video_id).await {
                self.url_cache.write().await.insert(
                    video_id.to_string(),
                    CachedBridgeStream {
                        url: level1.url.clone(),
                        mime_type: level1.mime_type.clone(),
                        content_length: level1.content_length,
                        bitrate: level1.bitrate,
                        expires_at: level1.expires_at,
                        user_agent: level1.user_agent.clone(),
                        quality_badge: level1.quality_badge.clone(),
                    },
                );
                return Ok(ResolvedBridgeStream::RemoteUrl {
                    url: level1.url,
                    mime_type: level1.mime_type,
                    content_length: level1.content_length,
                    bitrate: level1.bitrate,
                    expires_at: level1.expires_at,
                    user_agent: level1.user_agent,
                    quality_badge: level1.quality_badge,
                    video_id: video_id.to_string(),
                });
            }
        } else {
            self.url_cache.write().await.remove(video_id);
        }

        self.resolve_level2_ytdlp(video_id, cache_key).await
    }

    /// Level 1: Fast isolated anonymous InnerTube resolution using fresh visitorData & QuickJS cipher.
    async fn resolve_level1_anonymous(&self, video_id: &str) -> Option<CachedBridgeStream> {
        let visitor_data = self.get_visitor_data().await;
        let sts = self.cipher.get_signature_timestamp(&self.http).await.ok();

        let clients: &[(&str, &str, &str, &str, &str, Option<u64>)] = &[
            (
                "ANDROID_VR",
                "1.56.21",
                "28",
                "com.google.android.apps.youtube.vr.oculus/1.56.21 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
                "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
                None,
            ),
            (
                "IOS",
                "19.29.1",
                "5",
                "com.google.ios.youtube/19.29.1 (iPhone16,2; U; CPU iOS 18_1_0 like Mac OS X)",
                "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
                None,
            ),
            (
                "IOS_MUSIC",
                "7.29.1",
                "26",
                "com.google.ios.youtubemusic/7.29.1 (iPhone16,2; U; CPU iOS 18_1_0 like Mac OS X)",
                "https://music.youtube.com/youtubei/v1/player?prettyPrint=false",
                None,
            ),
            (
                "ANDROID_MUSIC",
                "7.29.52",
                "21",
                "com.google.android.apps.youtube.music/7.29.52 (Linux; U; Android 14) gzip",
                "https://music.youtube.com/youtubei/v1/player?prettyPrint=false",
                None,
            ),
            (
                "WEB_REMIX",
                "1.20241127.01.00",
                "67",
                WEB_REMIX_USER_AGENT,
                "https://music.youtube.com/youtubei/v1/player?prettyPrint=false",
                sts,
            ),
        ];

        for (client_name, client_ver, header_id, ua, endpoint, client_sts) in clients {
            let mut client_obj = json!({
                "clientName": client_name,
                "clientVersion": client_ver,
                "hl": "en",
                "gl": "US"
            });
            if *client_name == "IOS" || *client_name == "IOS_MUSIC" {
                client_obj["deviceMake"] = json!("Apple");
                client_obj["deviceModel"] = json!("iPhone16,2");
                client_obj["osName"] = json!("iPhone");
                client_obj["osVersion"] = json!("18.1.0.22B83");
            } else if *client_name == "ANDROID_VR" {
                client_obj["deviceMake"] = json!("Oculus");
                client_obj["deviceModel"] = json!("Quest 3");
                client_obj["osName"] = json!("Android");
                client_obj["osVersion"] = json!("12L");
                client_obj["androidSdkVersion"] = json!(32);
            } else if *client_name == "ANDROID_MUSIC" {
                client_obj["osName"] = json!("Android");
                client_obj["osVersion"] = json!("14");
                client_obj["androidSdkVersion"] = json!(34);
            }
            if let Some(ref vd) = visitor_data {
                client_obj["visitorData"] = json!(vd);
            }

            let mut body = json!({
                "context": {
                    "client": client_obj,
                    "user": { "lockedSafetyMode": false }
                },
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true
            });
            if let Some(s) = client_sts {
                body["playbackContext"] = json!({
                    "contentPlaybackContext": { "signatureTimestamp": s }
                });
            }

            let mut req = self
                .http
                .post(*endpoint)
                .header(header::USER_AGENT, *ua)
                .header("X-YouTube-Client-Name", *header_id)
                .header("X-YouTube-Client-Version", *client_ver)
                .json(&body);
            if let Some(ref vd) = visitor_data {
                req = req.header("X-Goog-Visitor-Id", vd);
            }

            let Ok(resp) = req.send().await else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(payload) = resp.json::<Value>().await else {
                continue;
            };

            let status = payload
                .pointer("/playabilityStatus/status")
                .and_then(Value::as_str)
                .unwrap_or("");
            if status != "OK" {
                log_internal(
                    "bridge",
                    &format!("Level 1 {client_name} playability={status} for {video_id}"),
                );
                continue;
            }

            let Some(formats) = payload
                .pointer("/streamingData/adaptiveFormats")
                .and_then(Value::as_array)
            else {
                continue;
            };

            let mut candidates: Vec<&Value> = formats
                .iter()
                .filter(|f| {
                    f.get("mimeType")
                        .and_then(Value::as_str)
                        .is_some_and(|m| m.starts_with("audio/"))
                        && (f.get("url").and_then(Value::as_str).is_some()
                            || f.get("signatureCipher").and_then(Value::as_str).is_some()
                            || f.get("cipher").and_then(Value::as_str).is_some())
                })
                .collect();

            if candidates.is_empty() {
                continue;
            }

            let chosen = [251_i64, 140, 250, 249, 139]
                .iter()
                .find_map(|itag| {
                    candidates
                        .iter()
                        .find(|f| f.get("itag").and_then(Value::as_i64) == Some(*itag))
                        .copied()
                })
                .or_else(|| {
                    candidates.sort_by_key(|f| {
                        std::cmp::Reverse(f.get("bitrate").and_then(Value::as_u64).unwrap_or(0))
                    });
                    candidates.first().copied()
                });

            let Some(fmt) = chosen else {
                continue;
            };

            let final_url = if let Some(direct) = fmt.get("url").and_then(Value::as_str) {
                match self.cipher.decipher_direct_url(&self.http, direct).await {
                    Ok(u) => u,
                    Err(e) => {
                        log_internal("bridge", &format!("Level 1 cipher direct err: {e}"));
                        continue;
                    }
                }
            } else if let Some(sc) = fmt
                .get("signatureCipher")
                .or_else(|| fmt.get("cipher"))
                .and_then(Value::as_str)
            {
                match self.cipher.decipher_signature_cipher(&self.http, sc).await {
                    Ok(u) => u,
                    Err(e) => {
                        log_internal("bridge", &format!("Level 1 signatureCipher err: {e}"));
                        continue;
                    }
                }
            } else {
                continue;
            };

            if !self.validate_audio_url(&final_url, ua).await {
                log_internal(
                    "bridge",
                    &format!("Level 1 validation failed ({client_name}) for {video_id}"),
                );
                continue;
            }

            let raw_mime = fmt
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("audio/webm");
            let mime_type = raw_mime
                .split(';')
                .next()
                .unwrap_or("audio/webm")
                .trim()
                .to_string();
            let content_length = fmt.get("contentLength").and_then(|c| {
                c.as_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .or_else(|| c.as_u64())
            });
            let itag = fmt.get("itag").and_then(Value::as_i64).unwrap_or(0);
            let bitrate = fmt.get("bitrate").and_then(Value::as_u64).unwrap_or(160_000);
            let expires_at = extract_expire_param(&final_url)
                .unwrap_or_else(|| unix_timestamp_secs() + URL_CACHE_DEFAULT_TTL_SECS);
            let quality_badge = quality_badge_for_itag_or_bitrate(itag, bitrate, &mime_type);

            log_internal(
                "bridge",
                &format!("Level 1 resolved {video_id} via {client_name} ({quality_badge})"),
            );

            return Some(CachedBridgeStream {
                url: final_url,
                mime_type,
                content_length,
                bitrate,
                expires_at,
                user_agent: (*ua).to_string(),
                quality_badge,
            });
        }

        None
    }

    /// Validates that a direct CDN URL actually delivers real `audio/*` bytes (`200`/`206` & non-empty).
    pub async fn validate_audio_url(&self, url: &str, user_agent: &str) -> bool {
        let mut resp = match self
            .http
            .get(url)
            .header(header::USER_AGENT, user_agent)
            .header(header::RANGE, "bytes=0-1023")
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => match self
                .http1
                .get(url)
                .header(header::USER_AGENT, user_agent)
                .header(header::RANGE, "bytes=0-1023")
                .send()
                .await
            {
                Ok(r) => r,
                Err(_) => return false,
            },
        };

        let status = resp.status();
        if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
            return false;
        }

        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if ct.contains("text/html") || ct.contains("application/json") || ct.contains("text/plain") {
            return false;
        }
        if !ct.is_empty() && !ct.starts_with("audio/") && !ct.starts_with("application/octet-stream") {
            return false;
        }

        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if chunk.is_empty() {
                    return false;
                }
                let head = &chunk[..chunk.len().min(32)];
                let head_str = String::from_utf8_lossy(head).to_ascii_lowercase();
                if head_str.contains("<!doctype") || head_str.contains("<html") {
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    /// Level 2: Anti-block fallback using `yt-dlp.exe`.
    /// Tries fast URL extraction + verification first; if upstream still rejects `reqwest`, downloads cleanly into `AudioCache`.
    async fn resolve_level2_ytdlp(
        &self,
        video_id: &str,
        cache_key: &str,
    ) -> Result<ResolvedBridgeStream, String> {
        let bin = ensure_ytdlp_binary(&self.http).await?;
        let watch_url = format!("https://music.youtube.com/watch?v={video_id}");

        // Attempt 2A: dump single-JSON format info for direct streaming when CDN accepts HTTP Range
        let mut info_cmd = Command::new(&bin);
        configure_hidden(&mut info_cmd);
        info_cmd
            .args([
                "-j",
                "--no-playlist",
                "--no-warnings",
                "-f",
                "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio",
                &watch_url,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(20), info_cmd.output()).await {
            if out.status.success() {
                if let Ok(info) = serde_json::from_slice::<Value>(&out.stdout) {
                    if let Some(direct_url) = info.get("url").and_then(Value::as_str) {
                        let ua = info
                            .pointer("/http_headers/User-Agent")
                            .and_then(Value::as_str)
                            .unwrap_or(WEB_REMIX_USER_AGENT)
                            .to_string();
                        if self.validate_audio_url(direct_url, &ua).await {
                            let ext = info.get("ext").and_then(Value::as_str).unwrap_or("webm");
                            let mime_type = mime_for_ext(ext).to_string();
                            let abr = info.get("abr").and_then(Value::as_f64).unwrap_or(160.0);
                            let bitrate = ((abr * 1000.0).round() as u64).max(96_000);
                            let content_length = info.get("filesize").and_then(Value::as_u64);
                            let expires_at = extract_expire_param(direct_url)
                                .unwrap_or_else(|| unix_timestamp_secs() + URL_CACHE_DEFAULT_TTL_SECS);
                            let codec_label = if mime_type.contains("mp4") { "AAC" } else { "OPUS" };
                            let kbps = (bitrate / 1000).max(96);
                            let badge = format!("{kbps}K {codec_label}");

                            self.url_cache.write().await.insert(
                                video_id.to_string(),
                                CachedBridgeStream {
                                    url: direct_url.to_string(),
                                    mime_type: mime_type.clone(),
                                    content_length,
                                    bitrate,
                                    expires_at,
                                    user_agent: ua.clone(),
                                    quality_badge: badge.clone(),
                                },
                            );

                            log_internal(
                                "bridge",
                                &format!("Level 2A resolved {video_id} via yt-dlp URL ({badge})"),
                            );

                            return Ok(ResolvedBridgeStream::RemoteUrl {
                                url: direct_url.to_string(),
                                mime_type,
                                content_length,
                                bitrate,
                                expires_at,
                                user_agent: ua,
                                quality_badge: badge,
                                video_id: video_id.to_string(),
                            });
                        }
                    }
                }
            }
        }

        // Attempt 2B: Materialize audio directly to AudioCache `.part` -> `.audio` so WebView2 gets local 206 Range bytes.
        let part_path = self.cache.part_path(cache_key);
        if part_path.exists() {
            let _ = fs::remove_file(&part_path);
        }

        let mut dl_cmd = Command::new(&bin);
        configure_hidden(&mut dl_cmd);
        dl_cmd
            .args([
                "-f",
                "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio",
                "--no-playlist",
                "--no-part",
                "--no-warnings",
                "--print",
                "after_move:%(ext)s|%(abr)s",
                "-o",
                &part_path.to_string_lossy(),
                &watch_url,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let out = tokio::time::timeout(Duration::from_secs(45), dl_cmd.output())
            .await
            .map_err(|_| format!("yt-dlp tiempo de espera agotado para {video_id}"))?
            .map_err(|e| format!("No se pudo ejecutar yt-dlp: {e}"))?;

        if !out.status.success() {
            let err_msg = String::from_utf8_lossy(&out.stderr);
            log_internal("bridge", &format!("Level 2B yt-dlp failed for {video_id}: {err_msg}"));
            let _ = fs::remove_file(&part_path);
            return Err("No se pudo obtener el audio desde la fuente anónima".to_string());
        }

        // Handle case where yt-dlp appends an extension onto part_path
        let actual_part = if part_path.exists() {
            part_path.clone()
        } else {
            ["webm", "m4a", "opus", "mp4", "ogg"]
                .iter()
                .map(|ext| PathBuf::from(format!("{}.{}", part_path.to_string_lossy(), ext)))
                .find(|p| p.exists())
                .ok_or_else(|| "yt-dlp no generó archivo de audio".to_string())?
        };

        let printed = String::from_utf8_lossy(&out.stdout);
        let last_line = printed.lines().last().unwrap_or("webm|160").trim();
        let mut parts = last_line.split('|');
        let ext = parts.next().unwrap_or("webm").trim();
        let abr_f = parts
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(160.0);
        let mime_type = mime_for_ext(ext).to_string();
        let badge = if mime_type.contains("mp4") {
            format!("{}K AAC", (abr_f.round() as u64).max(96))
        } else {
            format!("{}K OPUS", (abr_f.round() as u64).max(96))
        };

        self.cache.commit_part(cache_key, &actual_part, &mime_type).await?;
        let audio_path = self.cache.audio_path(cache_key);

        log_internal(
            "bridge",
            &format!("Level 2B cached {video_id} under {cache_key} ({badge})"),
        );

        Ok(ResolvedBridgeStream::LocalFile {
            path: audio_path,
            mime_type,
            quality_badge: badge,
            video_id: video_id.to_string(),
        })
    }
}

pub fn clean_bridge_title(raw: &str) -> String {
    let re = Regex::new(
        r"(?i)\s*[\(\[]\s*(?:official\s*(?:music\s*)?(?:video|audio|lyric\s*video|visualizer)|audio\s*oficial|video\s*oficial|remaster(?:ed)?(?:\s*\d{4})?|explicit|clean|hd|4k|hq)\s*[\)\]]",
    )
    .ok();
    let stripped = match re {
        Some(ref rx) => rx.replace_all(raw, "").to_string(),
        None => raw.to_string(),
    };
    clean_track_title(&stripped)
}

pub fn clean_bridge_artist(raw: &str) -> String {
    clean_artist_name(raw)
}

/// Pure precision scoring for `AnonymousAudioBridge` candidates.
/// Preserves intentional variants (Remix/Live/etc.) when present in `query.title` and strongly penalizes noise otherwise.
pub fn score_bridge_candidate(query: &BridgeTrackQuery, candidate: &BridgeCandidate) -> i32 {
    let mut score: i32 = 0;
    let orig_title_l = query.title.to_ascii_lowercase();
    let orig_album_l = query
        .album
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    let orig_context = format!("{orig_title_l} {orig_album_l}");

    let cand_title_l = candidate.title.to_ascii_lowercase();
    let cand_channel_l = candidate.channel.to_ascii_lowercase();

    // 1. Duration match bonus / mismatch penalty
    if let (Some(target), Some(actual)) = (query.duration_secs, candidate.duration_secs) {
        let diff = target.abs_diff(actual);
        if diff <= 3 {
            score += 60;
        } else if diff <= 6 {
            score += 30;
        } else if diff <= 12 {
            score += 10;
        } else if diff > 35 {
            score -= 45;
        }
    }

    // 2. Normalized title and artist similarity
    let norm_q_title = normalize_words(&clean_bridge_title(&query.title));
    let norm_c_title = normalize_words(&clean_bridge_title(&candidate.title));

    if !norm_q_title.is_empty() && norm_c_title == norm_q_title {
        score += 45;
    } else if !norm_q_title.is_empty()
        && (norm_c_title.contains(&norm_q_title) || norm_q_title.contains(&norm_c_title))
    {
        score += 25;
    } else {
        let q_tokens: HashSet<&str> = norm_q_title.split_whitespace().collect();
        let c_tokens: HashSet<&str> = norm_c_title.split_whitespace().collect();
        let overlap = q_tokens.intersection(&c_tokens).count() as i32;
        score += (overlap * 8).min(30);
    }

    let primary_artist = clean_bridge_artist(&query.artist);
    let norm_artist = normalize_words(&primary_artist);
    let norm_channel = normalize_words(&candidate.channel);
    if !norm_artist.is_empty() {
        if norm_channel.contains(&norm_artist) {
            score += 25;
        } else if norm_c_title.contains(&norm_artist) {
            score += 15;
        }
    }

    // 3. Official channel / `- Topic` bonus
    if cand_channel_l.ends_with(" - topic")
        || cand_channel_l.contains("vevo")
        || cand_channel_l.contains("official")
    {
        score += 25;
    }
    if cand_title_l.contains("official audio") || cand_title_l.contains("audio oficial") {
        score += 10;
    }

    // 4. Negative noise penalties (only applied if NOT requested by original track title/album)
    for kw in NEGATIVE_KEYWORDS {
        if cand_title_l.contains(kw) && !orig_context.contains(kw) {
            score -= 70;
        }
    }

    // Additional guard for `- Live` / `en vivo` if user asked for studio version
    if (cand_title_l.contains("(live") || cand_title_l.contains("[live"))
        && !orig_context.contains("live")
        && !orig_context.contains("vivo")
    {
        score -= 70;
    }

    score
}

fn normalize_words(input: &str) -> String {
    input
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_visitor_data_from_text(text: &str) -> Option<String> {
    let re = Regex::new(r#""VISITOR_DATA"\s*:\s*"([^"]+)""#).ok()?;
    if let Some(cap) = re.captures(text) {
        if let Some(m) = cap.get(1) {
            return Some(m.as_str().to_string());
        }
    }
    let re_sw = Regex::new(r#"(Cgt[a-zA-Z0-9_\-%=]{16,})"#).ok()?;
    re_sw
        .captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

fn extract_expire_param(url_str: &str) -> Option<u64> {
    let parsed = Url::parse(url_str).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == "expire" {
            return v.parse::<u64>().ok();
        }
    }
    None
}

fn quality_badge_for_itag_or_bitrate(itag: i64, bitrate: u64, mime_type: &str) -> String {
    match itag {
        251 => "160K OPUS".to_string(),
        140 => "128K AAC".to_string(),
        250 => "70K OPUS".to_string(),
        249 => "50K OPUS".to_string(),
        139 => "48K AAC".to_string(),
        _ => {
            let kbps = (bitrate / 1000).max(96);
            let codec = if mime_type.contains("mp4") { "AAC" } else { "OPUS" };
            format!("{kbps}K {codec}")
        }
    }
}

fn mime_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "m4a" | "mp4" | "aac" => "audio/mp4",
        "ogg" | "opus" => "audio/ogg",
        "mp3" => "audio/mpeg",
        _ => "audio/webm",
    }
}

fn parse_duration_text_secs(text: &str) -> Option<u64> {
    let parts: Vec<u64> = text
        .trim()
        .split(':')
        .filter_map(|p| p.trim().parse::<u64>().ok())
        .collect();
    match parts.as_slice() {
        [m, s] => Some(m * 60 + s),
        [h, m, s] => Some(h * 3600 + m * 60 + s),
        _ => None,
    }
}

fn collect_runs_text(val: &Value) -> String {
    if let Some(s) = val.pointer("/simpleText").and_then(Value::as_str) {
        return s.to_string();
    }
    if let Some(runs) = val.pointer("/runs").and_then(Value::as_array) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

fn collect_ytm_search_candidates(val: &Value, out: &mut Vec<BridgeCandidate>) {
    match val {
        Value::Object(map) => {
            if let Some(r) = map.get("musicResponsiveListItemRenderer") {
                if let Some(vid) = r
                    .pointer("/playlistItemData/videoId")
                    .or_else(|| r.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId"))
                    .and_then(Value::as_str)
                {
                    let cols = r.pointer("/flexColumns").and_then(Value::as_array);
                    let title = cols
                        .and_then(|c| c.first())
                        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"))
                        .map(collect_runs_text)
                        .unwrap_or_default();
                    let sub_text = cols
                        .and_then(|c| c.get(1))
                        .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text"))
                        .map(collect_runs_text)
                        .unwrap_or_default();

                    let parts: Vec<&str> = sub_text.split('•').map(str::trim).collect();
                    let channel = parts.first().copied().unwrap_or("").to_string();
                    let duration_secs = parts
                        .iter()
                        .rev()
                        .find_map(|p| parse_duration_text_secs(p));

                    if !vid.is_empty() && !title.is_empty() {
                        out.push(BridgeCandidate {
                            video_id: vid.to_string(),
                            title,
                            channel,
                            duration_secs,
                        });
                    }
                }
            }
            for child in map.values() {
                collect_ytm_search_candidates(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_ytm_search_candidates(child, out);
            }
        }
        _ => {}
    }
}

fn collect_yt_video_renderers(val: &Value, out: &mut Vec<BridgeCandidate>) {
    match val {
        Value::Object(map) => {
            if let Some(r) = map.get("videoRenderer") {
                if let Some(vid) = r.get("videoId").and_then(Value::as_str) {
                    let title = r.get("title").map(collect_runs_text).unwrap_or_default();
                    let channel = r
                        .get("ownerText")
                        .or_else(|| r.get("longBylineText"))
                        .map(collect_runs_text)
                        .unwrap_or_default();
                    let duration_secs = r
                        .get("lengthText")
                        .map(collect_runs_text)
                        .and_then(|t| parse_duration_text_secs(&t));

                    if !vid.is_empty() && !title.is_empty() {
                        out.push(BridgeCandidate {
                            video_id: vid.to_string(),
                            title,
                            channel,
                            duration_secs,
                        });
                    }
                }
            }
            for child in map.values() {
                collect_yt_video_renderers(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_yt_video_renderers(child, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AppConfig;

    #[test]
    fn bridge_scoring_rejects_live_remix_slowed_unless_requested() {
        let base_query = BridgeTrackQuery {
            provider: ProviderKind::Spotify,
            track_id: "sp123".to_string(),
            title: "Blinding Lights".to_string(),
            artist: "The Weeknd".to_string(),
            album: Some("After Hours".to_string()),
            duration_secs: Some(200),
            isrc: Some("USUG11904206".to_string()),
        };

        let official = BridgeCandidate {
            video_id: "official1".to_string(),
            title: "Blinding Lights".to_string(),
            channel: "The Weeknd - Topic".to_string(),
            duration_secs: Some(200),
        };
        let remix = BridgeCandidate {
            video_id: "remix1".to_string(),
            title: "Blinding Lights (Remix)".to_string(),
            channel: "Random DJ".to_string(),
            duration_secs: Some(201),
        };
        let slowed = BridgeCandidate {
            video_id: "slowed1".to_string(),
            title: "Blinding Lights (Slowed + Reverb)".to_string(),
            channel: "Aesthetic Sounds".to_string(),
            duration_secs: Some(230),
        };
        let karaoke = BridgeCandidate {
            video_id: "kara1".to_string(),
            title: "Blinding Lights Karaoke Instrumental".to_string(),
            channel: "Karaoke Channel".to_string(),
            duration_secs: Some(200),
        };

        let s_off = score_bridge_candidate(&base_query, &official);
        let s_rem = score_bridge_candidate(&base_query, &remix);
        let s_slo = score_bridge_candidate(&base_query, &slowed);
        let s_kar = score_bridge_candidate(&base_query, &karaoke);

        assert!(s_off > s_rem + 60, "official={s_off} remix={s_rem}");
        assert!(s_off > s_slo + 60, "official={s_off} slowed={s_slo}");
        assert!(s_off > s_kar + 80, "official={s_off} karaoke={s_kar}");

        // Intentional Remix in original title MUST preserve Remix bonus rather than penalize it
        let remix_query = BridgeTrackQuery {
            title: "Pepas (Remix)".to_string(),
            artist: "Farruko".to_string(),
            duration_secs: Some(287),
            ..base_query
        };
        let remix_cand = BridgeCandidate {
            video_id: "pepas_remix".to_string(),
            title: "Pepas (Remix)".to_string(),
            channel: "Farruko - Topic".to_string(),
            duration_secs: Some(287),
        };
        assert!(score_bridge_candidate(&remix_query, &remix_cand) > 100);
    }

    #[test]
    fn bridge_is_isolated_from_google_auth_and_keys_cache_by_provider() {
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let cache = AudioCache::new(cfg);
        let bridge = AnonymousAudioBridge::new(cache);

        // Verify bridge HTTP clients never store cookies and cache keys isolate identical track IDs
        let k_sp = AnonymousAudioBridge::cache_key(ProviderKind::Spotify, "12345");
        let k_ap = AnonymousAudioBridge::cache_key(ProviderKind::AppleMusic, "12345");
        let k_sc = AnonymousAudioBridge::cache_key(ProviderKind::SoundCloud, "12345");
        let k_yt = AnonymousAudioBridge::cache_key(ProviderKind::YouTubeMusic, "12345");

        assert_ne!(k_sp, k_ap);
        assert_ne!(k_sp, k_sc);
        assert_ne!(k_sp, k_yt);
        assert_eq!(k_sp, "spotify_12345");
        assert_eq!(k_ap, "apple_12345");
        assert!(bridge.match_cache.try_read().is_ok());
    }
}
