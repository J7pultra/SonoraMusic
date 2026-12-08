use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::sync::Mutex;

use crate::auth::login_window::refresh_ytm_cookies_hidden;
use crate::auth::sapisid::{build_ytm_headers, unix_timestamp_secs, WEB_REMIX_USER_AGENT};
use crate::auth::{save_session, SharedAuth, CRITICAL_COOKIE_NAMES};
use crate::innertube::lyrics::fetch_lyrics_for_track;
use crate::innertube::parsers::{
    parse_account_menu, parse_album_response, parse_artist_response, parse_home_response,
    parse_library_section, parse_next_response, parse_playlist_response, parse_search_response,
    parse_search_suggestions,
};
use crate::models::{
    Album, ArtistProfile, HomeFeed, LibraryData, LyricsData, Playlist, SearchResults,
    SearchSuggestion, Track, UserAccount,
};

const YTM_API_BASE: &str = "https://music.youtube.com/youtubei/v1";

#[derive(Clone)]
pub struct InnerTubeClient {
    http: Client,
    auth: SharedAuth,
    app_handle: Arc<OnceLock<AppHandle>>,
    refresh_lock: Arc<Mutex<()>>,
    last_cookie_refresh: Arc<AtomicU64>,
}

impl InnerTubeClient {
    pub fn new(auth: SharedAuth) -> Self {
        let http = Client::builder()
            .user_agent(WEB_REMIX_USER_AGENT)
            .gzip(true)
            .timeout(Duration::from_secs(20))
            .build()
            .expect("Failed to build reqwest client");

        Self {
            http,
            auth,
            app_handle: Arc::new(OnceLock::new()),
            refresh_lock: Arc::new(Mutex::new(())),
            last_cookie_refresh: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        let _ = self.app_handle.set(app);
    }

    pub fn http(&self) -> &Client {
        &self.http
    }

    pub fn auth(&self) -> &SharedAuth {
        &self.auth
    }

    fn web_remix_context() -> Value {
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20241127.01.00",
                "hl": "es",
                "gl": "US"
            },
            "user": {
                "lockedSafetyMode": false
            }
        })
    }

    pub async fn post_web_remix(&self, endpoint: &str, mut body: Value) -> Result<Value, String> {
        let session = self.auth.read().await.clone();
        let headers = build_ytm_headers(&session);

        if let Some(obj) = body.as_object_mut() {
            obj.insert("context".to_string(), Self::web_remix_context());
        }

        let url = format!("{YTM_API_BASE}/{endpoint}?prettyPrint=false");
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Network error calling {endpoint}: {e}"))?;

        let status = resp.status();
        self.merge_response_cookies(resp.headers()).await;
        let text = resp
            .text()
            .await
            .map_err(|e| format!("Failed reading response from {endpoint}: {e}"))?;

        if !status.is_success() {
            return Err(format!(
                "InnerTube {endpoint} returned HTTP {status}: {}",
                text.chars().take(240).collect::<String>()
            ));
        }

        serde_json::from_str(&text)
            .map_err(|e| format!("Failed parsing JSON from {endpoint}: {e}"))
    }

    /// Calls `/youtubei/v1/player` with web/mobile audio client contexts to get direct or decipherable streams.
    pub async fn post_player(
        &self,
        video_id: &str,
        client_kind: PlayerClientKind,
        signature_timestamp: Option<u64>,
    ) -> Result<Value, String> {
        let session = self.auth.read().await.clone();
        let mut headers = match client_kind {
            PlayerClientKind::WebRemix => build_ytm_headers(&session),
            PlayerClientKind::IosMusic | PlayerClientKind::AndroidMusic => {
                reqwest::header::HeaderMap::new()
            }
        };

        let (context, ua, client_name_id, client_ver) = match client_kind {
            PlayerClientKind::IosMusic => (
                json!({
                    "client": {
                        "clientName": "IOS_MUSIC",
                        "clientVersion": "7.29.1",
                        "deviceMake": "Apple",
                        "deviceModel": "iPhone16,2",
                        "osName": "iOS",
                        "osVersion": "18.1.0.22B83",
                        "hl": "es",
                        "gl": "US"
                    }
                }),
                "com.google.ios.youtubemusic/7.29.1 (iPhone16,2; U; CPU iOS 18_1_0 like Mac OS X)",
                "26",
                "7.29.1",
            ),
            PlayerClientKind::AndroidMusic => (
                json!({
                    "client": {
                        "clientName": "ANDROID_MUSIC",
                        "clientVersion": "7.29.52",
                        "androidSdkVersion": 34,
                        "osName": "Android",
                        "osVersion": "14",
                        "hl": "es",
                        "gl": "US"
                    }
                }),
                "com.google.android.apps.youtube.music/7.29.52 (Linux; U; Android 14) gzip",
                "21",
                "7.29.52",
            ),
            PlayerClientKind::WebRemix => (
                Self::web_remix_context(),
                WEB_REMIX_USER_AGENT,
                "67",
                "1.20241127.01.00",
            ),
        };

        if let Ok(v) = ua.parse() {
            headers.insert(reqwest::header::USER_AGENT, v);
        }
        if let Ok(v) = client_name_id.parse() {
            headers.insert("X-Youtube-Client-Name", v);
        }
        if let Ok(v) = client_ver.parse() {
            headers.insert("X-Youtube-Client-Version", v);
        }

        let content_playback_ctx = match signature_timestamp {
            Some(sts) => json!({
                "signatureTimestamp": sts,
                "html5Preference": "HTML5_PREF_WANTS"
            }),
            None => json!({
                "html5Preference": "HTML5_PREF_WANTS"
            }),
        };

        let body = json!({
            "context": context,
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": {
                "contentPlaybackContext": content_playback_ctx
            }
        });

        let url = format!("{YTM_API_BASE}/player?prettyPrint=false");
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Player request failed: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("Player HTTP {}", resp.status()));
        }
        self.merge_response_cookies(resp.headers()).await;

        resp.json::<Value>()
            .await
            .map_err(|e| format!("Invalid player JSON: {e}"))
    }

    async fn merge_response_cookies(&self, headers: &reqwest::header::HeaderMap) {
        let mut updates: Vec<(String, String)> = Vec::new();
        for val in headers.get_all(reqwest::header::SET_COOKIE) {
            let Ok(raw) = val.to_str() else {
                continue;
            };
            let Some(kv) = raw.split(';').next() else {
                continue;
            };
            let Some((name, value)) = kv.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if !value.is_empty()
                && (CRITICAL_COOKIE_NAMES.contains(&name) || name.starts_with("__Secure-"))
            {
                updates.push((name.to_string(), value.to_string()));
            }
        }
        if updates.is_empty() {
            return;
        }
        let mut guard = self.auth.write().await;
        if !guard.is_authenticated() {
            return;
        }
        let mut changed = false;
        for (k, v) in updates {
            if guard.cookies.get(&k).map(String::as_str) != Some(v.as_str()) {
                guard.cookies.insert(k, v);
                changed = true;
            }
        }
        if changed {
            guard.updated_at = unix_timestamp_secs();
            let _ = save_session(&guard);
        }
    }

    async fn maybe_refresh_cookies_if_logged_out(&self) -> bool {
        let Some(app) = self.app_handle.get().cloned() else {
            return false;
        };
        let _guard = self.refresh_lock.lock().await;
        let now = unix_timestamp_secs();
        let last = self.last_cookie_refresh.load(Ordering::Relaxed);
        if now.saturating_sub(last) < 30 {
            return false;
        }
        self.last_cookie_refresh.store(now, Ordering::Relaxed);
        refresh_ytm_cookies_hidden(app, Arc::clone(&self.auth))
            .await
            .unwrap_or(false)
    }

    async fn verify_premium_via_web_or_player(&self) -> bool {
        let session = self.auth.read().await.clone();
        if !session.is_authenticated() {
            return false;
        }

        if let Ok(resp) = self
            .http
            .get("https://music.youtube.com/")
            .header(reqwest::header::COOKIE, session.cookie_header())
            .header(reqwest::header::USER_AGENT, WEB_REMIX_USER_AGENT)
            .timeout(Duration::from_secs(12))
            .send()
            .await
        {
            if let Ok(html) = resp.text().await {
                let logged_in = html.contains(r#""LOGGED_IN":true"#);
                if logged_in
                    && (html.contains(r#""HAS_MUSIC_SUBSCRIPTION":true"#)
                        || html.contains(r#""IS_SUBSCRIBER":true"#)
                        || html.contains(r#""IS_MUSIC_PREMIUM":true"#))
                {
                    return true;
                }
            }
        }

        if let Ok(payload) = self
            .post_player("Y0ZCbKKaJYY", PlayerClientKind::WebRemix, None)
            .await
        {
            if let Some(formats) = payload
                .pointer("/streamingData/adaptiveFormats")
                .and_then(|f| f.as_array())
            {
                if formats.iter().any(|f| {
                    matches!(f.get("itag").and_then(|i| i.as_i64()), Some(141 | 774))
                }) {
                    return true;
                }
            }
        }

        false
    }

    pub async fn fetch_account_info(&self) -> Result<Option<UserAccount>, String> {
        let session = self.auth.read().await.clone();
        if !session.is_authenticated() {
            return Ok(None);
        }

        let mut val = self
            .post_web_remix("account/account_menu", json!({ "deviceTheme": "DEVICE_THEME_SELECTED" }))
            .await?;

        if is_response_logged_in(&val) == Some(false) && self.maybe_refresh_cookies_if_logged_out().await {
            if let Ok(retried) = self
                .post_web_remix("account/account_menu", json!({ "deviceTheme": "DEVICE_THEME_SELECTED" }))
                .await
            {
                val = retried;
            }
        }

        let logged_in = is_response_logged_in(&val);
        let mut account = parse_account_menu(&val);
        if let Some(ref mut acc) = account {
            if logged_in == Some(true) && !acc.is_premium && self.verify_premium_via_web_or_player().await {
                acc.is_premium = true;
                acc.plan_label = "Premium".to_string();
            } else if logged_in == Some(false) {
                if let Some(prev) = session.account.as_ref() {
                    if prev.is_premium {
                        acc.is_premium = true;
                        acc.plan_label = prev.plan_label.clone();
                    }
                }
            }
            let mut guard = self.auth.write().await;
            guard.account = Some(acc.clone());
            let _ = save_session(&guard);
        }
        Ok(account)
    }

    pub async fn get_home(
        &self,
        continuation: Option<String>,
        params: Option<String>,
    ) -> Result<HomeFeed, String> {
        let body = if let Some(ctoken) = continuation {
            json!({ "continuation": ctoken })
        } else if let Some(p) = params {
            json!({ "browseId": "FEmusic_home", "params": p })
        } else {
            json!({ "browseId": "FEmusic_home" })
        };

        let val = self.post_web_remix("browse", body).await?;
        Ok(parse_home_response(&val))
    }

    pub async fn get_search_suggestions(&self, query: &str) -> Result<Vec<SearchSuggestion>, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let val = self
            .post_web_remix("music/get_search_suggestions", json!({ "input": trimmed }))
            .await?;
        Ok(parse_search_suggestions(&val))
    }

    pub async fn search(
        &self,
        query: &str,
        filter: Option<String>,
        continuation: Option<String>,
    ) -> Result<SearchResults, String> {
        let body = if let Some(ctoken) = continuation {
            json!({ "continuation": ctoken })
        } else {
            let params = match filter.as_deref() {
                Some("songs") => Some("EgWKAQIIAWoMEAMQBBAJEAoQBRAV"),
                Some("albums") => Some("EgWKAQIYAWoMEAMQBBAJEAoQBRAV"),
                Some("artists") => Some("EgWKAQIgAWoMEAMQBBAJEAoQBRAV"),
                Some("playlists") => Some("EgWKAQIoAWoMEAMQBBAJEAoQBRAV"),
                _ => None,
            };
            if let Some(p) = params {
                json!({ "query": query, "params": p })
            } else {
                json!({ "query": query })
            }
        };

        let val = self.post_web_remix("search", body).await?;
        Ok(parse_search_response(&val))
    }

    pub async fn get_library(&self) -> Result<LibraryData, String> {
        let (playlists_res, albums_res, artists_res, history_res) = tokio::join!(
            self.post_web_remix("browse", json!({ "browseId": "FEmusic_liked_playlists" })),
            self.post_web_remix("browse", json!({ "browseId": "FEmusic_liked_albums" })),
            self.post_web_remix(
                "browse",
                json!({ "browseId": "FEmusic_library_corpus_track_artists" })
            ),
            self.post_web_remix("browse", json!({ "browseId": "FEmusic_history" }))
        );

        let playlists = playlists_res
            .map(|v| parse_library_section(&v, "playlist"))
            .unwrap_or_default();
        let liked_albums = albums_res
            .map(|v| parse_library_section(&v, "album"))
            .unwrap_or_default();
        let artists = artists_res
            .map(|v| parse_library_section(&v, "artist"))
            .unwrap_or_default();
        let history = history_res
            .map(|v| parse_playlist_response("FEmusic_history", &v).tracks)
            .unwrap_or_default();

        Ok(LibraryData {
            playlists,
            liked_albums,
            artists,
            history,
            editable_playlist_ids: Vec::new(),
        })
    }

    pub async fn get_playlist(
        &self,
        browse_id: &str,
        continuation: Option<String>,
    ) -> Result<Playlist, String> {
        let normalized_id = if browse_id.starts_with("PL")
            || browse_id.starts_with("RD")
            || browse_id.starts_with("OLAK")
        {
            format!("VL{browse_id}")
        } else {
            browse_id.to_string()
        };

        let body = if let Some(ctoken) = continuation {
            json!({ "continuation": ctoken })
        } else {
            json!({ "browseId": normalized_id })
        };

        let mut val = self.post_web_remix("browse", body.clone()).await?;
        if is_response_logged_in(&val) == Some(false)
            && self.auth.read().await.is_authenticated()
            && self.maybe_refresh_cookies_if_logged_out().await
        {
            if let Ok(retried) = self.post_web_remix("browse", body).await {
                val = retried;
            }
        }
        Ok(parse_playlist_response(&normalized_id, &val))
    }

    pub async fn get_album(&self, browse_id: &str) -> Result<Album, String> {
        let val = self
            .post_web_remix("browse", json!({ "browseId": browse_id }))
            .await?;
        Ok(parse_album_response(browse_id, &val))
    }

    pub async fn get_artist(&self, browse_id: &str) -> Result<ArtistProfile, String> {
        let val = self
            .post_web_remix("browse", json!({ "browseId": browse_id }))
            .await?;
        Ok(parse_artist_response(browse_id, &val))
    }

    pub async fn get_next_queue(
        &self,
        video_id: &str,
        playlist_id: Option<String>,
    ) -> Result<(Vec<Track>, Option<String>), String> {
        let mut body = json!({
            "videoId": video_id,
            "isAudioOnly": true,
            "enablePersistentPlaylistPanel": true
        });
        if let Some(pid) = playlist_id {
            if !pid.is_empty() {
                body["playlistId"] = json!(pid);
            }
        } else {
            body["playlistId"] = json!(format!("RDAMVM{video_id}"));
        }

        let val = self.post_web_remix("next", body).await?;
        Ok(parse_next_response(&val))
    }

    pub async fn get_lyrics(
        &self,
        video_id: &str,
        title: &str,
        artist: &str,
        duration_seconds: Option<u64>,
    ) -> Result<LyricsData, String> {
        let lyrics_browse_id = if video_id.trim().is_empty() {
            None
        } else {
            self.get_next_queue(video_id, None)
                .await
                .map(|(_, browse_id)| browse_id)
                .unwrap_or(None)
        };

        fetch_lyrics_for_track(self, lyrics_browse_id, title, artist, duration_seconds).await
    }

    pub async fn set_like_status(&self, video_id: &str, like_status: &str) -> Result<(), String> {
        let endpoint = match like_status {
            "LIKE" => "like/like",
            "DISLIKE" => "like/dislike",
            _ => "like/removelike",
        };
        let _ = self
            .post_web_remix(
                endpoint,
                json!({
                    "target": {
                        "videoId": video_id
                    }
                }),
            )
            .await?;
        Ok(())
    }

    pub async fn send_playback_tracking(&self, base_url: &str, elapsed_sec: f64) -> Result<(), String> {
        let mut parsed = url::Url::parse(base_url).map_err(|e| format!("Invalid tracking URL: {e}"))?;
        let elapsed_str = format!("{:.1}", elapsed_sec.max(0.0));
        parsed
            .query_pairs_mut()
            .append_pair("ver", "2")
            .append_pair("el", "detailpage")
            .append_pair("ns", "yt")
            .append_pair("st", "0")
            .append_pair("et", &elapsed_str)
            .append_pair("cmt", &elapsed_str);

        let session = self.auth.read().await.clone();
        let headers = build_ytm_headers(&session);
        let _ = self
            .http
            .get(parsed.as_str())
            .headers(headers)
            .send()
            .await
            .map_err(|e| format!("Tracking ping failed: {e}"))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerClientKind {
    IosMusic,
    AndroidMusic,
    WebRemix,
}

fn is_response_logged_in(val: &Value) -> Option<bool> {
    let services = val
        .pointer("/responseContext/serviceTrackingParams")
        .and_then(|s| s.as_array())?;
    for svc in services {
        let Some(params) = svc.get("params").and_then(|p| p.as_array()) else {
            continue;
        };
        for p in params {
            let key = p.get("key").and_then(|k| k.as_str()).unwrap_or("");
            let value = p.get("value").and_then(|v| v.as_str()).unwrap_or("");
            if key == "logged_in" || key == "yt_li" {
                if value == "1" {
                    return Some(true);
                }
                if value == "0" {
                    return Some(false);
                }
            }
        }
    }
    None
}
