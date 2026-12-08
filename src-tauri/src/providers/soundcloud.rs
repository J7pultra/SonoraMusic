use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use regex::Regex;
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::RwLock;
use url::Url;

use crate::config::{
    atomic_write_json, read_json_or_default, save_config, soundcloud_client_id_path,
    soundcloud_session_path, soundcloud_webview_dir,
};
use crate::models::{
    Album, AlbumRef, AppConfig, ArtistProfile, ArtistRef, AuthStatus, HomeSection, LibraryData,
    MediaItem, Playlist, SearchResults, Track, UserAccount,
};
use crate::providers::{AccountSession, MusicProvider, ProviderKind};

const SOUNDCLOUD_API_BASE: &str = "https://api-v2.soundcloud.com";
const SOUNDCLOUD_WEB_BASE: &str = "https://soundcloud.com";
const SOUNDCLOUD_LOGIN_URL: &str = "https://soundcloud.com/signin";
const SOUNDCLOUD_LOGIN_WINDOW: &str = "soundcloud-login";
const TITLE_BRIDGE_PREFIX: &str = "__SONORA_SC__:";
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const SOUNDCLOUD_CAPTURE_INIT_SCRIPT: &str = r#"
(function () {
  if (window.__SONORA_SC_HOOKED__) return;
  window.__SONORA_SC_HOOKED__ = true;

  var state = {
    oauthToken: null,
    clientId: null,
    emittedToken: null
  };

  function emitIfReady() {
    if (!state.oauthToken) return;
    if (state.emittedToken === state.oauthToken && !state.clientId) return;
    state.emittedToken = state.oauthToken;
    var prevTitle = document.title || "SoundCloud";
    try {
      document.title = "__SONORA_SC__:" + JSON.stringify({
        oauthToken: state.oauthToken,
        clientId: state.clientId
      });
    } catch (e) {}
    setTimeout(function () {
      if (document.title && document.title.indexOf("__SONORA_SC__:") === 0) {
        document.title = prevTitle;
      }
    }, 80);
  }

  function scanCookie() {
    try {
      var m = document.cookie.match(/(?:^|;\s*)oauth_token=([^;]+)/);
      if (m && m[1]) {
        var tok = decodeURIComponent(m[1]).trim();
        if (tok && tok.length > 10 && tok !== "null" && tok !== "undefined") {
          state.oauthToken = tok;
          emitIfReady();
        }
      }
    } catch (e) {}
  }

  function inspectUrl(url) {
    if (!url || typeof url !== "string") return;
    var m = url.match(/[?&]client_id=([a-zA-Z0-9]{32})/);
    if (m && m[1]) {
      state.clientId = m[1];
    }
  }

  function inspectAuthHeader(val) {
    if (!val || typeof val !== "string") return;
    var m = val.match(/^OAuth\s+(.+)$/i);
    if (m && m[1]) {
      var tok = m[1].trim();
      if (tok.length > 10) {
        state.oauthToken = tok;
        emitIfReady();
      }
    }
  }

  var origFetch = window.fetch;
  if (origFetch) {
    window.fetch = function (input, init) {
      try {
        var url = typeof input === "string" ? input : (input && input.url ? input.url : "");
        inspectUrl(url);
        if (init && init.headers) {
          if (typeof init.headers.get === "function") {
            inspectAuthHeader(init.headers.get("Authorization") || init.headers.get("authorization"));
          } else if (typeof init.headers === "object") {
            inspectAuthHeader(init.headers.Authorization || init.headers.authorization);
          }
        }
      } catch (e) {}
      return origFetch.apply(this, arguments).then(function (resp) {
        scanCookie();
        return resp;
      });
    };
  }

  var origOpen = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (_method, url) {
    try {
      inspectUrl(url);
    } catch (e) {}
    return origOpen.apply(this, arguments);
  };

  var origSetHeader = XMLHttpRequest.prototype.setRequestHeader;
  XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    try {
      if (String(name).toLowerCase() === "authorization") {
        inspectAuthHeader(value);
      }
    } catch (e) {}
    return origSetHeader.apply(this, arguments);
  };

  setInterval(scanCookie, 700);
  window.addEventListener("load", scanCookie);
})();
"#;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SoundCloudSessionData {
    pub oauth_token: String,
    pub client_id: Option<String>,
    pub user_id: u64,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub is_premium: bool,
    pub plan_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ClientIdCache {
    client_id: String,
    updated_at: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedWebPayload {
    oauth_token: Option<String>,
    client_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SoundCloudTranscoding {
    pub url: String,
    pub protocol: String,
    pub mime_type: String,
    pub preset: String,
}

#[derive(Debug, Clone)]
pub struct SoundCloudCachedTrack {
    pub track: Track,
    pub policy: String,
    pub snipped: bool,
    pub transcodings: Vec<SoundCloudTranscoding>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundCloudStreamInfo {
    SnipFallback {
        title: String,
        artist: String,
        duration_seconds: Option<u64>,
    },
    DirectProgressive {
        url: String,
        quality_badge: String,
        content_type: String,
    },
    Hls {
        m3u8_url: String,
        quality_badge: String,
        content_type: String,
    },
}

#[derive(Clone)]
pub struct SoundCloudProvider {
    client: Client,
    session: Arc<RwLock<Option<SoundCloudSessionData>>>,
    client_id: Arc<RwLock<Option<String>>>,
    client_id_lock: Arc<tokio::sync::Mutex<()>>,
    track_cache: Arc<RwLock<HashMap<String, SoundCloudCachedTrack>>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn format_duration_text(secs: u64) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins}:{rem:02}")
}

pub fn normalize_sc_artwork(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let replaced = trimmed
        .replace("-large.", "-t500x500.")
        .replace("-t50x50.", "-t500x500.")
        .replace("-small.", "-t500x500.")
        .replace("-badge.", "-t500x500.");
    if replaced.starts_with("http://") {
        replaced.replacen("http://", "https://", 1)
    } else {
        replaced
    }
}

pub fn extract_client_id_from_js(js: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"client_id\s*:\s*["']([a-zA-Z0-9]{32})["']"#)
            .expect("valid SoundCloud client_id regex")
    });
    re.captures(js)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
}

pub fn extract_script_urls(html: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"https://a-v2\.sndcdn\.com/assets/[^\s"'<>]+\.js"#)
            .expect("valid SoundCloud script regex")
    });
    re.find_iter(html).map(|m| m.as_str().to_string()).collect()
}

pub fn load_soundcloud_session() -> Option<SoundCloudSessionData> {
    let path = soundcloud_session_path().ok()?;
    let data: SoundCloudSessionData = read_json_or_default(&path);
    if data.oauth_token.trim().is_empty() {
        None
    } else {
        Some(data)
    }
}

pub fn save_soundcloud_session(data: &SoundCloudSessionData) -> Result<(), String> {
    let path = soundcloud_session_path()?;
    atomic_write_json(&path, data).map_err(|e| format!("Failed saving SoundCloud session: {e}"))
}

pub fn clear_soundcloud_session_file() {
    if let Ok(path) = soundcloud_session_path() {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
    if let Ok(webview_dir) = soundcloud_webview_dir() {
        if webview_dir.exists() {
            let _ = fs::remove_dir_all(webview_dir);
        }
    }
}

fn detect_is_premium(me: &Value) -> (bool, String) {
    let sub_id = me
        .get("consumer_subscription")
        .and_then(|s| s.get("product"))
        .and_then(|p| p.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();

    if sub_id.contains("go-plus") || sub_id.contains("go+") || sub_id.contains("creator-pro") {
        return (true, "Go+".to_string());
    }

    if let Some(subs) = me.get("subscriptions").and_then(Value::as_array) {
        for sub in subs {
            let pid = sub
                .get("product")
                .and_then(|p| p.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if pid.contains("go-plus") || pid.contains("go+") || pid.contains("pro") {
                return (true, "Go+".to_string());
            }
        }
    }

    (false, "Free".to_string())
}

pub fn parse_transcodings(v: &Value) -> Vec<SoundCloudTranscoding> {
    let Some(arr) = v
        .get("media")
        .and_then(|m| m.get("transcodings"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    arr.iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?.trim().to_string();
            if url.is_empty() {
                return None;
            }
            let protocol = item
                .get("format")
                .and_then(|f| f.get("protocol"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let mime_type = item
                .get("format")
                .and_then(|f| f.get("mime_type"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let preset = item
                .get("preset")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            Some(SoundCloudTranscoding {
                url,
                protocol,
                mime_type,
                preset,
            })
        })
        .collect()
}

pub fn is_track_snipped(v: &Value, transcodings: &[SoundCloudTranscoding], is_premium: bool) -> bool {
    if is_premium {
        return false;
    }
    let policy = v
        .get("policy")
        .and_then(Value::as_str)
        .unwrap_or("ALLOW")
        .to_ascii_uppercase();
    let snipped = v.get("snipped").and_then(Value::as_bool).unwrap_or(false);
    if policy == "SNIP" || snipped {
        return true;
    }
    let dur_ms = v.get("duration").and_then(Value::as_u64).unwrap_or(0);
    let full_dur_ms = v.get("full_duration").and_then(Value::as_u64).unwrap_or(0);
    if dur_ms > 0 && dur_ms <= 35_000 && full_dur_ms > 45_000 {
        return true;
    }
    !transcodings.is_empty() && transcodings.iter().all(|t| t.url.contains("/preview"))
}

pub fn select_stream_from_transcodings(
    transcodings: &[SoundCloudTranscoding],
    is_snip: bool,
    is_premium: bool,
) -> Result<(bool, Option<SoundCloudTranscoding>, String), String> {
    if is_snip && !is_premium {
        return Ok((true, None, "160K OPUS".to_string()));
    }

    let playable: Vec<&SoundCloudTranscoding> = if is_premium {
        transcodings.iter().collect()
    } else {
        transcodings.iter().filter(|t| !t.url.contains("/preview")).collect()
    };

    if playable.is_empty() {
        if !transcodings.is_empty() || is_snip {
            return Ok((true, None, "160K OPUS".to_string()));
        }
        return Err("No hay streams disponibles para esta pista de SoundCloud".to_string());
    }

    if is_premium {
        if let Some(aac256) = playable
            .iter()
            .find(|t| t.preset.contains("aac_256") || t.preset.contains("abr_sq"))
        {
            return Ok((false, Some((*aac256).clone()), "256K AAC".to_string()));
        }
    }

    if let Some(prog_mp3) = playable
        .iter()
        .find(|t| t.protocol == "progressive" && t.mime_type.contains("mpeg"))
    {
        return Ok((false, Some((*prog_mp3).clone()), "128K MP3".to_string()));
    }

    if let Some(prog_any) = playable.iter().find(|t| t.protocol == "progressive") {
        let badge = if prog_any.mime_type.contains("aac") {
            "256K AAC"
        } else {
            "128K MP3"
        };
        return Ok((false, Some((*prog_any).clone()), badge.to_string()));
    }

    if let Some(hls_opus) = playable
        .iter()
        .find(|t| t.protocol == "hls" && t.mime_type.contains("opus"))
    {
        return Ok((false, Some((*hls_opus).clone()), "64K OPUS".to_string()));
    }

    if let Some(hls_aac) = playable
        .iter()
        .find(|t| t.protocol == "hls" && t.mime_type.contains("mp4"))
    {
        let badge = if hls_aac.preset.contains("256") {
            "256K AAC"
        } else {
            "128K AAC"
        };
        return Ok((false, Some((*hls_aac).clone()), badge.to_string()));
    }

    let first = playable[0];
    Ok((false, Some(first.clone()), "128K MP3".to_string()))
}

pub fn select_stream_from_track_json(
    v: &Value,
    is_premium: bool,
) -> Result<(bool, Option<SoundCloudTranscoding>, String), String> {
    let transcodings = parse_transcodings(v);
    let is_snip = is_track_snipped(v, &transcodings, is_premium);
    select_stream_from_transcodings(&transcodings, is_snip, is_premium)
}

impl SoundCloudProvider {
    pub fn new() -> Self {
        let client = Client::builder()
            .user_agent(BROWSER_USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| Client::new());

        let loaded = load_soundcloud_session();
        let initial_cid = loaded
            .as_ref()
            .and_then(|s| s.client_id.clone())
            .filter(|c| c.len() == 32);

        Self {
            client,
            session: Arc::new(RwLock::new(loaded)),
            client_id: Arc::new(RwLock::new(initial_cid)),
            client_id_lock: Arc::new(tokio::sync::Mutex::new(())),
            track_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn auth_status(&self) -> AuthStatus {
        let guard = self.session.read().await;
        match guard.as_ref() {
            Some(sess) if !sess.oauth_token.trim().is_empty() => {
                let name = sess
                    .display_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| sess.username.clone());
                AuthStatus {
                    authenticated: true,
                    account: Some(UserAccount {
                        name,
                        handle: Some(format!("SoundCloud • {}", sess.plan_label)),
                        avatar_url: sess.avatar_url.clone(),
                        is_premium: sess.is_premium,
                        plan_label: sess.plan_label.clone(),
                    }),
                }
            }
            _ => AuthStatus {
                authenticated: false,
                account: None,
            },
        }
    }

    pub async fn user_id(&self) -> Option<u64> {
        self.session.read().await.as_ref().map(|s| s.user_id)
    }

    pub async fn is_premium(&self) -> bool {
        self.session
            .read()
            .await
            .as_ref()
            .is_some_and(|s| s.is_premium)
    }

    pub async fn set_session(&self, data: SoundCloudSessionData) {
        if let Some(cid) = data.client_id.clone().filter(|c| c.len() == 32) {
            *self.client_id.write().await = Some(cid);
        }
        *self.session.write().await = Some(data);
    }

    pub async fn logout(&self) {
        *self.session.write().await = None;
        *self.track_cache.write().await = HashMap::new();
        clear_soundcloud_session_file();
    }

    pub async fn resolve_soundcloud_client_id(&self, force_refresh: bool) -> Result<String, String> {
        if !force_refresh {
            if let Some(cid) = self.client_id.read().await.clone() {
                if cid.len() == 32 {
                    return Ok(cid);
                }
            }
        }

        let _guard = self.client_id_lock.lock().await;

        if !force_refresh {
            if let Some(cid) = self.client_id.read().await.clone() {
                if cid.len() == 32 {
                    return Ok(cid);
                }
            }
            if let Ok(cid_path) = soundcloud_client_id_path() {
                let cached: ClientIdCache = read_json_or_default(&cid_path);
                if cached.client_id.len() == 32
                    && now_secs().saturating_sub(cached.updated_at) < 86_400
                {
                    *self.client_id.write().await = Some(cached.client_id.clone());
                    return Ok(cached.client_id);
                }
            }
        }

        let html = self
            .client
            .get(SOUNDCLOUD_WEB_BASE)
            .send()
            .await
            .map_err(|e| format!("No se pudo contactar soundcloud.com: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Error leyendo HTML de SoundCloud: {e}"))?;

        let script_urls = extract_script_urls(&html);
        if script_urls.is_empty() {
            return Err("No se encontraron scripts de assets en soundcloud.com".to_string());
        }

        // SoundCloud places the main app bundle containing client_id near the end.
        for script_url in script_urls.into_iter().rev().take(12) {
            let Ok(resp) = self.client.get(&script_url).send().await else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(js) = resp.text().await else {
                continue;
            };
            if let Some(cid) = extract_client_id_from_js(&js) {
                *self.client_id.write().await = Some(cid.clone());
                if let Ok(cid_path) = soundcloud_client_id_path() {
                    let _ = atomic_write_json(
                        &cid_path,
                        &ClientIdCache {
                            client_id: cid.clone(),
                            updated_at: now_secs(),
                        },
                    );
                }
                return Ok(cid);
            }
        }

        Err("No se pudo extraer un client_id válido de SoundCloud".to_string())
    }

    async fn oauth_token(&self) -> Option<String> {
        self.session
            .read()
            .await
            .as_ref()
            .map(|s| s.oauth_token.clone())
            .filter(|t| !t.trim().is_empty())
    }

    async fn api_request_json(
        &self,
        method: Method,
        path_or_url: &str,
        extra_query: &[(&str, String)],
    ) -> Result<Value, String> {
        let base_url = if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            path_or_url.to_string()
        } else {
            format!("{SOUNDCLOUD_API_BASE}{path_or_url}")
        };

        for attempt in 0..2 {
            let cid = self.resolve_soundcloud_client_id(attempt > 0).await?;
            let mut url =
                Url::parse(&base_url).map_err(|e| format!("URL inválida de SoundCloud: {e}"))?;
            let has_cid = url.query_pairs().any(|(k, _)| k == "client_id");
            {
                let mut pairs = url.query_pairs_mut();
                if !has_cid {
                    pairs.append_pair("client_id", &cid);
                }
                for (k, v) in extra_query {
                    pairs.append_pair(k, v);
                }
            }

            let mut req = self.client.request(method.clone(), url);
            if let Some(tok) = self.oauth_token().await {
                req = req.header("Authorization", format!("OAuth {tok}"));
            }

            let resp = req
                .send()
                .await
                .map_err(|e| format!("Error de red con SoundCloud API: {e}"))?;

            let status = resp.status();
            if (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN)
                && attempt == 0
            {
                *self.client_id.write().await = None;
                continue;
            }

            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(format!(
                    "SoundCloud API devolvió HTTP {}: {}",
                    status.as_u16(),
                    body.chars().take(180).collect::<String>()
                ));
            }

            if status == StatusCode::NO_CONTENT {
                return Ok(Value::Null);
            }

            let text = resp
                .text()
                .await
                .map_err(|e| format!("Error leyendo respuesta de SoundCloud: {e}"))?;
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            return serde_json::from_str::<Value>(&text)
                .map_err(|e| format!("JSON inválido de SoundCloud: {e}"));
        }

        Err("No se pudo completar la petición a SoundCloud API".to_string())
    }

    async fn parse_and_cache_track(&self, v: &Value, is_premium: bool) -> Option<Track> {
        let id = v
            .get("id")
            .and_then(|x| x.as_u64().map(|n| n.to_string()).or_else(|| x.as_str().map(String::from)))?;
        let title = v.get("title").and_then(Value::as_str)?.trim().to_string();
        if title.is_empty() {
            return None;
        }

        let user = v.get("user");
        let artist_name = user
            .and_then(|u| u.get("username"))
            .and_then(Value::as_str)
            .unwrap_or("Artista de SoundCloud")
            .to_string();
        let artist_id = user
            .and_then(|u| u.get("id"))
            .and_then(Value::as_u64)
            .map(|n| n.to_string());

        let duration_seconds = v
            .get("duration")
            .and_then(Value::as_u64)
            .map(|ms| ms / 1000);
        let duration_text = duration_seconds.map(format_duration_text);

        let raw_art = v
            .get("artwork_url")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                user.and_then(|u| u.get("avatar_url"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
            })
            .unwrap_or("");
        let thumbnail_url = normalize_sc_artwork(raw_art);

        let provider_uri = v
            .get("permalink_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let policy = v
            .get("policy")
            .and_then(Value::as_str)
            .unwrap_or("ALLOW")
            .to_ascii_uppercase();
        let snipped = v.get("snipped").and_then(Value::as_bool).unwrap_or(false);
        let transcodings = parse_transcodings(v);
        let quality_badge = select_stream_from_track_json(v, is_premium)
            .ok()
            .map(|(_, _, b)| b)
            .or_else(|| Some("128K MP3".to_string()));

        let album_title = v
            .get("publisher_metadata")
            .and_then(|p| p.get("album_title"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let isrc = v
            .get("publisher_metadata")
            .and_then(|p| p.get("isrc"))
            .and_then(Value::as_str)
            .map(String::from);

        let track = Track {
            id: id.clone(),
            title,
            artists: vec![ArtistRef {
                id: artist_id,
                name: artist_name,
            }],
            album: album_title.map(|name| AlbumRef { id: None, name }),
            duration_seconds,
            duration_text,
            thumbnail_url,
            like_status: None,
            set_video_id: None,
            playlist_id: None,
            is_explicit: false,
            provider: ProviderKind::SoundCloud,
            provider_uri,
            isrc,
            quality_badge,
        };

        if !transcodings.is_empty() || snipped || policy == "SNIP" {
            self.track_cache.write().await.insert(
                id,
                SoundCloudCachedTrack {
                    track: track.clone(),
                    policy,
                    snipped,
                    transcodings,
                },
            );
        }

        Some(track)
    }

    fn track_to_media_item(track: &Track) -> MediaItem {
        let subtitle = track
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        MediaItem {
            id: track.id.clone(),
            title: track.title.clone(),
            subtitle,
            thumbnail_url: track.thumbnail_url.clone(),
            item_type: "track".to_string(),
            video_id: Some(track.id.clone()),
            browse_id: None,
            playlist_id: track.playlist_id.clone(),
            artists: track.artists.clone(),
            album: track.album.clone(),
            duration_seconds: track.duration_seconds,
            duration_text: track.duration_text.clone(),
        }
    }

    fn playlist_json_to_summary(&self, v: &Value) -> Option<Playlist> {
        let id = v
            .get("id")
            .and_then(|x| x.as_u64().map(|n| n.to_string()).or_else(|| x.as_str().map(String::from)))?;
        let title = v.get("title").and_then(Value::as_str)?.trim().to_string();
        if title.is_empty() {
            return None;
        }
        let author = v
            .get("user")
            .and_then(|u| u.get("username"))
            .and_then(Value::as_str)
            .map(String::from);
        let raw_art = v
            .get("artwork_url")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                v.get("tracks")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|t| t.get("artwork_url"))
                    .and_then(Value::as_str)
            })
            .or_else(|| {
                v.get("user")
                    .and_then(|u| u.get("avatar_url"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("");
        let track_count = v
            .get("track_count")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let duration_text = v
            .get("duration")
            .and_then(Value::as_u64)
            .map(|ms| format_duration_text(ms / 1000));

        Some(Playlist {
            id,
            title,
            author,
            description: v
                .get("description")
                .and_then(Value::as_str)
                .map(String::from),
            thumbnail_url: normalize_sc_artwork(raw_art),
            track_count,
            duration_text,
            tracks: Vec::new(),
            continuation: None,
        })
    }

    async fn resolve_tracks_from_array(&self, raw_tracks: &[Value]) -> Vec<Track> {
        let is_prem = self.is_premium().await;
        let mut ordered_ids: Vec<String> = Vec::with_capacity(raw_tracks.len());
        let mut resolved: HashMap<String, Track> = HashMap::new();
        let mut missing_ids: Vec<String> = Vec::new();

        for item in raw_tracks {
            let Some(id_str) = item.get("id").and_then(|x| {
                x.as_u64()
                    .map(|n| n.to_string())
                    .or_else(|| x.as_str().map(String::from))
            }) else {
                continue;
            };
            ordered_ids.push(id_str.clone());
            if let Some(track) = self.parse_and_cache_track(item, is_prem).await {
                resolved.insert(id_str, track);
            } else {
                missing_ids.push(id_str);
            }
        }

        for chunk in missing_ids.chunks(50) {
            let ids_param = chunk.join(",");
            if let Ok(Value::Array(arr)) = self
                .api_request_json(Method::GET, "/tracks", &[("ids", ids_param)])
                .await
            {
                for tv in arr {
                    if let Some(track) = self.parse_and_cache_track(&tv, is_prem).await {
                        resolved.insert(track.id.clone(), track);
                    }
                }
            }
        }

        ordered_ids
            .into_iter()
            .filter_map(|id| resolved.remove(&id))
            .collect()
    }

    pub async fn get_playlist(&self, playlist_id: &str) -> Result<Playlist, String> {
        let clean_id = playlist_id.trim();
        let v = self
            .api_request_json(
                Method::GET,
                &format!("/playlists/{clean_id}"),
                &[("representation", "full".to_string())],
            )
            .await?;

        let mut pl = self
            .playlist_json_to_summary(&v)
            .ok_or_else(|| "Playlist de SoundCloud no encontrada".to_string())?;
        if let Some(raw_tracks) = v.get("tracks").and_then(Value::as_array) {
            pl.tracks = self.resolve_tracks_from_array(raw_tracks).await;
            if pl.track_count.is_none() {
                pl.track_count = Some(pl.tracks.len());
            }
        }
        Ok(pl)
    }

    pub async fn get_album(&self, album_id: &str) -> Result<Album, String> {
        let pl = self.get_playlist(album_id).await?;
        let artists = pl
            .author
            .clone()
            .map(|name| vec![ArtistRef { id: None, name }])
            .unwrap_or_default();
        Ok(Album {
            id: pl.id,
            title: pl.title,
            artists,
            year: None,
            thumbnail_url: pl.thumbnail_url,
            track_count: pl.track_count,
            duration_text: pl.duration_text,
            description: pl.description,
            audio_playlist_id: None,
            tracks: pl.tracks,
        })
    }

    pub async fn get_artist(&self, artist_id: &str) -> Result<ArtistProfile, String> {
        let clean_id = artist_id.trim();
        let user_path = format!("/users/{clean_id}");
        let tracks_path = format!("/users/{clean_id}/tracks");
        let albums_path = format!("/users/{clean_id}/albums");
        let tracks_q = [("limit", "25".to_string())];
        let albums_q = [("limit", "15".to_string())];
        let (user_res, tracks_res, albums_res) = tokio::join!(
            self.api_request_json(Method::GET, &user_path, &[]),
            self.api_request_json(Method::GET, &tracks_path, &tracks_q),
            self.api_request_json(Method::GET, &albums_path, &albums_q),
        );

        let user = user_res?;
        let name = user
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("Artista")
            .to_string();
        let description = user
            .get("description")
            .and_then(Value::as_str)
            .map(String::from);
        let thumbnail_url = user
            .get("avatar_url")
            .and_then(Value::as_str)
            .map(normalize_sc_artwork)
            .unwrap_or_default();
        let subscribers = user
            .get("followers_count")
            .and_then(Value::as_u64)
            .map(|n| format!("{n} seguidores"));

        let is_prem = self.is_premium().await;
        let mut top_songs = Vec::new();
        if let Ok(tv) = tracks_res {
            if let Some(arr) = tv.get("collection").and_then(Value::as_array) {
                for item in arr {
                    if let Some(t) = self.parse_and_cache_track(item, is_prem).await {
                        top_songs.push(t);
                    }
                }
            }
        }

        let mut albums = Vec::new();
        if let Ok(av) = albums_res {
            if let Some(arr) = av.get("collection").and_then(Value::as_array) {
                for item in arr {
                    if let Some(pl) = self.playlist_json_to_summary(item) {
                        albums.push(MediaItem {
                            id: pl.id.clone(),
                            title: pl.title,
                            subtitle: pl.author.unwrap_or_else(|| name.clone()),
                            thumbnail_url: pl.thumbnail_url,
                            item_type: "album".to_string(),
                            video_id: None,
                            browse_id: Some(pl.id.clone()),
                            playlist_id: Some(pl.id),
                            artists: vec![ArtistRef {
                                id: Some(clean_id.to_string()),
                                name: name.clone(),
                            }],
                            album: None,
                            duration_seconds: None,
                            duration_text: pl.duration_text,
                        });
                    }
                }
            }
        }

        Ok(ArtistProfile {
            id: clean_id.to_string(),
            name,
            description,
            thumbnail_url,
            subscribers,
            shuffle_playlist_id: None,
            radio_playlist_id: None,
            top_songs,
            songs_browse_id: None,
            albums,
            singles: Vec::new(),
            related_artists: Vec::new(),
        })
    }

    pub async fn set_like_track(&self, track_id: &str, like: bool) -> Result<(), String> {
        let uid = self
            .user_id()
            .await
            .ok_or_else(|| "Debes iniciar sesión en SoundCloud para dar Me gusta".to_string())?;
        let clean_id = track_id.trim();
        let path = format!("/users/{uid}/track_likes/{clean_id}");
        let method = if like { Method::PUT } else { Method::DELETE };
        self.api_request_json(method, &path, &[]).await?;
        Ok(())
    }

    pub async fn get_related_tracks(
        &self,
        track_id: &str,
        limit: usize,
    ) -> Result<Vec<Track>, String> {
        let clean_id = track_id.trim();
        let v = self
            .api_request_json(
                Method::GET,
                &format!("/tracks/{clean_id}/related"),
                &[("limit", limit.to_string())],
            )
            .await?;

        let is_prem = self.is_premium().await;
        let mut tracks = Vec::new();
        if let Some(arr) = v.get("collection").and_then(Value::as_array) {
            for item in arr {
                if let Some(t) = self.parse_and_cache_track(item, is_prem).await {
                    tracks.push(t);
                }
            }
        }
        Ok(tracks)
    }

    pub async fn get_track_info(&self, track_id: &str) -> Result<Track, String> {
        if let Some(cached) = self.track_cache.read().await.get(track_id).cloned() {
            return Ok(cached.track);
        }
        let v = self
            .api_request_json(Method::GET, &format!("/tracks/{track_id}"), &[])
            .await?;
        let is_prem = self.is_premium().await;
        self.parse_and_cache_track(&v, is_prem)
            .await
            .ok_or_else(|| "No se pudo leer información de la pista en SoundCloud".to_string())
    }

    pub async fn get_play_history(&self, limit: usize) -> Result<Vec<Track>, String> {
        let v = self
            .api_request_json(
                Method::GET,
                "/me/play-history/tracks",
                &[("limit", limit.to_string())],
            )
            .await?;

        let is_prem = self.is_premium().await;
        let mut tracks = Vec::new();
        if let Some(arr) = v.get("collection").and_then(Value::as_array) {
            for entry in arr {
                let tv = entry.get("track").unwrap_or(entry);
                if let Some(t) = self.parse_and_cache_track(tv, is_prem).await {
                    tracks.push(t);
                }
            }
        }
        Ok(tracks)
    }

    pub async fn get_library_data(&self) -> Result<LibraryData, String> {
        let (playlists_res, history_res) =
            tokio::join!(self.get_user_playlists(), self.get_play_history(40));
        let playlists = playlists_res
            .unwrap_or_default()
            .into_iter()
            .map(|pl| MediaItem {
                id: pl.id.clone(),
                title: pl.title,
                subtitle: pl.author.unwrap_or_else(|| "SoundCloud".to_string()),
                thumbnail_url: pl.thumbnail_url,
                item_type: "playlist".to_string(),
                video_id: None,
                browse_id: Some(pl.id.clone()),
                playlist_id: Some(pl.id),
                artists: Vec::new(),
                album: None,
                duration_seconds: None,
                duration_text: pl.duration_text,
            })
            .collect();
        Ok(LibraryData {
            playlists,
            liked_albums: Vec::new(),
            artists: Vec::new(),
            history: history_res.unwrap_or_default(),
            editable_playlist_ids: Vec::new(),
        })
    }

    pub async fn resolve_stream_info(&self, track_id: &str) -> Result<SoundCloudStreamInfo, String> {
        let is_prem = self.is_premium().await;
        let cached = self.track_cache.read().await.get(track_id).cloned();

        let (title, artist, duration_seconds, is_snip, transcodings) = if let Some(c) = cached {
            let is_snip = !is_prem
                && (c.policy == "SNIP"
                    || c.snipped
                    || (!c.transcodings.is_empty()
                        && c.transcodings.iter().all(|t| t.url.contains("/preview"))));
            let artist = c
                .track
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            (
                c.track.title,
                artist,
                c.track.duration_seconds,
                is_snip,
                c.transcodings,
            )
        } else {
            let v = self
                .api_request_json(Method::GET, &format!("/tracks/{track_id}"), &[])
                .await?;
            let track = self
                .parse_and_cache_track(&v, is_prem)
                .await
                .ok_or_else(|| "Pista de SoundCloud no encontrada".to_string())?;
            let artist = track
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let transcodings = parse_transcodings(&v);
            let is_snip = is_track_snipped(&v, &transcodings, is_prem);
            (track.title, artist, track.duration_seconds, is_snip, transcodings)
        };

        let (snip_fallback, chosen_opt, badge) =
            select_stream_from_transcodings(&transcodings, is_snip, is_prem)?;
        if snip_fallback {
            return Ok(SoundCloudStreamInfo::SnipFallback {
                title,
                artist,
                duration_seconds,
            });
        }
        let Some(trans) = chosen_opt else {
            return Ok(SoundCloudStreamInfo::SnipFallback {
                title,
                artist,
                duration_seconds,
            });
        };

        let resolved_json = self
            .api_request_json(Method::GET, &trans.url, &[])
            .await?;
        let signed_url = resolved_json
            .get("url")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| "SoundCloud no devolvió URL de stream firmada".to_string())?;

        if trans.protocol == "progressive" {
            let content_type = if trans.mime_type.contains("aac") || trans.mime_type.contains("mp4") {
                "audio/mp4"
            } else {
                "audio/mpeg"
            }
            .to_string();
            Ok(SoundCloudStreamInfo::DirectProgressive {
                url: signed_url,
                quality_badge: badge,
                content_type,
            })
        } else {
            let content_type = if trans.mime_type.contains("opus") {
                "audio/ogg"
            } else if trans.mime_type.contains("mp4") {
                "audio/mp4"
            } else {
                "audio/mpeg"
            }
            .to_string();
            Ok(SoundCloudStreamInfo::Hls {
                m3u8_url: signed_url,
                quality_badge: badge,
                content_type,
            })
        }
    }

    pub async fn fetch_me_with_token(
        &self,
        oauth_token: &str,
        captured_client_id: Option<&str>,
    ) -> Result<SoundCloudSessionData, String> {
        if let Some(cid) = captured_client_id.filter(|c| c.len() == 32) {
            *self.client_id.write().await = Some(cid.to_string());
        }
        let cid = self.resolve_soundcloud_client_id(false).await?;
        let url = format!("{SOUNDCLOUD_API_BASE}/me?client_id={cid}");
        let resp = self
            .client
            .get(&url)
            .header("Authorization", format!("OAuth {oauth_token}"))
            .send()
            .await
            .map_err(|e| format!("Error consultando /me en SoundCloud: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!(
                "SoundCloud /me devolvió HTTP {}",
                resp.status().as_u16()
            ));
        }

        let me: Value = resp
            .json()
            .await
            .map_err(|e| format!("JSON inválido en SoundCloud /me: {e}"))?;
        let user_id = me
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| "SoundCloud /me sin user_id".to_string())?;
        let username = me
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("Usuario")
            .to_string();
        let display_name = me
            .get("full_name")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let avatar_url = me
            .get("avatar_url")
            .and_then(Value::as_str)
            .map(normalize_sc_artwork)
            .filter(|s| !s.is_empty());
        let (is_premium, plan_label) = detect_is_premium(&me);

        Ok(SoundCloudSessionData {
            oauth_token: oauth_token.to_string(),
            client_id: Some(cid),
            user_id,
            username,
            display_name,
            avatar_url,
            is_premium,
            plan_label,
        })
    }
}

impl Default for SoundCloudProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicProvider for SoundCloudProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::SoundCloud
    }

    fn check_account(&self) -> BoxFuture<'_, Result<AccountSession, String>> {
        Box::pin(async move {
            let token = self
                .oauth_token()
                .await
                .ok_or_else(|| "Sin sesión de SoundCloud".to_string())?;
            let existing_cid = self.client_id.read().await.clone();
            let sess = self
                .fetch_me_with_token(&token, existing_cid.as_deref())
                .await?;
            let _ = save_soundcloud_session(&sess);
            self.set_session(sess.clone()).await;

            let name = sess
                .display_name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| sess.username.clone());

            Ok(AccountSession {
                provider: ProviderKind::SoundCloud,
                user_id: sess.user_id.to_string(),
                display_name: name,
                avatar_url: sess.avatar_url,
                is_premium: sess.is_premium,
                plan_label: sess.plan_label,
            })
        })
    }

    fn get_home(&self) -> BoxFuture<'_, Result<Vec<HomeSection>, String>> {
        Box::pin(async move {
            let is_prem = self.is_premium().await;
            let mixed_q = [("limit", "10".to_string())];
            let stream_q = [("limit", "20".to_string())];
            let (mixed_res, stream_res, history_res) = tokio::join!(
                self.api_request_json(Method::GET, "/mixed-selections", &mixed_q),
                self.api_request_json(Method::GET, "/stream", &stream_q),
                self.get_play_history(12),
            );

            let mut sections: Vec<HomeSection> = Vec::new();

            if let Ok(hist) = history_res {
                if !hist.is_empty() {
                    sections.push(HomeSection {
                        title: "Vuelve a escuchar".to_string(),
                        strapline: Some("TU HISTORIAL EN SOUNDCLOUD".to_string()),
                        items: hist.iter().map(Self::track_to_media_item).collect(),
                        is_quick_picks: true,
                    });
                }
            }

            if let Ok(mixed) = mixed_res {
                if let Some(arr) = mixed.get("collection").and_then(Value::as_array) {
                    for sel in arr {
                        let title = sel
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("Selecciones para ti")
                            .trim()
                            .to_string();
                        let strapline = sel
                            .get("description")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());

                        let mut items = Vec::new();
                        if let Some(playlists) = sel
                            .get("items")
                            .and_then(|i| i.get("collection"))
                            .and_then(Value::as_array)
                        {
                            for entry in playlists {
                                if let Some(pl) = self.playlist_json_to_summary(entry) {
                                    items.push(MediaItem {
                                        id: pl.id.clone(),
                                        title: pl.title,
                                        subtitle: pl
                                            .author
                                            .unwrap_or_else(|| "SoundCloud".to_string()),
                                        thumbnail_url: pl.thumbnail_url,
                                        item_type: "playlist".to_string(),
                                        video_id: None,
                                        browse_id: Some(pl.id.clone()),
                                        playlist_id: Some(pl.id),
                                        artists: Vec::new(),
                                        album: None,
                                        duration_seconds: None,
                                        duration_text: pl.duration_text,
                                    });
                                } else if let Some(t) =
                                    self.parse_and_cache_track(entry, is_prem).await
                                {
                                    items.push(Self::track_to_media_item(&t));
                                }
                            }
                        }

                        if !items.is_empty() {
                            sections.push(HomeSection {
                                title,
                                strapline,
                                items,
                                is_quick_picks: false,
                            });
                        }
                    }
                }
            }

            if let Ok(stream) = stream_res {
                if let Some(arr) = stream.get("collection").and_then(Value::as_array) {
                    let mut feed_items = Vec::new();
                    for entry in arr {
                        if let Some(tv) = entry.get("track") {
                            if let Some(t) = self.parse_and_cache_track(tv, is_prem).await {
                                feed_items.push(Self::track_to_media_item(&t));
                            }
                        } else if let Some(pv) = entry.get("playlist") {
                            if let Some(pl) = self.playlist_json_to_summary(pv) {
                                feed_items.push(MediaItem {
                                    id: pl.id.clone(),
                                    title: pl.title,
                                    subtitle: pl
                                        .author
                                        .unwrap_or_else(|| "Feed de seguidos".to_string()),
                                    thumbnail_url: pl.thumbnail_url,
                                    item_type: "playlist".to_string(),
                                    video_id: None,
                                    browse_id: Some(pl.id.clone()),
                                    playlist_id: Some(pl.id),
                                    artists: Vec::new(),
                                    album: None,
                                    duration_seconds: None,
                                    duration_text: pl.duration_text,
                                });
                            }
                        }
                    }
                    if !feed_items.is_empty() {
                        sections.push(HomeSection {
                            title: "Novedades de artistas que sigues".to_string(),
                            strapline: Some("STREAM DE SOUNDCLOUD".to_string()),
                            items: feed_items,
                            is_quick_picks: false,
                        });
                    }
                }
            }

            Ok(sections)
        })
    }

    fn get_user_playlists(&self) -> BoxFuture<'_, Result<Vec<Playlist>, String>> {
        Box::pin(async move {
            let uid = self
                .user_id()
                .await
                .ok_or_else(|| "Sin sesión de SoundCloud".to_string())?;

            let own_path = format!("/users/{uid}/playlists_without_albums");
            let own_q = [("limit", "50".to_string())];
            let lib_q = [("limit", "50".to_string())];
            let (own_res, lib_res) = tokio::join!(
                self.api_request_json(Method::GET, &own_path, &own_q),
                self.api_request_json(Method::GET, "/me/library/all", &lib_q),
            );

            let mut seen = HashSet::new();
            let mut playlists = Vec::new();

            if let Ok(own) = own_res {
                if let Some(arr) = own.get("collection").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(pl) = self.playlist_json_to_summary(item) {
                            if seen.insert(pl.id.clone()) {
                                playlists.push(pl);
                            }
                        }
                    }
                }
            }

            if let Ok(lib) = lib_res {
                if let Some(arr) = lib.get("collection").and_then(Value::as_array) {
                    for item in arr {
                        let pv = item.get("playlist").unwrap_or(item);
                        let is_playlist = item.get("playlist").is_some()
                            || pv.get("kind").and_then(Value::as_str) == Some("playlist");
                        if is_playlist {
                            if let Some(pl) = self.playlist_json_to_summary(pv) {
                                if seen.insert(pl.id.clone()) {
                                    playlists.push(pl);
                                }
                            }
                        }
                    }
                }
            }

            Ok(playlists)
        })
    }

    fn get_liked_tracks(&self) -> BoxFuture<'_, Result<Vec<Track>, String>> {
        Box::pin(async move {
            let uid = self
                .user_id()
                .await
                .ok_or_else(|| "Sin sesión de SoundCloud".to_string())?;
            let is_prem = self.is_premium().await;

            let mut tracks = Vec::new();
            let mut seen = HashSet::new();
            let mut next_url: Option<String> = Some(format!(
                "{SOUNDCLOUD_API_BASE}/users/{uid}/track_likes?limit=50"
            ));

            for _ in 0..4 {
                let Some(url) = next_url.take() else {
                    break;
                };
                let v = self.api_request_json(Method::GET, &url, &[]).await?;
                if let Some(arr) = v.get("collection").and_then(Value::as_array) {
                    for item in arr {
                        let tv = item.get("track").unwrap_or(item);
                        if let Some(mut t) = self.parse_and_cache_track(tv, is_prem).await {
                            t.like_status = Some("LIKE".to_string());
                            if seen.insert(t.id.clone()) {
                                tracks.push(t);
                            }
                        }
                    }
                }
                if tracks.len() >= 200 {
                    break;
                }
                next_url = v
                    .get("next_href")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .filter(|s| !s.trim().is_empty());
            }

            Ok(tracks)
        })
    }

    fn get_playlist_tracks(&self, id: &str) -> BoxFuture<'_, Result<Vec<Track>, String>> {
        let playlist_id = id.to_string();
        Box::pin(async move {
            let pl = self.get_playlist(&playlist_id).await?;
            Ok(pl.tracks)
        })
    }

    fn search(&self, query: &str) -> BoxFuture<'_, Result<SearchResults, String>> {
        let q = query.trim().to_string();
        Box::pin(async move {
            if q.is_empty() {
                return Ok(SearchResults {
                    top_result: None,
                    tracks: Vec::new(),
                    albums: Vec::new(),
                    artists: Vec::new(),
                    playlists: Vec::new(),
                    continuation: None,
                });
            }

            let is_prem = self.is_premium().await;
            let tracks_q = [("q", q.clone()), ("limit", "25".to_string())];
            let playlists_q = [("q", q.clone()), ("limit", "15".to_string())];
            let users_q = [("q", q), ("limit", "15".to_string())];
            let (tracks_res, playlists_res, users_res) = tokio::join!(
                self.api_request_json(Method::GET, "/search/tracks", &tracks_q),
                self.api_request_json(Method::GET, "/search/playlists_without_albums", &playlists_q),
                self.api_request_json(Method::GET, "/search/users", &users_q),
            );

            let mut tracks = Vec::new();
            if let Ok(tv) = tracks_res {
                if let Some(arr) = tv.get("collection").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(t) = self.parse_and_cache_track(item, is_prem).await {
                            tracks.push(t);
                        }
                    }
                }
            }

            let mut playlists = Vec::new();
            if let Ok(pv) = playlists_res {
                if let Some(arr) = pv.get("collection").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(pl) = self.playlist_json_to_summary(item) {
                            playlists.push(MediaItem {
                                id: pl.id.clone(),
                                title: pl.title,
                                subtitle: pl.author.unwrap_or_else(|| "Playlist".to_string()),
                                thumbnail_url: pl.thumbnail_url,
                                item_type: "playlist".to_string(),
                                video_id: None,
                                browse_id: Some(pl.id.clone()),
                                playlist_id: Some(pl.id),
                                artists: Vec::new(),
                                album: None,
                                duration_seconds: None,
                                duration_text: pl.duration_text,
                            });
                        }
                    }
                }
            }

            let mut artists = Vec::new();
            if let Ok(uv) = users_res {
                if let Some(arr) = uv.get("collection").and_then(Value::as_array) {
                    for u in arr {
                        let Some(uid) = u.get("id").and_then(Value::as_u64) else {
                            continue;
                        };
                        let name = u
                            .get("username")
                            .and_then(Value::as_str)
                            .unwrap_or("Usuario")
                            .to_string();
                        let followers = u
                            .get("followers_count")
                            .and_then(Value::as_u64)
                            .map(|n| format!("{n} seguidores"))
                            .unwrap_or_else(|| "Artista".to_string());
                        let avatar = u
                            .get("avatar_url")
                            .and_then(Value::as_str)
                            .map(normalize_sc_artwork)
                            .unwrap_or_default();
                        artists.push(MediaItem {
                            id: uid.to_string(),
                            title: name,
                            subtitle: followers,
                            thumbnail_url: avatar,
                            item_type: "artist".to_string(),
                            video_id: None,
                            browse_id: Some(uid.to_string()),
                            playlist_id: None,
                            artists: Vec::new(),
                            album: None,
                            duration_seconds: None,
                            duration_text: None,
                        });
                    }
                }
            }

            Ok(SearchResults {
                top_result: None,
                tracks,
                albums: Vec::new(),
                artists,
                playlists,
                continuation: None,
            })
        })
    }
}

pub async fn start_soundcloud_login(
    app: AppHandle,
    provider: SoundCloudProvider,
    config: Arc<RwLock<AppConfig>>,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(SOUNDCLOUD_LOGIN_WINDOW) {
        let _ = existing.set_focus();
        return Ok(());
    }

    let data_dir = soundcloud_webview_dir()?;
    let _ = fs::create_dir_all(&data_dir);

    let login_url = Url::parse(SOUNDCLOUD_LOGIN_URL)
        .map_err(|e| format!("URL inválida de login SoundCloud: {e}"))?;

    let completed = Arc::new(AtomicBool::new(false));
    let done_close = Arc::clone(&completed);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<CapturedWebPayload>();

    let win = WebviewWindowBuilder::new(
        &app,
        SOUNDCLOUD_LOGIN_WINDOW,
        WebviewUrl::External(login_url),
    )
    .title("Conectar SoundCloud — Sonora")
    .inner_size(980.0, 740.0)
    .min_inner_size(720.0, 600.0)
    .center()
    .resizable(true)
    .data_directory(data_dir)
    .initialization_script(SOUNDCLOUD_CAPTURE_INIT_SCRIPT)
    .on_document_title_changed(move |_w, title| {
        if let Some(json_str) = title.strip_prefix(TITLE_BRIDGE_PREFIX) {
            if let Ok(payload) = serde_json::from_str::<CapturedWebPayload>(json_str) {
                if payload
                    .oauth_token
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty())
                {
                    let _ = tx.send(payload);
                }
            }
        }
    })
    .build()
    .map_err(|e| format!("No se pudo abrir la ventana de SoundCloud: {e}"))?;

    let app_close = app.clone();
    win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Destroyed = ev {
            if !done_close.swap(true, Ordering::SeqCst) {
                let _ = app_close.emit("auth:login-cancelled", ());
            }
        }
    });

    let app_task = app.clone();
    let provider_task = provider.clone();

    tauri::async_runtime::spawn(async move {
        while let Ok(Some(payload)) =
            tokio::time::timeout(Duration::from_secs(300), rx.recv()).await
        {
            let Some(token) = payload.oauth_token.filter(|t| !t.trim().is_empty()) else {
                continue;
            };

            match provider_task
                .fetch_me_with_token(&token, payload.client_id.as_deref())
                .await
            {
                Ok(sess) => {
                    completed.store(true, Ordering::SeqCst);
                    let _ = save_soundcloud_session(&sess);
                    provider_task.set_session(sess).await;
                    {
                        let mut cfg = config.write().await;
                        cfg.active_provider = "soundcloud".to_string();
                        let _ = save_config(&cfg);
                        let _ = app_task.emit("config:updated", cfg.clone());
                    }
                    let status = provider_task.auth_status().await;
                    let _ = app_task.emit("provider:auth_changed", ProviderKind::SoundCloud);
                    let _ = app_task.emit("auth:changed", &status);
                    if let Some(w) = app_task.get_webview_window(SOUNDCLOUD_LOGIN_WINDOW) {
                        let _ = w.destroy();
                    }
                    return;
                }
                Err(_) => {
                    // Wait for next valid capture if temporary cookie wasn't ready
                    continue;
                }
            }
        }

        if let Some(w) = app_task.get_webview_window(SOUNDCLOUD_LOGIN_WINDOW) {
            let _ = w.destroy();
        }
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_extract_client_id_from_js() {
        let js = r#"var a=1;e.exports={client_id:"aBcDeFgHiJkLmNoPqRsTuVwXyZ123456",env:"prod"};"#;
        assert_eq!(
            extract_client_id_from_js(js).as_deref(),
            Some("aBcDeFgHiJkLmNoPqRsTuVwXyZ123456")
        );
        assert_eq!(extract_client_id_from_js("client_id:\"short\""), None);
    }

    #[test]
    fn test_normalize_sc_artwork() {
        assert_eq!(
            normalize_sc_artwork("https://i1.sndcdn.com/artworks-000123-abc-large.jpg"),
            "https://i1.sndcdn.com/artworks-000123-abc-t500x500.jpg"
        );
        assert_eq!(
            normalize_sc_artwork("http://i1.sndcdn.com/avatars-0001-large.png"),
            "https://i1.sndcdn.com/avatars-0001-t500x500.png"
        );
    }

    #[test]
    fn test_policy_snip_vs_progressive_mp3() {
        let snip_track = json!({
            "id": 1001,
            "title": "Go+ Track",
            "policy": "SNIP",
            "snipped": true,
            "media": {
                "transcodings": [
                    {
                        "url": "https://api-v2.soundcloud.com/media/1/stream/progressive",
                        "preset": "mp3_0_1",
                        "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
                    }
                ]
            }
        });

        let (is_snip_free, chosen_free, badge_free) =
            select_stream_from_track_json(&snip_track, false).unwrap();
        assert!(is_snip_free);
        assert!(chosen_free.is_none());
        assert_eq!(badge_free, "160K OPUS");

        let full_track = json!({
            "id": 1002,
            "title": "Free Full Track",
            "policy": "ALLOW",
            "snipped": false,
            "media": {
                "transcodings": [
                    {
                        "url": "https://api-v2.soundcloud.com/media/2/stream/hls",
                        "preset": "opus_0_0",
                        "format": { "protocol": "hls", "mime_type": "audio/ogg; codecs=\"opus\"" }
                    },
                    {
                        "url": "https://api-v2.soundcloud.com/media/2/stream/progressive",
                        "preset": "mp3_0_1",
                        "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
                    }
                ]
            }
        });

        let (is_snip_normal, chosen_normal, badge_normal) =
            select_stream_from_track_json(&full_track, false).unwrap();
        assert!(!is_snip_normal);
        assert_eq!(chosen_normal.unwrap().protocol, "progressive");
        assert_eq!(badge_normal, "128K MP3");

        let preview_only_track = json!({
            "id": 1003,
            "title": "Preview Only Track",
            "policy": "ALLOW",
            "snipped": false,
            "duration": 30000,
            "full_duration": 210000,
            "media": {
                "transcodings": [
                    {
                        "url": "https://api-v2.soundcloud.com/media/3/preview/hls",
                        "preset": "mp3_0_1",
                        "format": { "protocol": "progressive", "mime_type": "audio/mpeg" }
                    }
                ]
            }
        });

        let (is_snip_dur, chosen_dur, badge_dur) =
            select_stream_from_track_json(&preview_only_track, false).unwrap();
        assert!(is_snip_dur);
        assert!(chosen_dur.is_none());
        assert_eq!(badge_dur, "160K OPUS");
    }
}
