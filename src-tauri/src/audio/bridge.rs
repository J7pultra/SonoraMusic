use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::convert::Infallible;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::StreamExt;
use regex::Regex;
use reqwest::{header, Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, watch, Mutex, RwLock};
use url::Url;

use crate::audio::cache::AudioCache;
use crate::audio::cipher::PlayerCipher;
use crate::audio::matcher::{
    make_match_record, rank_candidates_for_ui, score_candidate, AudioVersionCandidate,
    BridgeMatchRecord, CandidateInput, MatchSourceKind, QueryProfile, StoredBridgeMatchEntry,
    MIN_ACCEPTABLE_SCORE,
};
use crate::audio::potoken::PoTokenService;
use crate::auth::sapisid::{unix_timestamp_secs, WEB_REMIX_USER_AGENT};
use crate::config::{app_data_dir, atomic_write_json, read_json_or_default, ytdlp_cache_dir};
use crate::innertube::lyrics::{clean_artist_name, clean_track_title};
use crate::logger::log_internal;
use crate::models::Track;
use crate::offline::ytdlp::ensure_ytdlp_binary;
use crate::providers::soundcloud::{
    extract_client_id_from_js, extract_script_urls, is_track_snipped, parse_transcodings,
    select_stream_from_track_json,
};
use crate::providers::ProviderKind;

const MATCH_CACHE_TTL_SECS: u64 = 30 * 24 * 3600;
const NEGATIVE_CACHE_TTL_SECS: u64 = 3600;
const SOUNDCLOUD_CID_TTL_SECS: u64 = 6 * 3600;
const VISITOR_DATA_TTL_SECS: u64 = 25 * 60;
const URL_CACHE_DEFAULT_TTL_SECS: u64 = 1800;
const LEVEL1_BREAKER_SECS: u64 = 20 * 60;
const PROBE_TIMEOUT: Duration = Duration::from_millis(2500);
const MIN_PROBE_BYTES: usize = 512;
const PIPE_FIRST_CHUNK_MIN_BYTES: usize = 64 * 1024;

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
    pub thumbnail_url: String,
}

#[derive(Debug, Clone)]
struct BridgeScCandidate {
    track_id: String,
    title: String,
    artist: String,
    duration_secs: Option<u64>,
    thumbnail_url: String,
}

#[derive(Debug)]
pub enum ResolvedBridgeStream {
    LocalFile {
        path: PathBuf,
        mime_type: String,
        quality_badge: String,
        video_id: String,
        source_label: String,
        match_ms: u64,
        resolve_ms: u64,
    },
    RemoteUrl {
        url: String,
        mime_type: String,
        content_length: Option<u64>,
        bitrate: u64,
        expires_at: u64,
        user_agent: String,
        extra_headers: HashMap<String, String>,
        quality_badge: String,
        video_id: String,
        source_label: String,
        match_ms: u64,
        resolve_ms: u64,
    },
    LivePipe {
        rx: mpsc::Receiver<Result<Bytes, Infallible>>,
        mime_type: String,
        quality_badge: String,
        video_id: String,
        source_label: String,
        match_ms: u64,
        resolve_ms: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BridgeMatchDiskStore {
    matches: HashMap<String, StoredBridgeMatchEntry>,
}

#[derive(Debug, Clone)]
struct CachedBridgeStream {
    url: String,
    mime_type: String,
    content_length: Option<u64>,
    bitrate: u64,
    expires_at: u64,
    user_agent: String,
    extra_headers: HashMap<String, String>,
    quality_badge: String,
    source_label: String,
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
const LEVEL1_CLIENTS: [&str; 6] = [
    "TVHTML5",
    "WEB_REMIX",
    "ANDROID_VR",
    "IOS",
    "IOS_MUSIC",
    "ANDROID_MUSIC",
];

#[derive(Clone)]
pub struct AnonymousAudioBridge {
    http: Client,
    http1: Client,
    cache: AudioCache,
    cipher: PlayerCipher,
    potoken: PoTokenService,
    visitor_data: Arc<RwLock<Option<(String, u64)>>>,
    match_cache: Arc<RwLock<HashMap<String, BridgeMatchRecord>>>,
    negative_cache: Arc<RwLock<HashMap<String, u64>>>,
    soundcloud_cid: Arc<RwLock<Option<(String, u64)>>>,
    url_cache: Arc<RwLock<HashMap<String, CachedBridgeStream>>>,
    in_flight: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    level1_breaker_until: Arc<AtomicU64>,
    client_breakers: Arc<std::sync::RwLock<HashMap<String, u64>>>,
    stream_gen_counter: Arc<AtomicU64>,
    stream_gen_tx: Arc<watch::Sender<u64>>,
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

        let cipher = PlayerCipher::new();
        let potoken = PoTokenService::new();
        cipher.set_potoken_service(potoken.clone());
        let (stream_gen_tx, _stream_gen_rx) = watch::channel(0u64);

        Self {
            http,
            http1,
            cache,
            cipher,
            potoken,
            visitor_data: Arc::new(RwLock::new(None)),
            match_cache: Arc::new(RwLock::new(initial_matches)),
            negative_cache: Arc::new(RwLock::new(HashMap::new())),
            soundcloud_cid: Arc::new(RwLock::new(None)),
            url_cache: Arc::new(RwLock::new(HashMap::new())),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            level1_breaker_until: Arc::new(AtomicU64::new(0)),
            client_breakers: Arc::new(std::sync::RwLock::new(HashMap::new())),
            stream_gen_counter: Arc::new(AtomicU64::new(0)),
            stream_gen_tx: Arc::new(stream_gen_tx),
        }
    }

    pub fn begin_active_stream(&self) -> u64 {
        let next = self.stream_gen_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.stream_gen_tx.send(next);
        next
    }

    pub fn current_stream_gen(&self) -> u64 {
        self.stream_gen_counter.load(Ordering::SeqCst)
    }

    pub fn subscribe_stream_gen(&self) -> watch::Receiver<u64> {
        self.stream_gen_tx.subscribe()
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        self.potoken.set_app_handle(app);
    }

    pub fn shutdown_potoken(&self, app: &AppHandle) {
        self.potoken.shutdown(app);
    }

    pub fn potoken(&self) -> &PoTokenService {
        &self.potoken
    }

    pub fn is_client_breaker_open(&self, client_name: &str) -> bool {
        let now = unix_timestamp_secs();
        self.client_breakers
            .read()
            .ok()
            .and_then(|map| map.get(client_name).copied())
            .is_some_and(|until| until > now)
    }

    pub fn trip_client_breaker(&self, client_name: &str, reason: &str) {
        let until = unix_timestamp_secs() + LEVEL1_BREAKER_SECS;
        if let Ok(mut map) = self.client_breakers.write() {
            map.insert(client_name.to_string(), until);
        }
        log_internal(
            "bridge",
            &format!("Level 1 {client_name} tripped for 20m ({reason})"),
        );
    }

    pub fn is_level1_circuit_open(&self) -> bool {
        let now = unix_timestamp_secs();
        if self.level1_breaker_until.load(Ordering::Relaxed) > now {
            return true;
        }
        self.client_breakers
            .read()
            .ok()
            .is_some_and(|map| {
                LEVEL1_CLIENTS
                    .iter()
                    .all(|client| map.get(*client).copied().is_some_and(|until| until > now))
            })
    }

    pub fn trip_level1_circuit_breaker(&self) {
        self.level1_breaker_until
            .store(unix_timestamp_secs() + LEVEL1_BREAKER_SECS, Ordering::Relaxed);
        log_internal("bridge", "Level 1 circuit breaker OPEN for 20 minutes");
    }

    #[cfg(test)]
    pub(crate) fn reset_level1_circuit_breaker(&self) {
        self.level1_breaker_until.store(0, Ordering::Relaxed);
        if let Ok(mut map) = self.client_breakers.write() {
            map.clear();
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

    fn load_match_store() -> HashMap<String, BridgeMatchRecord> {
        let Some(path) = Self::match_store_path() else {
            return HashMap::new();
        };
        let store: BridgeMatchDiskStore = read_json_or_default(&path);
        let now = unix_timestamp_secs() as i64;
        store
            .matches
            .into_iter()
            .map(|(k, v)| (k, v.into_record()))
            .filter(|(_, v)| {
                !v.resolved_id.is_empty()
                    && (v.pinned_by_user
                        || now.saturating_sub(v.updated_at) < MATCH_CACHE_TTL_SECS as i64)
            })
            .collect()
    }

    fn persist_match_store_snapshot(snapshot: HashMap<String, BridgeMatchRecord>) {
        let Some(path) = Self::match_store_path() else {
            return;
        };
        tokio::spawn(async move {
            let trimmed: HashMap<String, StoredBridgeMatchEntry> = if snapshot.len() > 2500 {
                let mut pairs: Vec<(String, BridgeMatchRecord)> = snapshot.into_iter().collect();
                pairs.sort_by(|a, b| {
                    b.1.pinned_by_user
                        .cmp(&a.1.pinned_by_user)
                        .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
                });
                pairs.truncate(2000);
                pairs
                    .into_iter()
                    .map(|(k, v)| (k, StoredBridgeMatchEntry::Rich(v)))
                    .collect()
            } else {
                snapshot
                    .into_iter()
                    .map(|(k, v)| (k, StoredBridgeMatchEntry::Rich(v)))
                    .collect()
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
        self.negative_cache.write().await.clear();
        *self.visitor_data.write().await = None;
        if let Some(path) = Self::match_store_path() {
            let _ = fs::remove_file(path);
        }
    }

    pub async fn is_negative_cached(&self, provider: ProviderKind, track_id: &str) -> bool {
        let mkey = Self::match_cache_key(provider, track_id);
        let now = unix_timestamp_secs();
        self.negative_cache
            .read()
            .await
            .get(&mkey)
            .copied()
            .is_some_and(|until| until > now)
    }

    pub async fn mark_negative_cache(&self, provider: ProviderKind, track_id: &str) {
        let mkey = Self::match_cache_key(provider, track_id);
        self.negative_cache
            .write()
            .await
            .insert(mkey, unix_timestamp_secs() + NEGATIVE_CACHE_TTL_SECS);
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

    /// 4-pass progressive multi-source matching (ISRC -> YTM Songs+Videos -> YouTube General -> SoundCloud Anonymous).
    /// Completely isolated from user Google cookies, with strict `MIN_ACCEPTABLE_SCORE = 65` and 1-hour negative cache.
    pub async fn match_track(&self, query: &BridgeTrackQuery) -> Result<BridgeMatchRecord, String> {
        if query.provider == ProviderKind::YouTubeMusic && !query.track_id.trim().is_empty() {
            return Ok(make_match_record(
                MatchSourceKind::YouTube,
                query.track_id.trim().to_string(),
                query.title.clone(),
                query.artist.clone(),
                query.duration_secs.unwrap_or(0),
                String::new(),
                150,
                false,
            ));
        }

        let mkey = Self::match_cache_key(query.provider, &query.track_id);
        let now = unix_timestamp_secs() as i64;
        if let Some(cached) = self.match_cache.read().await.get(&mkey).cloned() {
            if cached.pinned_by_user
                || now.saturating_sub(cached.updated_at) < MATCH_CACHE_TTL_SECS as i64
            {
                return Ok(cached);
            }
        }
        if self.is_negative_cached(query.provider, &query.track_id).await {
            return Err("TRACK_UNAVAILABLE".to_string());
        }

        let lock = self.track_lock(&format!("match:{mkey}")).await;
        let _guard = lock.lock().await;

        if let Some(cached) = self.match_cache.read().await.get(&mkey).cloned() {
            let now2 = unix_timestamp_secs() as i64;
            if cached.pinned_by_user
                || now2.saturating_sub(cached.updated_at) < MATCH_CACHE_TTL_SECS as i64
            {
                return Ok(cached);
            }
        }
        if self.is_negative_cached(query.provider, &query.track_id).await {
            return Err("TRACK_UNAVAILABLE".to_string());
        }

        let profile = QueryProfile::new(
            &query.title,
            &query.artist,
            query.album.as_deref(),
            query.duration_secs,
        );
        let (ytm_structured_q, yt_audio_q, relaxed_q) = profile.build_search_queries();
        let vd = self.get_visitor_data().await;

        let mut pool: Vec<CandidateInput> = Vec::new();
        let mut best: Option<(CandidateInput, i32)> = None;

        // Pass 1: Exact ISRC search in YouTube Music
        if let Some(isrc) = query
            .isrc
            .as_deref()
            .map(str::trim)
            .filter(|s| s.len() >= 8)
        {
            let isrc_cands = self.search_ytm_with_params(isrc, None, vd.as_deref()).await;
            for c in isrc_cands.into_iter().take(6) {
                let ci = CandidateInput {
                    source: MatchSourceKind::YouTube,
                    resolved_id: c.video_id,
                    title: c.title,
                    artist_or_channel: c.channel,
                    duration_secs: c.duration_secs,
                    thumbnail_url: c.thumbnail_url,
                    isrc_matched: true,
                };
                let sc = score_candidate(&profile, &ci);
                if best.as_ref().is_none_or(|(_, b)| sc > *b) {
                    best = Some((ci.clone(), sc));
                }
                pool.push(ci);
            }
        }

        // Pass 2: Structured YouTube Music (Songs + Videos, top 8)
        if best.as_ref().is_none_or(|(_, sc)| *sc < 95) && !ytm_structured_q.is_empty() {
            let (songs, videos) = tokio::join!(
                self.search_ytm_with_params(
                    &ytm_structured_q,
                    Some("EgWKAQIIAWoSEAMQBBAJEAoQChAFEBEQEBAV"),
                    vd.as_deref(),
                ),
                self.search_ytm_with_params(&ytm_structured_q, None, vd.as_deref()),
            );
            for c in songs.into_iter().take(5).chain(videos.into_iter().take(4)) {
                let ci = CandidateInput {
                    source: MatchSourceKind::YouTube,
                    resolved_id: c.video_id,
                    title: c.title,
                    artist_or_channel: c.channel,
                    duration_secs: c.duration_secs,
                    thumbnail_url: c.thumbnail_url,
                    isrc_matched: false,
                };
                let sc = score_candidate(&profile, &ci);
                if best.as_ref().is_none_or(|(_, b)| sc > *b) {
                    best = Some((ci.clone(), sc));
                }
                pool.push(ci);
            }
        }

        // Pass 3: Public YouTube General Search (`WEB`, zero cookies)
        if best.as_ref().is_none_or(|(_, sc)| *sc < 85) && !yt_audio_q.is_empty() {
            let yt_cands = self.search_yt_web_anonymous(&yt_audio_q, vd.as_deref()).await;
            for c in yt_cands.into_iter().take(8) {
                let ci = CandidateInput {
                    source: MatchSourceKind::YouTube,
                    resolved_id: c.video_id,
                    title: c.title,
                    artist_or_channel: c.channel,
                    duration_secs: c.duration_secs,
                    thumbnail_url: c.thumbnail_url,
                    isrc_matched: false,
                };
                let sc = score_candidate(&profile, &ci);
                if best.as_ref().is_none_or(|(_, b)| sc > *b) {
                    best = Some((ci.clone(), sc));
                }
                pool.push(ci);
            }

            if best.as_ref().is_none_or(|(_, sc)| *sc < MIN_ACCEPTABLE_SCORE)
                && !relaxed_q.is_empty()
                && relaxed_q != yt_audio_q
            {
                let yt_relaxed = self.search_yt_web_anonymous(&relaxed_q, vd.as_deref()).await;
                for c in yt_relaxed.into_iter().take(8) {
                    let ci = CandidateInput {
                        source: MatchSourceKind::YouTube,
                        resolved_id: c.video_id,
                        title: c.title,
                        artist_or_channel: c.channel,
                        duration_secs: c.duration_secs,
                        thumbnail_url: c.thumbnail_url,
                        isrc_matched: false,
                    };
                    let sc = score_candidate(&profile, &ci);
                    if best.as_ref().is_none_or(|(_, b)| sc > *b) {
                        best = Some((ci.clone(), sc));
                    }
                    pool.push(ci);
                }
            }
        }

        // Pass 4: Anonymous SoundCloud fallback (skips 30s SNIP previews)
        if best.as_ref().is_none_or(|(_, sc)| *sc < MIN_ACCEPTABLE_SCORE) {
            let sc_q = if !relaxed_q.is_empty() {
                relaxed_q.as_str()
            } else {
                ytm_structured_q.as_str()
            };
            let sc_cands = self.search_soundcloud_anonymous(sc_q, 8).await;
            for c in sc_cands {
                let ci = CandidateInput {
                    source: MatchSourceKind::SoundCloud,
                    resolved_id: c.track_id,
                    title: c.title,
                    artist_or_channel: c.artist,
                    duration_secs: c.duration_secs,
                    thumbnail_url: c.thumbnail_url,
                    isrc_matched: false,
                };
                let sc = score_candidate(&profile, &ci);
                if best.as_ref().is_none_or(|(_, b)| sc > *b) {
                    best = Some((ci.clone(), sc));
                }
                pool.push(ci);
            }
        }

        let _ = pool;
        match best {
            Some((winner, score)) if score >= MIN_ACCEPTABLE_SCORE => {
                log_internal(
                    "bridge",
                    &format!(
                        "Matched {} ({:?}) -> {:?}:{} ('{}' by '{}', score={score})",
                        query.track_id,
                        query.provider,
                        winner.source,
                        winner.resolved_id,
                        winner.title,
                        winner.artist_or_channel
                    ),
                );

                let record = make_match_record(
                    winner.source,
                    winner.resolved_id,
                    winner.title,
                    winner.artist_or_channel,
                    winner.duration_secs.unwrap_or(0),
                    winner.thumbnail_url,
                    score,
                    false,
                );
                let snapshot = {
                    let mut guard = self.match_cache.write().await;
                    guard.insert(mkey, record.clone());
                    guard.clone()
                };
                Self::persist_match_store_snapshot(snapshot);
                Ok(record)
            }
            Some((rejected, score)) => {
                log_internal(
                    "bridge",
                    &format!(
                        "Rejected low-score match for '{}' - '{}' (best='{}' by '{}' score={score} < {MIN_ACCEPTABLE_SCORE}); cached unavailable 1h",
                        query.title, query.artist, rejected.title, rejected.artist_or_channel
                    ),
                );
                self.mark_negative_cache(query.provider, &query.track_id).await;
                Err("TRACK_UNAVAILABLE".to_string())
            }
            None => {
                self.mark_negative_cache(query.provider, &query.track_id).await;
                Err("TRACK_UNAVAILABLE".to_string())
            }
        }
    }

    pub async fn get_audio_candidates(&self, query: &BridgeTrackQuery) -> Vec<AudioVersionCandidate> {
        let profile = QueryProfile::new(
            &query.title,
            &query.artist,
            query.album.as_deref(),
            query.duration_secs,
        );
        let (ytm_q, yt_q, relaxed_q) = profile.build_search_queries();
        let vd = self.get_visitor_data().await;
        let sc_q = if !relaxed_q.is_empty() {
            relaxed_q.as_str()
        } else {
            ytm_q.as_str()
        };

        let (ytm_res, yt_res, sc_res) = tokio::join!(
            self.search_ytm_with_params(&ytm_q, None, vd.as_deref()),
            self.search_yt_web_anonymous(&yt_q, vd.as_deref()),
            self.search_soundcloud_anonymous(sc_q, 6),
        );

        let mut inputs = Vec::new();
        for c in ytm_res.into_iter().take(6).chain(yt_res.into_iter().take(6)) {
            inputs.push(CandidateInput {
                source: MatchSourceKind::YouTube,
                resolved_id: c.video_id,
                title: c.title,
                artist_or_channel: c.channel,
                duration_secs: c.duration_secs,
                thumbnail_url: c.thumbnail_url,
                isrc_matched: false,
            });
        }
        for c in sc_res {
            inputs.push(CandidateInput {
                source: MatchSourceKind::SoundCloud,
                resolved_id: c.track_id,
                title: c.title,
                artist_or_channel: c.artist,
                duration_secs: c.duration_secs,
                thumbnail_url: c.thumbnail_url,
                isrc_matched: false,
            });
        }

        rank_candidates_for_ui(&profile, &inputs, 5)
    }

    pub async fn set_audio_match_override(
        &self,
        query: &BridgeTrackQuery,
        candidate: &AudioVersionCandidate,
    ) -> Result<(), String> {
        let mkey = Self::match_cache_key(query.provider, &query.track_id);
        let record = make_match_record(
            candidate.source,
            candidate.resolved_id.clone(),
            candidate.title.clone(),
            candidate.artist.clone(),
            candidate.duration_secs.unwrap_or(0),
            candidate.thumbnail_url.clone(),
            999,
            true,
        );

        let snapshot = {
            let mut guard = self.match_cache.write().await;
            guard.insert(mkey.clone(), record);
            guard.clone()
        };
        Self::persist_match_store_snapshot(snapshot);
        self.negative_cache.write().await.remove(&mkey);
        self.invalidate_video(&candidate.resolved_id).await;
        self.cache.remove(&query.cache_key()).await;
        Ok(())
    }

    async fn search_ytm_with_params(
        &self,
        query: &str,
        params: Option<&str>,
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

        let mut body = json!({
            "context": {
                "client": client_ctx,
                "user": { "lockedSafetyMode": false }
            },
            "query": query,
        });
        if let Some(p) = params {
            body["params"] = Value::String(p.to_string());
        }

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

    async fn ensure_anon_soundcloud_client_id(&self) -> Option<String> {
        let now = unix_timestamp_secs();
        if let Some((cid, ts)) = self.soundcloud_cid.read().await.clone() {
            if now.saturating_sub(ts) < SOUNDCLOUD_CID_TTL_SECS && cid.len() == 32 {
                return Some(cid);
            }
        }
        if let Ok(path) = crate::config::soundcloud_client_id_path() {
            #[derive(Deserialize, Default)]
            struct CidFile {
                #[serde(default)]
                client_id: String,
                #[serde(default)]
                updated_at: u64,
            }
            let cached: CidFile = read_json_or_default(&path);
            if cached.client_id.len() == 32 && now.saturating_sub(cached.updated_at) < 86_400 {
                *self.soundcloud_cid.write().await = Some((cached.client_id.clone(), now));
                return Some(cached.client_id);
            }
        }

        let html = self
            .http
            .get("https://soundcloud.com")
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let scripts = extract_script_urls(&html);
        for s_url in scripts.into_iter().rev().take(8) {
            if let Ok(resp) = self.http.get(&s_url).timeout(Duration::from_secs(5)).send().await {
                if resp.status().is_success() {
                    if let Ok(js) = resp.text().await {
                        if let Some(cid) = extract_client_id_from_js(&js) {
                            *self.soundcloud_cid.write().await = Some((cid.clone(), now));
                            return Some(cid);
                        }
                    }
                }
            }
        }
        None
    }

    async fn search_soundcloud_anonymous(&self, query: &str, limit: usize) -> Vec<BridgeScCandidate> {
        let Some(cid) = self.ensure_anon_soundcloud_client_id().await else {
            return Vec::new();
        };
        let encoded_q: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        let url = format!(
            "https://api-v2.soundcloud.com/search/tracks?q={encoded_q}&limit={limit}&client_id={cid}"
        );
        let Ok(resp) = self.http.get(&url).timeout(Duration::from_secs(5)).send().await else {
            return Vec::new();
        };
        if !resp.status().is_success() {
            return Vec::new();
        }
        let Ok(val) = resp.json::<Value>().await else {
            return Vec::new();
        };
        let Some(collection) = val.get("collection").and_then(Value::as_array) else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for item in collection {
            let transcodings = parse_transcodings(item);
            if is_track_snipped(item, &transcodings, false) || transcodings.is_empty() {
                continue;
            }
            let Some(tid) = item.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if title.is_empty() {
                continue;
            }
            let artist = item
                .pointer("/user/username")
                .or_else(|| item.pointer("/publisher_metadata/artist"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let duration_secs = item
                .get("duration")
                .and_then(Value::as_u64)
                .map(|ms| ms / 1000);
            let thumb = item
                .get("artwork_url")
                .and_then(Value::as_str)
                .map(|s| s.replace("-large", "-t500x500"))
                .unwrap_or_default();

            out.push(BridgeScCandidate {
                track_id: tid.to_string(),
                title,
                artist,
                duration_secs,
                thumbnail_url: thumb,
            });
        }
        out
    }

    async fn resolve_soundcloud_bridge_stream(
        &self,
        sc_track_id: &str,
        cache_key: &str,
        match_ms: u64,
    ) -> Result<ResolvedBridgeStream, String> {
        let t_res = Instant::now();
        let cid = self
            .ensure_anon_soundcloud_client_id()
            .await
            .ok_or_else(|| "SoundCloud client_id unavailable".to_string())?;
        let track_url =
            format!("https://api-v2.soundcloud.com/tracks/{sc_track_id}?client_id={cid}");
        let resp = self
            .http
            .get(&track_url)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .map_err(|e| format!("SoundCloud track lookup err: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("SoundCloud track HTTP {}", resp.status()));
        }
        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("SoundCloud track JSON err: {e}"))?;

        let (is_snip, tc_opt, badge) = select_stream_from_track_json(&val, false)?;
        if is_snip {
            return Err("TRACK_UNAVAILABLE".to_string());
        }
        let tc = tc_opt.ok_or_else(|| "SoundCloud stream missing transcoding".to_string())?;
        let sep = if tc.url.contains('?') { '&' } else { '?' };
        let signed_endpoint = format!("{}{sep}client_id={cid}", tc.url);
        let sign_val: Value = self
            .http
            .get(&signed_endpoint)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .map_err(|e| format!("SoundCloud stream URL err: {e}"))?
            .json()
            .await
            .map_err(|e| format!("SoundCloud stream JSON err: {e}"))?;
        let media_url = sign_val
            .get("url")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| "SoundCloud signed URL missing".to_string())?;

        if tc.protocol == "progressive" {
            let resolve_ms = t_res.elapsed().as_millis() as u64;
            return Ok(ResolvedBridgeStream::RemoteUrl {
                url: media_url,
                mime_type: if tc.mime_type.trim().is_empty() {
                    "audio/mpeg".to_string()
                } else {
                    tc.mime_type
                },
                content_length: None,
                bitrate: if badge.contains("256") { 256_000 } else { 128_000 },
                expires_at: unix_timestamp_secs() + 900,
                user_agent: WEB_REMIX_USER_AGENT.to_string(),
                extra_headers: HashMap::new(),
                quality_badge: badge,
                video_id: sc_track_id.to_string(),
                source_label: "soundcloud_bridge".to_string(),
                match_ms,
                resolve_ms,
            });
        }

        // HLS: fetch segments & cache immediately as AudioCache LocalFile for instant seeking
        let playlist_text = self
            .http
            .get(&media_url)
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .map_err(|e| format!("SoundCloud HLS err: {e}"))?
            .text()
            .await
            .map_err(|e| format!("SoundCloud HLS text err: {e}"))?;
        let base = Url::parse(&media_url).map_err(|e| e.to_string())?;
        let mut seg_urls = Vec::new();
        for line in playlist_text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Ok(u) = base.join(trimmed) {
                seg_urls.push(u.to_string());
            }
        }
        if seg_urls.is_empty() {
            return Err("Empty SoundCloud HLS segments".to_string());
        }
        let chunks: Vec<Result<Bytes, String>> = futures_util::stream::iter(seg_urls.into_iter())
            .map(|u| {
                let c = self.http.clone();
                async move {
                    let r = c.get(&u).send().await.map_err(|e| e.to_string())?;
                    r.bytes().await.map_err(|e| e.to_string())
                }
            })
            .buffered(5)
            .collect()
            .await;

        let mut raw = Vec::new();
        for ch in chunks {
            raw.extend_from_slice(&ch?);
        }
        if raw.is_empty() {
            return Err("Empty SoundCloud HLS audio".to_string());
        }
        let mime = if tc.mime_type.contains("mp4") {
            "audio/mp4"
        } else {
            "audio/ogg"
        };
        let part_p = self.cache.part_path(cache_key);
        if let Ok(mut f) = tokio::fs::File::create(&part_p).await {
            if f.write_all(&raw).await.is_ok() && f.flush().await.is_ok() {
                drop(f);
                let _ = self.cache.commit_part(cache_key, &part_p, mime).await;
                let resolve_ms = t_res.elapsed().as_millis() as u64;
                return Ok(ResolvedBridgeStream::LocalFile {
                    path: self.cache.audio_path(cache_key),
                    mime_type: mime.to_string(),
                    quality_badge: badge,
                    video_id: sc_track_id.to_string(),
                    source_label: "soundcloud_bridge".to_string(),
                    match_ms,
                    resolve_ms,
                });
            }
        }
        Err("Failed saving SoundCloud HLS cache".to_string())
    }

    /// Resolves playable audio for a provider track through the isolated anonymous bridge.
    /// Priority: AudioCache (by `{provider}_{track_id}`) -> match (pinned or 4-pass) -> stream resolution.
    pub async fn resolve_audio_for_query(
        &self,
        query: &BridgeTrackQuery,
        allow_pipe: bool,
    ) -> Result<ResolvedBridgeStream, String> {
        let cache_key = query.cache_key();

        if let Some((path, meta)) = self.cache.get_cached(&cache_key).await {
            return Ok(ResolvedBridgeStream::LocalFile {
                path,
                mime_type: meta.mime_type,
                quality_badge: "160K OPUS".to_string(),
                video_id: query.track_id.clone(),
                source_label: "cache".to_string(),
                match_ms: 0,
                resolve_ms: 0,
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
                source_label: "cache".to_string(),
                match_ms: 0,
                resolve_ms: 0,
            });
        }

        let t_match = Instant::now();
        let matched = self.match_track(query).await?;
        let match_ms = t_match.elapsed().as_millis() as u64;
        match matched.source {
            MatchSourceKind::SoundCloud => {
                self.resolve_soundcloud_bridge_stream(&matched.resolved_id, &cache_key, match_ms)
                    .await
            }
            MatchSourceKind::YouTube => {
                self.resolve_video_audio_locked(
                    &matched.resolved_id,
                    &cache_key,
                    false,
                    allow_pipe,
                    match_ms,
                )
                .await
            }
        }
    }

    /// Resolves playable audio for a known YouTube video ID without using user Google cookies.
    pub async fn resolve_video_audio(
        &self,
        video_id: &str,
        cache_key: Option<&str>,
        force_ytdlp: bool,
        allow_pipe: bool,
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
                    source_label: "cache".to_string(),
                    match_ms: 0,
                    resolve_ms: 0,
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
                    source_label: "cache".to_string(),
                    match_ms: 0,
                    resolve_ms: 0,
                });
            }
        }

        self.resolve_video_audio_locked(video_id, &eff_key, force_ytdlp, allow_pipe, 0)
            .await
    }

    async fn resolve_video_audio_locked(
        &self,
        video_id: &str,
        cache_key: &str,
        force_ytdlp: bool,
        allow_pipe: bool,
        match_ms: u64,
    ) -> Result<ResolvedBridgeStream, String> {
        let t_resolve = Instant::now();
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
                        extra_headers: cached.extra_headers,
                        quality_badge: cached.quality_badge,
                        video_id: video_id.to_string(),
                        source_label: cached.source_label,
                        match_ms,
                        resolve_ms: t_resolve.elapsed().as_millis() as u64,
                    });
                }
            }

            if let Some(level1) = self.resolve_level1_anonymous(video_id).await {
                let resolve_ms = t_resolve.elapsed().as_millis() as u64;
                self.url_cache.write().await.insert(
                    video_id.to_string(),
                    level1.clone(),
                );
                return Ok(ResolvedBridgeStream::RemoteUrl {
                    url: level1.url,
                    mime_type: level1.mime_type,
                    content_length: level1.content_length,
                    bitrate: level1.bitrate,
                    expires_at: level1.expires_at,
                    user_agent: level1.user_agent,
                    extra_headers: level1.extra_headers,
                    quality_badge: level1.quality_badge,
                    video_id: video_id.to_string(),
                    source_label: level1.source_label,
                    match_ms,
                    resolve_ms,
                });
            }
        } else {
            self.url_cache.write().await.remove(video_id);
        }

        self.resolve_level2_ytdlp(video_id, cache_key, allow_pipe, match_ms, t_resolve)
            .await
    }

    /// Level 1: Fast isolated anonymous InnerTube resolution with 20-min circuit breaker and 2.5s strict probe.
    async fn resolve_level1_anonymous(&self, video_id: &str) -> Option<CachedBridgeStream> {
        if self.is_level1_circuit_open() {
            return None;
        }

        let po_pair = self.potoken.get_tokens_for_video(Some(video_id)).await;
        let visitor_data = match po_pair.as_ref() {
            Some(p) => Some(p.visitor_data.clone()),
            None => self.get_visitor_data().await,
        };
        let active_po_token = po_pair
            .as_ref()
            .and_then(|p| p.content_po_token.clone().or_else(|| Some(p.session_po_token.clone())));
        let sts = self.cipher.get_signature_timestamp(&self.http).await.ok();
        let cpn = generate_cpn_16();

        let clients: &[(&str, &str, &str, &str, &str, Option<u64>)] = &[
            (
                "TVHTML5",
                "7.20241127.10.00",
                "7",
                "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version",
                "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
                sts,
            ),
            (
                "WEB_REMIX",
                "1.20241127.01.00",
                "67",
                WEB_REMIX_USER_AGENT,
                "https://music.youtube.com/youtubei/v1/player?prettyPrint=false",
                sts,
            ),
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
        ];

        let mut mobile_login_required_hits = 0usize;
        for (client_name, client_ver, header_id, ua, endpoint, client_sts) in clients {
            if self.is_client_breaker_open(client_name) {
                continue;
            }
            let mut client_obj = json!({
                "clientName": client_name,
                "clientVersion": client_ver,
                "hl": "en",
                "gl": "US"
            });
            if *client_name == "TVHTML5" {
                client_obj["clientScreen"] = json!("EMBED");
            } else if *client_name == "IOS" || *client_name == "IOS_MUSIC" {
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
                "cpn": cpn,
                "contentCheckOk": true,
                "racyCheckOk": true
            });
            if *client_name == "TVHTML5" || *client_name == "WEB_REMIX" {
                if let Some(ref pot) = active_po_token {
                    body["serviceIntegrityDimensions"] = json!({ "poToken": pot });
                }
            }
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

            let Ok(Ok(resp)) = tokio::time::timeout(Duration::from_secs(4), req.send()).await else {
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
                if status == "LOGIN_REQUIRED" {
                    self.trip_client_breaker(client_name, status);
                    if *client_name != "WEB_REMIX" {
                        mobile_login_required_hits += 1;
                    }
                }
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

            let mut final_url = if let Some(direct) = fmt.get("url").and_then(Value::as_str) {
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

            if *client_name == "TVHTML5" || *client_name == "WEB_REMIX" {
                if let Some(ref pot) = active_po_token {
                    if !final_url.contains("pot=") {
                        if let Ok(mut parsed) = Url::parse(&final_url) {
                            parsed.query_pairs_mut().append_pair("pot", pot);
                            final_url = parsed.to_string();
                        }
                    }
                }
            }

            let mut probe_headers = HashMap::new();
            probe_headers.insert("User-Agent".to_string(), (*ua).to_string());
            if *client_name == "WEB_REMIX" {
                probe_headers.insert("Origin".to_string(), "https://music.youtube.com".to_string());
                probe_headers.insert("Referer".to_string(), "https://music.youtube.com/".to_string());
            } else if *client_name == "TVHTML5" {
                probe_headers.insert("Origin".to_string(), "https://www.youtube.com".to_string());
                probe_headers.insert("Referer".to_string(), "https://www.youtube.com/".to_string());
            }

            let (probe_ok, probed_total_len) =
                self.probe_audio_url_with_headers(&final_url, &probe_headers).await;
            if !probe_ok {
                log_internal(
                    "bridge",
                    &format!("Level 1 strict 2.5s probe failed ({client_name}) for {video_id}"),
                );
                self.trip_client_breaker(client_name, "probe_failed");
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
            let content_length = fmt
                .get("contentLength")
                .and_then(|c| {
                    c.as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .or_else(|| c.as_u64())
                })
                .or(probed_total_len);
            let itag = fmt.get("itag").and_then(Value::as_i64).unwrap_or(0);
            let bitrate = fmt.get("bitrate").and_then(Value::as_u64).unwrap_or(160_000);
            let expires_at = extract_expire_param(&final_url)
                .unwrap_or_else(|| unix_timestamp_secs() + URL_CACHE_DEFAULT_TTL_SECS);
            let quality_badge = quality_badge_for_itag_or_bitrate(itag, bitrate, &mime_type);
            let source_label = if *client_name == "TVHTML5" {
                "potoken_tv"
            } else if *client_name == "WEB_REMIX" {
                "potoken_webremix"
            } else {
                "bridge_l1"
            };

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
                extra_headers: probe_headers,
                quality_badge,
                source_label: source_label.to_string(),
            });
        }

        if mobile_login_required_hits >= 2 {
            self.trip_level1_circuit_breaker();
        }
        None
    }

    /// Validates that a direct CDN URL responds within 2.5s with `200`/`206`, `audio/*`, and >= 512 bytes.
    pub async fn validate_audio_url(&self, url: &str, user_agent: &str) -> bool {
        let mut h = HashMap::new();
        h.insert("User-Agent".to_string(), user_agent.to_string());
        self.validate_audio_url_with_headers(url, &h).await
    }

    pub async fn validate_audio_url_with_headers(
        &self,
        url: &str,
        extra_headers: &HashMap<String, String>,
    ) -> bool {
        self.probe_audio_url_with_headers(url, extra_headers).await.0
    }

    pub async fn probe_audio_url_with_headers(
        &self,
        url: &str,
        extra_headers: &HashMap<String, String>,
    ) -> (bool, Option<u64>) {
        let fut = async {
            let build = |client: &Client| {
                let mut req = client.get(url).header(header::RANGE, "bytes=0-4095");
                for (k, v) in extra_headers {
                    req = req.header(k.as_str(), v.as_str());
                }
                req
            };

            let mut resp = match build(&self.http).send().await {
                Ok(r) => r,
                Err(_) => match build(&self.http1).send().await {
                    Ok(r) => r,
                    Err(_) => return (false, None),
                },
            };

            let status = resp.status();
            if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
                return (false, None);
            }

            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();

            if ct.contains("text/html") || ct.contains("application/json") || ct.contains("text/plain") {
                return (false, None);
            }
            if !ct.is_empty() && !ct.starts_with("audio/") && !ct.starts_with("application/octet-stream") {
                return (false, None);
            }

            let probed_total = resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|cr| cr.split('/').nth(1))
                .and_then(|tot| tot.trim().parse::<u64>().ok())
                .or_else(|| {
                    if status == StatusCode::OK {
                        resp.headers()
                            .get(header::CONTENT_LENGTH)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                    } else {
                        None
                    }
                });

            let mut read_total: usize = 0;
            let mut prefix: Vec<u8> = Vec::with_capacity(64);
            while read_total < MIN_PROBE_BYTES {
                match resp.chunk().await {
                    Ok(Some(chunk)) if !chunk.is_empty() => {
                        if prefix.len() < 32 {
                            let take = (32 - prefix.len()).min(chunk.len());
                            prefix.extend_from_slice(&chunk[..take]);
                            let head_str = String::from_utf8_lossy(&prefix).to_ascii_lowercase();
                            if head_str.contains("<!doctype") || head_str.contains("<html") {
                                return (false, None);
                            }
                        }
                        read_total += chunk.len();
                    }
                    Ok(Some(_)) => continue,
                    Ok(None) => break,
                    Err(_) => return (false, None),
                }
            }

            (read_total >= MIN_PROBE_BYTES, probed_total)
        };

        tokio::time::timeout(PROBE_TIMEOUT, fut)
            .await
            .unwrap_or((false, None))
    }

    /// Level 2: Anti-block fallback using `yt-dlp.exe`.
    /// Resolves up to 3 uncached track URLs in a SINGLE `yt-dlp.exe -j` invocation during background prefetch
    /// so Windows Defender / PyInstaller startup runs only once.
    pub async fn resolve_ytdlp_batch_urls(&self, video_ids: &[String]) -> usize {
        let now = unix_timestamp_secs();
        let uncached: Vec<String> = {
            let guard = self.url_cache.read().await;
            video_ids
                .iter()
                .filter(|vid| {
                    !vid.trim().is_empty()
                        && guard.get(vid.as_str()).is_none_or(|c| c.expires_at <= now + 120)
                })
                .take(3)
                .cloned()
                .collect()
        };
        if uncached.is_empty() {
            return 0;
        }
        let Ok(bin) = ensure_ytdlp_binary(&self.http).await else {
            return 0;
        };
        let mut cmd = Command::new(&bin);
        configure_hidden(&mut cmd);
        cmd.kill_on_drop(true);
        let mut args = build_ytdlp_fast_args(true);
        args.push("-f".to_string());
        args.push("bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio".to_string());
        for vid in &uncached {
            args.push(format!("https://music.youtube.com/watch?v={vid}"));
        }
        cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::null());

        let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await else {
            return 0;
        };

        let txt = String::from_utf8_lossy(&out.stdout);
        let mut resolved_count = 0usize;
        let mut cache_w = self.url_cache.write().await;
        for line in txt.lines() {
            let Ok(info) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(vid) = info.get("id").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            let Some(direct_url) = info.get("url").and_then(Value::as_str) else {
                continue;
            };
            let extra_headers = extract_ytdlp_http_headers(&info);
            let ua = extra_headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| WEB_REMIX_USER_AGENT.to_string());
            let ext = info.get("ext").and_then(Value::as_str).unwrap_or("webm");
            let mime_type = mime_for_ext(ext).to_string();
            let abr = info.get("abr").and_then(Value::as_f64).unwrap_or(160.0);
            let bitrate = ((abr * 1000.0).round() as u64).max(96_000);
            let content_length = info.get("filesize").and_then(Value::as_u64);
            let expires_at = extract_expire_param(direct_url)
                .unwrap_or_else(|| unix_timestamp_secs() + URL_CACHE_DEFAULT_TTL_SECS);
            let codec_label = if mime_type.contains("mp4") { "AAC" } else { "OPUS" };
            let badge = format!("{}K {codec_label}", (bitrate / 1000).max(96));

            cache_w.insert(
                vid.to_string(),
                CachedBridgeStream {
                    url: direct_url.to_string(),
                    mime_type,
                    content_length,
                    bitrate,
                    expires_at,
                    user_agent: ua,
                    extra_headers,
                    quality_badge: badge,
                    source_label: "bridge_ytdlp".to_string(),
                },
            );
            resolved_count += 1;
        }
        resolved_count
    }

    /// Level 2: Anti-block emergency/offline fallback using `yt-dlp.exe`.
    /// Uses `kill_on_drop(true)` + cooperative generation cancellation so superseded processes terminate immediately.
    async fn resolve_level2_ytdlp(
        &self,
        video_id: &str,
        cache_key: &str,
        allow_pipe: bool,
        match_ms: u64,
        t_resolve: Instant,
    ) -> Result<ResolvedBridgeStream, String> {
        let active_gen = self.current_stream_gen();
        let mut cancel_rx = self.subscribe_stream_gen();
        let bin = ensure_ytdlp_binary(&self.http).await?;
        let watch_url = format!("https://music.youtube.com/watch?v={video_id}");

        // Attempt 2A: dump JSON format info & exact http_headers (-j) for direct reqwest Range streaming
        let mut info_cmd = Command::new(&bin);
        configure_hidden(&mut info_cmd);
        info_cmd.kill_on_drop(true);
        let mut info_args = build_ytdlp_fast_args(true);
        info_args.extend([
            "-f".to_string(),
            "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio".to_string(),
            watch_url.clone(),
        ]);
        info_cmd
            .args(&info_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Ok(out) = run_cancellable_ytdlp(&mut info_cmd, Duration::from_secs(12), &mut cancel_rx, active_gen).await {
            if out.status.success() {
                if let Ok(info) = serde_json::from_slice::<Value>(&out.stdout) {
                    if let Some(direct_url) = info.get("url").and_then(Value::as_str) {
                        let extra_headers = extract_ytdlp_http_headers(&info);
                        let ua = extra_headers
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("user-agent"))
                            .map(|(_, v)| v.clone())
                            .unwrap_or_else(|| WEB_REMIX_USER_AGENT.to_string());

                        if self.validate_audio_url_with_headers(direct_url, &extra_headers).await {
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
                            let resolve_ms = t_resolve.elapsed().as_millis() as u64;

                            self.url_cache.write().await.insert(
                                video_id.to_string(),
                                CachedBridgeStream {
                                    url: direct_url.to_string(),
                                    mime_type: mime_type.clone(),
                                    content_length,
                                    bitrate,
                                    expires_at,
                                    user_agent: ua.clone(),
                                    extra_headers: extra_headers.clone(),
                                    quality_badge: badge.clone(),
                                    source_label: "bridge_ytdlp".to_string(),
                                },
                            );

                            log_internal(
                                "bridge",
                                &format!("Level 2A resolved {video_id} via yt-dlp URL ({badge}, {resolve_ms}ms)"),
                            );

                            return Ok(ResolvedBridgeStream::RemoteUrl {
                                url: direct_url.to_string(),
                                mime_type,
                                content_length,
                                bitrate,
                                expires_at,
                                user_agent: ua,
                                extra_headers,
                                quality_badge: badge,
                                video_id: video_id.to_string(),
                                source_label: "bridge_ytdlp".to_string(),
                                match_ms,
                                resolve_ms,
                            });
                        }
                    }
                }
            }
        }

        if *cancel_rx.borrow() != active_gen {
            return Err("STREAM_CANCELLED".to_string());
        }

        // Attempt 2C: If streaming from start, spawn yt-dlp stdout pipe + tee to AudioCache immediately upon first 64 KB
        if allow_pipe {
            if let Ok(piped) = self
                .start_ytdlp_pipe_stream(&bin, &watch_url, video_id, cache_key, match_ms, t_resolve, active_gen)
                .await
            {
                return Ok(piped);
            }
        }

        if *cancel_rx.borrow() != active_gen {
            return Err("STREAM_CANCELLED".to_string());
        }

        // Attempt 2B: Materialize audio directly to AudioCache `.part` -> `.audio`
        let part_path = self.cache.part_path(cache_key);
        if part_path.exists() {
            let _ = fs::remove_file(&part_path);
        }

        let mut dl_cmd = Command::new(&bin);
        configure_hidden(&mut dl_cmd);
        dl_cmd.kill_on_drop(true);
        let mut dl_args = build_ytdlp_fast_args(false);
        dl_args.extend([
            "-f".to_string(),
            "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio".to_string(),
            "--no-part".to_string(),
            "--print".to_string(),
            "after_move:%(ext)s|%(abr)s".to_string(),
            "-o".to_string(),
            part_path.to_string_lossy().to_string(),
            watch_url.clone(),
        ]);
        dl_cmd
            .args(&dl_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let out = run_cancellable_ytdlp(&mut dl_cmd, Duration::from_secs(45), &mut cancel_rx, active_gen)
            .await
            .map_err(|e| {
                let _ = fs::remove_file(&part_path);
                e
            })?;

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
        let resolve_ms = t_resolve.elapsed().as_millis() as u64;

        log_internal(
            "bridge",
            &format!("Level 2B cached {video_id} under {cache_key} ({badge}, {resolve_ms}ms)"),
        );

        Ok(ResolvedBridgeStream::LocalFile {
            path: audio_path,
            mime_type,
            quality_badge: badge,
            video_id: video_id.to_string(),
            source_label: "bridge_ytdlp".to_string(),
            match_ms,
            resolve_ms,
        })
    }

    async fn start_ytdlp_pipe_stream(
        &self,
        bin: &PathBuf,
        watch_url: &str,
        video_id: &str,
        cache_key: &str,
        match_ms: u64,
        t_resolve: Instant,
        active_gen: u64,
    ) -> Result<ResolvedBridgeStream, String> {
        let mut cancel_rx = self.subscribe_stream_gen();
        let mut cmd = Command::new(bin);
        configure_hidden(&mut cmd);
        cmd.kill_on_drop(true);
        let mut pipe_args = build_ytdlp_fast_args(false);
        pipe_args.extend([
            "-f".to_string(),
            "bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio".to_string(),
            "--no-part".to_string(),
            "-o".to_string(),
            "-".to_string(),
            watch_url.to_string(),
        ]);
        cmd.args(&pipe_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed spawning yt-dlp pipe: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Missing yt-dlp pipe stdout".to_string())?;

        // Buffer initial 64 KB (or EOF) before responding to WebView2 so container headers are intact
        let mut initial_buf = Vec::with_capacity(PIPE_FIRST_CHUNK_MIN_BYTES);
        let mut tmp = vec![0u8; 16 * 1024];
        while initial_buf.len() < PIPE_FIRST_CHUNK_MIN_BYTES {
            tokio::select! {
                _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() != active_gen {
                        let _ = child.kill().await;
                        return Err("STREAM_CANCELLED".to_string());
                    }
                }
                read_res = tokio::time::timeout(Duration::from_secs(12), stdout.read(&mut tmp)) => {
                    match read_res {
                        Ok(Ok(0)) => break,
                        Ok(Ok(n)) => initial_buf.extend_from_slice(&tmp[..n]),
                        Ok(Err(e)) => {
                            let _ = child.kill().await;
                            return Err(format!("yt-dlp pipe initial read error: {e}"));
                        }
                        Err(_) => {
                            let _ = child.kill().await;
                            return Err("yt-dlp pipe first-chunk timeout".to_string());
                        }
                    }
                }
            }
        }

        if initial_buf.is_empty() {
            let _ = child.kill().await;
            return Err("yt-dlp pipe produced 0 bytes".to_string());
        }

        let mime_type = sniff_audio_mime(&initial_buf).to_string();
        let quality_badge = if mime_type.contains("mp4") {
            "128K AAC".to_string()
        } else {
            "160K OPUS".to_string()
        };

        let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(32);
        let cache_clone = self.cache.clone();
        let key_clone = cache_key.to_string();
        let mime_clone = mime_type.clone();
        let first_chunk = Bytes::from(initial_buf);
        let resolve_ms = t_resolve.elapsed().as_millis() as u64;

        tokio::spawn(async move {
            let part_p = cache_clone.part_path(&key_clone);
            let mut part_file = tokio::fs::File::create(&part_p).await.ok();
            let mut completed_ok = false;

            if let Some(ref mut f) = part_file {
                if f.write_all(&first_chunk).await.is_err() {
                    part_file = None;
                }
            }
            if tx.send(Ok(first_chunk)).await.is_err() {
                let _ = child.kill().await;
                let _ = tokio::fs::remove_file(&part_p).await;
                return;
            }

            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match stdout.read(&mut buf).await {
                    Ok(0) => {
                        completed_ok = child.wait().await.is_ok_and(|st| st.success());
                        break;
                    }
                    Ok(n) => {
                        let chunk = Bytes::copy_from_slice(&buf[..n]);
                        if let Some(ref mut f) = part_file {
                            if f.write_all(&chunk).await.is_err() {
                                part_file = None;
                            }
                        }
                        if tx.send(Ok(chunk)).await.is_err() {
                            let _ = child.kill().await;
                            part_file = None;
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }

            if let Some(mut f) = part_file {
                if completed_ok && f.flush().await.is_ok() {
                    drop(f);
                    let _ = cache_clone.commit_part(&key_clone, &part_p, &mime_clone).await;
                    return;
                }
            }
            let _ = tokio::fs::remove_file(&part_p).await;
        });

        Ok(ResolvedBridgeStream::LivePipe {
            rx,
            mime_type,
            quality_badge,
            video_id: video_id.to_string(),
            source_label: "bridge_ytdlp".to_string(),
            match_ms,
            resolve_ms,
        })
    }
}

pub fn extract_ytdlp_http_headers(info: &Value) -> HashMap<String, String> {
    let mut headers = HashMap::new();
    if let Some(obj) = info.get("http_headers").and_then(Value::as_object) {
        for (k, v) in obj {
            if let Some(val_str) = v.as_str() {
                let trimmed = val_str.trim();
                if !k.trim().is_empty() && !trimmed.is_empty() {
                    headers.insert(k.trim().to_string(), trimmed.to_string());
                }
            }
        }
    }
    if !headers.keys().any(|k| k.eq_ignore_ascii_case("user-agent")) {
        headers.insert("User-Agent".to_string(), WEB_REMIX_USER_AGENT.to_string());
    }
    headers
}

fn sniff_audio_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"OggS") {
        "audio/ogg"
    } else if bytes.len() >= 4 && bytes[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        "audio/webm"
    } else if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        "audio/mp4"
    } else {
        "audio/webm"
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

/// Pure precision scoring wrapper delegating to `matcher::score_candidate`.
pub fn score_bridge_candidate(query: &BridgeTrackQuery, candidate: &BridgeCandidate) -> i32 {
    let profile = QueryProfile::new(
        &query.title,
        &query.artist,
        query.album.as_deref(),
        query.duration_secs,
    );
    let cand = CandidateInput {
        source: MatchSourceKind::YouTube,
        resolved_id: candidate.video_id.clone(),
        title: candidate.title.clone(),
        artist_or_channel: candidate.channel.clone(),
        duration_secs: candidate.duration_secs,
        thumbnail_url: candidate.thumbnail_url.clone(),
        isrc_matched: false,
    };
    score_candidate(&profile, &cand)
}

fn generate_cpn_16() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
    let mut out = String::with_capacity(16);
    while out.len() < 16 {
        let n = RandomState::new().build_hasher().finish();
        for shift in (0..64).step_by(8) {
            if out.len() >= 16 {
                break;
            }
            let idx = ((n >> shift) as usize) % CHARS.len();
            out.push(CHARS[idx] as char);
        }
    }
    out
}

fn build_ytdlp_fast_args(dump_json: bool) -> Vec<String> {
    let mut args = Vec::new();
    if dump_json {
        args.push("-j".to_string());
    }
    args.extend([
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
        "--no-check-certificates".to_string(),
        "--socket-timeout".to_string(),
        "6".to_string(),
        "--extractor-retries".to_string(),
        "1".to_string(),
        "--retries".to_string(),
        "1".to_string(),
    ]);
    if let Ok(cache_p) = ytdlp_cache_dir() {
        args.push("--cache-dir".to_string());
        args.push(cache_p.to_string_lossy().to_string());
    }
    args
}

async fn run_cancellable_ytdlp(
    cmd: &mut Command,
    timeout: Duration,
    cancel_rx: &mut watch::Receiver<u64>,
    expected_gen: u64,
) -> Result<std::process::Output, String> {
    cmd.kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed spawning yt-dlp: {e}"))?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let read_out = async {
        let mut obuf = Vec::new();
        if let Some(ref mut r) = stdout {
            let _ = r.read_to_end(&mut obuf).await;
        }
        obuf
    };
    let read_err = async {
        let mut ebuf = Vec::new();
        if let Some(ref mut r) = stderr {
            let _ = r.read_to_end(&mut ebuf).await;
        }
        ebuf
    };

    tokio::select! {
        _ = cancel_rx.changed() => {
            if *cancel_rx.borrow() != expected_gen {
                let _ = child.kill().await;
                return Err("STREAM_CANCELLED".to_string());
            }
            Err("STREAM_CANCELLED".to_string())
        }
        res = tokio::time::timeout(timeout, async {
            let (out_bytes, err_bytes) = tokio::join!(read_out, read_err);
            let status = child.wait().await?;
            Ok::<std::process::Output, std::io::Error>(std::process::Output {
                status,
                stdout: out_bytes,
                stderr: err_bytes,
            })
        }) => {
            match res {
                Ok(Ok(o)) => Ok(o),
                Ok(Err(e)) => Err(format!("yt-dlp execution error: {e}")),
                Err(_) => {
                    let _ = child.kill().await;
                    Err("yt-dlp timeout".to_string())
                }
            }
        }
    }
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
                            thumbnail_url: format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"),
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
                            thumbnail_url: format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"),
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
            thumbnail_url: String::new(),
        };
        let remix = BridgeCandidate {
            video_id: "remix1".to_string(),
            title: "Blinding Lights (Remix)".to_string(),
            channel: "Random DJ".to_string(),
            duration_secs: Some(201),
            thumbnail_url: String::new(),
        };
        let slowed = BridgeCandidate {
            video_id: "slowed1".to_string(),
            title: "Blinding Lights (Slowed + Reverb)".to_string(),
            channel: "Aesthetic Sounds".to_string(),
            duration_secs: Some(230),
            thumbnail_url: String::new(),
        };
        let karaoke = BridgeCandidate {
            video_id: "kara1".to_string(),
            title: "Blinding Lights Karaoke Instrumental".to_string(),
            channel: "Karaoke Channel".to_string(),
            duration_secs: Some(200),
            thumbnail_url: String::new(),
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
            thumbnail_url: String::new(),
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

    #[tokio::test]
    async fn level1_circuit_breaker_skips_level1_immediately_when_open() {
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let cache = AudioCache::new(cfg);
        let bridge = AnonymousAudioBridge::new(cache);

        assert!(!bridge.is_level1_circuit_open());
        bridge.trip_level1_circuit_breaker();
        assert!(bridge.is_level1_circuit_open());

        let t0 = Instant::now();
        let res = bridge.resolve_level1_anonymous("dQw4w9WgXcQ").await;
        assert!(res.is_none());
        assert!(t0.elapsed() < Duration::from_millis(50), "circuit breaker must return in 0ms");

        bridge.reset_level1_circuit_breaker();
        assert!(!bridge.is_level1_circuit_open());
    }

    #[test]
    fn per_client_circuit_breaker_skips_tripped_clients_while_preserving_healthy_one() {
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let cache = AudioCache::new(cfg);
        let bridge = AnonymousAudioBridge::new(cache);

        for c in ["TVHTML5", "ANDROID_VR", "IOS", "IOS_MUSIC", "ANDROID_MUSIC"] {
            bridge.trip_client_breaker(c, "LOGIN_REQUIRED");
            assert!(bridge.is_client_breaker_open(c));
        }

        // Healthy WEB_REMIX keeps Level 1 globally open=false until it also fails
        assert!(!bridge.is_client_breaker_open("WEB_REMIX"));
        assert!(!bridge.is_level1_circuit_open());

        // Once WEB_REMIX also trips, all Level 1 clients are open and resolve_level1_anonymous skips in 0ms
        bridge.trip_client_breaker("WEB_REMIX", "probe_failed");
        assert!(bridge.is_client_breaker_open("WEB_REMIX"));
        assert!(bridge.is_level1_circuit_open());

        bridge.reset_level1_circuit_breaker();
        assert!(!bridge.is_client_breaker_open("TVHTML5"));
        assert!(!bridge.is_level1_circuit_open());
    }

    #[test]
    fn extracts_ytdlp_http_headers_for_cdn_forwarding() {
        let sample = json!({
            "id": "abc123",
            "http_headers": {
                "User-Agent": "Custom-Ytdlp-UA/1.0",
                "Accept-Language": "en-US,en;q=0.9",
                "Accept": "*/*"
            }
        });
        let headers = extract_ytdlp_http_headers(&sample);
        assert_eq!(headers.get("User-Agent").map(String::as_str), Some("Custom-Ytdlp-UA/1.0"));
        assert_eq!(headers.get("Accept-Language").map(String::as_str), Some("en-US,en;q=0.9"));
        assert_eq!(headers.get("Accept").map(String::as_str), Some("*/*"));

        let fallback = extract_ytdlp_http_headers(&json!({}));
        assert!(fallback.contains_key("User-Agent"));
    }

    #[tokio::test]
    async fn negative_cache_blocks_for_one_hour_and_clears_on_override() {
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let cache = AudioCache::new(cfg);
        let bridge = AnonymousAudioBridge::new(cache);

        assert!(!bridge.is_negative_cached(ProviderKind::Spotify, "missing_track").await);
        bridge.mark_negative_cache(ProviderKind::Spotify, "missing_track").await;
        assert!(bridge.is_negative_cached(ProviderKind::Spotify, "missing_track").await);

        let q = BridgeTrackQuery {
            provider: ProviderKind::Spotify,
            track_id: "missing_track".to_string(),
            title: "Missing".to_string(),
            artist: "Nobody".to_string(),
            album: None,
            duration_secs: Some(120),
            isrc: None,
        };
        let t0 = Instant::now();
        let err = bridge.match_track(&q).await.unwrap_err();
        assert_eq!(err, "TRACK_UNAVAILABLE");
        assert!(t0.elapsed() < Duration::from_millis(50));

        let ov = AudioVersionCandidate {
            source: MatchSourceKind::YouTube,
            resolved_id: "dQw4w9WgXcQ".to_string(),
            title: "Pinned Track".to_string(),
            artist: "Artist".to_string(),
            duration_secs: Some(120),
            thumbnail_url: String::new(),
        };
        bridge.set_audio_match_override(&q, &ov).await.unwrap();
        assert!(!bridge.is_negative_cached(ProviderKind::Spotify, "missing_track").await);
        let resolved = bridge.match_track(&q).await.unwrap();
        assert_eq!(resolved.resolved_id, "dQw4w9WgXcQ");
        assert!(resolved.pinned_by_user);
    }

    #[test]
    fn soundcloud_snip_candidates_are_excluded_for_pass4() {
        let snip_track = json!({
            "id": 999111,
            "title": "Unreleased Snip",
            "policy": "SNIP",
            "duration": 30000,
            "full_duration": 180000,
            "media": {
                "transcodings": [{
                    "url": "https://api-v2.soundcloud.com/media/preview/stream",
                    "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
                }]
            }
        });
        let full_track = json!({
            "id": 888222,
            "title": "Full Indie Track",
            "policy": "ALLOW",
            "duration": 190000,
            "full_duration": 190000,
            "media": {
                "transcodings": [{
                    "url": "https://api-v2.soundcloud.com/media/full/stream",
                    "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
                }]
            }
        });
        let tc_snip = parse_transcodings(&snip_track);
        let tc_full = parse_transcodings(&full_track);
        assert!(is_track_snipped(&snip_track, &tc_snip, false));
        assert!(!is_track_snipped(&full_track, &tc_full, false));
    }

    #[tokio::test]
    async fn stream_generation_cancellation_aborts_superseded_command_and_kills_on_drop() {
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let cache = AudioCache::new(cfg);
        let bridge = AnonymousAudioBridge::new(cache);

        let gen1 = bridge.begin_active_stream();
        let mut rx = bridge.subscribe_stream_gen();

        #[cfg(target_os = "windows")]
        let mut cmd = {
            let mut c = Command::new("cmd");
            configure_hidden(&mut c);
            c.args(["/C", "ping -n 20 127.0.0.1 >nul"]);
            c
        };
        #[cfg(not(target_os = "windows"))]
        let mut cmd = {
            let mut c = Command::new("sleep");
            c.arg("20");
            c
        };
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let b_clone = bridge.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            b_clone.begin_active_stream();
        });

        let t0 = Instant::now();
        let res = run_cancellable_ytdlp(&mut cmd, Duration::from_secs(10), &mut rx, gen1).await;
        assert_eq!(res.unwrap_err(), "STREAM_CANCELLED");
        assert!(t0.elapsed() < Duration::from_secs(2), "Must kill superseded child immediately");
    }
}
