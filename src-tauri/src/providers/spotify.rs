use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::{Mutex, RwLock};
use url::Url;

use crate::config::{
    atomic_write_json, cleanup_legacy_spotify_cache, read_json_or_default, spotify_session_path,
    spotify_webview_dir,
};
use crate::models::{
    Album, AlbumRef, ArtistProfile, ArtistRef, AuthStatus, HomeSection, LibraryData, MediaItem,
    Playlist, SearchResults, Track, UserAccount,
};
use crate::providers::{AccountSession, MusicProvider, ProviderKind};

const SPOTIFY_LOGIN_URL: &str =
    "https://accounts.spotify.com/login?continue=https%3A%2F%2Fopen.spotify.com%2F";
const SPOTIFY_WEB_PLAYER_URL: &str = "https://open.spotify.com/";
const SPOTIFY_LOGIN_WINDOW: &str = "spotify-login";
const SPOTIFY_REFRESH_WINDOW: &str = "spotify-refresh";
const DEFAULT_APP_VERSION: &str = "1.2.52.442.g338a0275";
const PATHFINDER_V1_URL: &str = "https://api-partner.spotify.com/pathfinder/v1/query";
const PATHFINDER_V2_URL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const SPCLIENT_BASE: &str = "https://spclient.wg.spotify.com";
const TITLE_BRIDGE_PREFIX: &str = "__SONORA_SP__:";

fn fallback_pathfinder_hash(op: &str) -> Option<&'static str> {
    match op {
        "home" => Some("e8cedfc1aa7cc8bad7a83a3f39456164fbca7eb92dd626640a5910991ec898c0"),
        "libraryV3" => Some("83c39c86ce0bd2f045ba068154ef1bf7a75483951fa1c7f1bf28a77b9540f38c"),
        "fetchLibraryTracks" => Some("087278b20b743578a6262c2b0b4bcd20d879c503cc359a2285baf083ef944240"),
        "fetchPlaylist" => Some("9d10e82a075b6d371a5a8161fc8b1b802ca55971d52bb79d127a0251a432c57e"),
        "getAlbum" => Some("0b6ce3511e1b02e4a40fa95440f992acbe85080eb308af9194322d708fc1914f"),
        "queryArtistOverview" => Some("eafb1620d783ece118e72fbfede2b0064483e029d3c1aafafa1c2de0e25a89e7"),
        "searchDesktop" => Some("dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc"),
        "profileAttributes" => Some("08ffb4730af3746e04a8301396f20875dbbce10c75243803091a9274eacc8ac0"),
        "addToLibrary" => Some("896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148"),
        "removeFromLibrary" => Some("896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148"),
        "getTrack" => Some("e7b1bf4e95cb3d733d48b442f93006e9712fd504e8b88d7a82e6e3bac9306a6b"),
        _ => None,
    }
}

const SPOTIFY_CAPTURE_INIT_SCRIPT: &str = r#"
(function () {
  if (window.__SONORA_SP_HOOKED__) return;
  window.__SONORA_SP_HOOKED__ = true;

  var state = {
    accessToken: null,
    expiresAtMs: null,
    isAnonymous: null,
    clientToken: null,
    appVersion: null,
    username: null,
    displayName: null,
    avatarUrl: null,
    product: null,
    operationHashes: {},
    sentAuth: false
  };

  var lastSentHashCount = 0;

  function emitPayload(force) {
    var hashCount = Object.keys(state.operationHashes).length;
    var hasToken = Boolean(state.accessToken && state.clientToken);
    if (!force && state.isAnonymous !== true && !hasToken) return;
    if (!force && state.sentAuth && hashCount === lastSentHashCount) return;

    if (hasToken && state.isAnonymous === false) {
      state.sentAuth = true;
    }
    lastSentHashCount = hashCount;

    var prevTitle = document.title || "Spotify";
    try {
      var payload = JSON.stringify({
        accessToken: state.accessToken,
        expiresAtMs: state.expiresAtMs,
        isAnonymous: state.isAnonymous,
        clientToken: state.clientToken,
        appVersion: state.appVersion,
        username: state.username,
        displayName: state.displayName,
        avatarUrl: state.avatarUrl,
        product: state.product,
        operationHashes: state.operationHashes
      });
      document.title = "__SONORA_SP__:" + payload;
      setTimeout(function () {
        if (document.title && document.title.indexOf("__SONORA_SP__:") === 0) {
          document.title = prevTitle;
        }
      }, 40);
    } catch (_) {}
  }

  function recordOperation(opName, hash) {
    if (typeof opName === "string" && typeof hash === "string" && hash.length >= 32) {
      if (state.operationHashes[opName] !== hash) {
        state.operationHashes[opName] = hash;
        if (state.sentAuth) emitPayload(true);
      }
    }
  }

  function inspectUrlAndBody(urlStr, bodyText) {
    try {
      if (typeof urlStr === "string" && urlStr.indexOf("pathfinder/") !== -1) {
        var u = new URL(urlStr, location.origin);
        var qOp = u.searchParams.get("operationName");
        var qExt = u.searchParams.get("extensions");
        if (qOp && qExt) {
          try {
            var extObj = JSON.parse(qExt);
            recordOperation(qOp, extObj && extObj.persistedQuery && extObj.persistedQuery.sha256Hash);
          } catch (_) {}
        }
        if (typeof bodyText === "string" && bodyText.charAt(0) === "{") {
          try {
            var b = JSON.parse(bodyText);
            recordOperation(b && b.operationName, b && b.extensions && b.extensions.persistedQuery && b.extensions.persistedQuery.sha256Hash);
          } catch (_) {}
        }
      }
    } catch (_) {}
  }

  function inspectHeaders(headers) {
    if (!headers) return;
    try {
      var getH = typeof headers.get === "function"
        ? function (k) { return headers.get(k); }
        : function (k) {
            var lk = k.toLowerCase();
            for (var key in headers) {
              if (key.toLowerCase() === lk) return headers[key];
            }
            return null;
          };
      var auth = getH("authorization");
      if (auth && auth.indexOf("Bearer ") === 0) {
        var tok = auth.slice(7).trim();
        if (tok && tok.length > 20 && !state.accessToken) {
          state.accessToken = tok;
          if (state.isAnonymous === null) state.isAnonymous = false;
        }
      }
      var ct = getH("client-token");
      if (ct && ct.length > 10) {
        state.clientToken = ct.trim();
      }
      var ver = getH("spotify-app-version");
      if (ver) {
        state.appVersion = ver.trim();
      }
    } catch (_) {}
  }

  function inspectJsonResponse(urlStr, text) {
    if (!text || text.charAt(0) !== "{") return;
    try {
      var data = JSON.parse(text);
      if (urlStr.indexOf("/api/token") !== -1 || urlStr.indexOf("/get_access_token") !== -1) {
        if (typeof data.accessToken === "string") state.accessToken = data.accessToken;
        if (typeof data.accessTokenExpirationTimestampMs === "number") {
          state.expiresAtMs = data.accessTokenExpirationTimestampMs;
        }
        if (typeof data.isAnonymous === "boolean") state.isAnonymous = data.isAnonymous;
        emitPayload(state.isAnonymous === true);
      }
      if (urlStr.indexOf("clienttoken.spotify.com") !== -1) {
        var granted = data && data.granted_token && data.granted_token.token;
        if (typeof granted === "string") {
          state.clientToken = granted;
          emitPayload(false);
        }
      }
      if (data && data.data && data.data.me) {
        var me = data.data.me;
        var prof = me.profile || {};
        if (prof.username) state.username = prof.username;
        if (prof.name) state.displayName = prof.name;
        if (prof.avatar && prof.avatar.sources && prof.avatar.sources[0]) {
          state.avatarUrl = prof.avatar.sources[0].url;
        }
        if (me.account && me.account.product) state.product = me.account.product;
        if (state.sentAuth) emitPayload(true);
      }
    } catch (_) {}
  }

  function scanDomSession() {
    try {
      var el = document.getElementById("session");
      if (el && el.textContent) {
        var s = JSON.parse(el.textContent);
        if (typeof s.accessToken === "string") state.accessToken = s.accessToken;
        if (typeof s.accessTokenExpirationTimestampMs === "number") {
          state.expiresAtMs = s.accessTokenExpirationTimestampMs;
        }
        if (typeof s.isAnonymous === "boolean") state.isAnonymous = s.isAnonymous;
        emitPayload(state.isAnonymous === true);
      }
    } catch (_) {}
  }

  var origFetch = window.fetch;
  if (typeof origFetch === "function") {
    window.fetch = function (input, init) {
      var urlStr = typeof input === "string" ? input : (input && input.url) || "";
      if (init && init.headers) inspectHeaders(init.headers);
      if (input && input.headers) inspectHeaders(input.headers);
      inspectUrlAndBody(urlStr, init && typeof init.body === "string" ? init.body : null);

      return origFetch.apply(this, arguments).then(function (res) {
        try {
          if (
            urlStr.indexOf("/api/token") !== -1 ||
            urlStr.indexOf("/get_access_token") !== -1 ||
            urlStr.indexOf("clienttoken.spotify.com") !== -1 ||
            urlStr.indexOf("pathfinder/") !== -1
          ) {
            res.clone().text().then(function (txt) {
              inspectJsonResponse(urlStr, txt);
            }).catch(function () {});
          }
        } catch (_) {}
        return res;
      });
    };
  }

  var origOpen = XMLHttpRequest.prototype.open;
  var origSetHeader = XMLHttpRequest.prototype.setRequestHeader;
  var origSend = XMLHttpRequest.prototype.send;

  XMLHttpRequest.prototype.open = function (method, url) {
    this.__sonoraUrl = typeof url === "string" ? url : String(url || "");
    return origOpen.apply(this, arguments);
  };

  XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
    if (name && value) {
      var obj = {};
      obj[name] = value;
      inspectHeaders(obj);
    }
    return origSetHeader.apply(this, arguments);
  };

  XMLHttpRequest.prototype.send = function (body) {
    var urlStr = this.__sonoraUrl || "";
    inspectUrlAndBody(urlStr, typeof body === "string" ? body : null);
    this.addEventListener("load", function () {
      try {
        if (
          urlStr.indexOf("/api/token") !== -1 ||
          urlStr.indexOf("/get_access_token") !== -1 ||
          urlStr.indexOf("clienttoken.spotify.com") !== -1 ||
          urlStr.indexOf("pathfinder/") !== -1
        ) {
          inspectJsonResponse(urlStr, this.responseText || "");
        }
      } catch (_) {}
    });
    return origSend.apply(this, arguments);
  };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", scanDomSession);
  } else {
    scanDomSession();
  }
  setInterval(function () {
    scanDomSession();
    emitPayload(false);
  }, 600);
})();
"#;

pub fn detect_spotify_product_is_premium(product: &str) -> bool {
    let lower = product.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "free" || lower == "open" || lower.contains("ad-supported") {
        return false;
    }
    lower == "premium" || lower.starts_with("premium") || lower.contains("premium")
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct SpotifySessionData {
    pub access_token: String,
    pub client_token: String,
    pub expires_at: u64,
    pub app_version: String,
    pub operation_hashes: HashMap<String, String>,
    pub account: Option<UserAccount>,
    pub user_id: String,
    pub needs_cookie_clear: bool,
}

impl SpotifySessionData {
    pub fn is_authenticated(&self) -> bool {
        !self.access_token.trim().is_empty() && !self.client_token.trim().is_empty()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapturedWebPayload {
    access_token: Option<String>,
    expires_at_ms: Option<u64>,
    is_anonymous: Option<bool>,
    client_token: Option<String>,
    app_version: Option<String>,
    username: Option<String>,
    display_name: Option<String>,
    avatar_url: Option<String>,
    product: Option<String>,
    #[serde(default)]
    operation_hashes: HashMap<String, String>,
}

pub fn load_spotify_session() -> SpotifySessionData {
    spotify_session_path()
        .map(|p| read_json_or_default(&p))
        .unwrap_or_default()
}

pub fn save_spotify_session(data: &SpotifySessionData) -> Result<(), String> {
    let path = spotify_session_path()?;
    atomic_write_json(&path, data)
}

pub fn clear_spotify_session_file() -> Result<(), String> {
    let path = spotify_session_path()?;
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed removing spotify session: {e}"))?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct SpotifyProvider {
    pub session: Arc<RwLock<SpotifySessionData>>,
    pub http: Client,
    app_handle: Arc<OnceLock<AppHandle>>,
    refresh_lock: Arc<Mutex<()>>,
    hash_refresh_lock: Arc<Mutex<()>>,
    last_hash_refresh: Arc<AtomicU64>,
    track_cache: Arc<RwLock<HashMap<String, Track>>>,
}

impl SpotifyProvider {
    pub fn new(session: Arc<RwLock<SpotifySessionData>>) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
            .build()
            .expect("Failed building Spotify HTTP client");

        Self {
            session,
            http,
            app_handle: Arc::new(OnceLock::new()),
            refresh_lock: Arc::new(Mutex::new(())),
            hash_refresh_lock: Arc::new(Mutex::new(())),
            last_hash_refresh: Arc::new(AtomicU64::new(0)),
            track_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        let _ = self.app_handle.set(app);
    }

    pub fn session_state(&self) -> Arc<RwLock<SpotifySessionData>> {
        Arc::clone(&self.session)
    }

    pub async fn clear_session(&self) -> Result<(), String> {
        {
            let mut guard = self.session.write().await;
            *guard = SpotifySessionData {
                needs_cookie_clear: true,
                ..SpotifySessionData::default()
            };
        }
        self.track_cache.write().await.clear();
        let _ = cleanup_legacy_spotify_cache();
        clear_spotify_session_file()?;
        if let Ok(wv_dir) = spotify_webview_dir() {
            let _ = fs::remove_dir_all(&wv_dir);
        }
        Ok(())
    }

    pub async fn ensure_valid_token(&self) -> Result<(String, String, String), String> {
        let cur = self.session.read().await.clone();
        if !cur.is_authenticated() {
            return Err("No hay sesión activa en Spotify".to_string());
        }
        let app_ver = if cur.app_version.trim().is_empty() {
            DEFAULT_APP_VERSION.to_string()
        } else {
            cur.app_version.clone()
        };
        let now = now_secs();
        if cur.expires_at > now + 300 {
            return Ok((cur.access_token, cur.client_token, app_ver));
        }

        if let Some(app) = self.app_handle.get().cloned() {
            return self.refresh_spotify_web_token(app).await;
        }

        if cur.expires_at > now {
            return Ok((cur.access_token, cur.client_token, app_ver));
        }

        Err("El token de Spotify expiró; inicia sesión nuevamente".to_string())
    }

    pub async fn refresh_spotify_web_token(
        &self,
        app: AppHandle,
    ) -> Result<(String, String, String), String> {
        let _guard = self.refresh_lock.lock().await;

        // Re-check after acquiring lock in case another caller just refreshed
        {
            let cur = self.session.read().await;
            let now = now_secs();
            if cur.is_authenticated() && cur.expires_at > now + 300 {
                let ver = if cur.app_version.trim().is_empty() {
                    DEFAULT_APP_VERSION.to_string()
                } else {
                    cur.app_version.clone()
                };
                return Ok((cur.access_token.clone(), cur.client_token.clone(), ver));
            }
        }

        if let Some(old) = app.get_webview_window(SPOTIFY_REFRESH_WINDOW) {
            let _ = old.destroy();
        }

        let data_dir = spotify_webview_dir()?;
        let parsed_url = Url::parse(SPOTIFY_WEB_PLAYER_URL)
            .map_err(|e| format!("Invalid Spotify Web Player URL: {e}"))?;

        let (tx, rx) = tokio::sync::oneshot::channel::<Result<CapturedWebPayload, String>>();
        let tx_cell = Arc::new(std::sync::Mutex::new(Some(tx)));
        let tx_title = Arc::clone(&tx_cell);

        let win = WebviewWindowBuilder::new(
            &app,
            SPOTIFY_REFRESH_WINDOW,
            WebviewUrl::External(parsed_url),
        )
        .title("Sonora Spotify Refresh")
        .inner_size(800.0, 600.0)
        .visible(false)
        .skip_taskbar(true)
        .focused(false)
        .data_directory(data_dir)
        .initialization_script(SPOTIFY_CAPTURE_INIT_SCRIPT)
        .on_document_title_changed(move |_w, title| {
            if let Some(json_str) = title.strip_prefix(TITLE_BRIDGE_PREFIX) {
                if let Ok(payload) = serde_json::from_str::<CapturedWebPayload>(json_str) {
                    if payload.is_anonymous == Some(true) {
                        if let Some(sender) = tx_title.lock().unwrap().take() {
                            let _ = sender.send(Err("SESSION_EXPIRED".to_string()));
                        }
                    } else if payload.access_token.is_some() && payload.client_token.is_some() {
                        if let Some(sender) = tx_title.lock().unwrap().take() {
                            let _ = sender.send(Ok(payload));
                        }
                    }
                }
            }
        })
        .build()
        .map_err(|e| format!("No se pudo iniciar refresco oculto de Spotify: {e}"))?;

        let res = tokio::time::timeout(Duration::from_secs(12), rx).await;
        let _ = win.destroy();

        let payload = match res {
            Ok(Ok(Ok(p))) => p,
            Ok(Ok(Err(e))) if e == "SESSION_EXPIRED" => {
                let _ = self.clear_session().await;
                let _ = app.emit(
                    "auth:changed",
                    AuthStatus {
                        authenticated: false,
                        account: None,
                    },
                );
                return Err("La sesión de Spotify expiró; vuelve a iniciar sesión".to_string());
            }
            Ok(Ok(Err(e))) => return Err(e),
            Ok(Err(_)) | Err(_) => {
                return Err("Tiempo agotado refrescando la sesión de Spotify".to_string());
            }
        };

        let access = payload
            .access_token
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "No se recibió access_token al refrescar Spotify".to_string())?;
        let client_tok = payload
            .client_token
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "No se recibió client_token al refrescar Spotify".to_string())?;
        let expires_at = payload
            .expires_at_ms
            .map(|ms| ms / 1000)
            .unwrap_or_else(|| now_secs() + 3300);

        let app_ver = {
            let mut guard = self.session.write().await;
            guard.access_token = access.clone();
            guard.client_token = client_tok.clone();
            guard.expires_at = expires_at;
            if let Some(ver) = payload.app_version.filter(|v| !v.trim().is_empty()) {
                guard.app_version = ver;
            }
            for (k, v) in payload.operation_hashes {
                guard.operation_hashes.insert(k, v);
            }
            let _ = save_spotify_session(&guard);
            if guard.app_version.trim().is_empty() {
                DEFAULT_APP_VERSION.to_string()
            } else {
                guard.app_version.clone()
            }
        };

        Ok((access, client_tok, app_ver))
    }

    async fn resolve_pathfinder_hash(&self, op_name: &str) -> Result<String, String> {
        {
            let guard = self.session.read().await;
            if let Some(h) = guard.operation_hashes.get(op_name) {
                return Ok(h.clone());
            }
        }
        if let Some(h) = fallback_pathfinder_hash(op_name) {
            return Ok(h.to_string());
        }
        let _ = self.refresh_pathfinder_hashes(false).await;
        {
            let guard = self.session.read().await;
            if let Some(h) = guard.operation_hashes.get(op_name) {
                return Ok(h.clone());
            }
        }
        Err(format!("No hay hash Pathfinder disponible para {op_name}"))
    }

    pub async fn refresh_pathfinder_hashes(&self, force: bool) -> Result<usize, String> {
        let _guard = self.hash_refresh_lock.lock().await;
        let now = now_secs();
        let last = self.last_hash_refresh.load(Ordering::Relaxed);
        if !force && now.saturating_sub(last) < 30 {
            return Ok(0);
        }

        let html = self
            .http
            .get(SPOTIFY_WEB_PLAYER_URL)
            .send()
            .await
            .map_err(|e| format!("Failed fetching open.spotify.com: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Failed reading open.spotify.com HTML: {e}"))?;

        let wp_re = Regex::new(
            r#"https://open\.spotifycdn\.com/cdn/build/web-player/web-player\.[a-f0-9]+\.js"#,
        )
        .map_err(|e| e.to_string())?;
        let wp_url = wp_re
            .find(&html)
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| "Could not find web-player bundle URL".to_string())?;

        let wp_js = self
            .http
            .get(&wp_url)
            .send()
            .await
            .map_err(|e| format!("Failed fetching web-player bundle: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Failed reading web-player bundle: {e}"))?;

        let mut discovered = extract_pathfinder_hashes(&wp_js);

        if let Ok(cid_re) = Regex::new(r#"(\d+):"xpui-routes-search""#) {
            if let Some(cid) = cid_re
                .captures(&wp_js)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
            {
                let hash_pat = format!(r#"\b{}:"([a-f0-9]+)""#, regex::escape(&cid));
                if let Ok(ch_re) = Regex::new(&hash_pat) {
                    if let Some(ch_hash) = ch_re
                        .captures(&wp_js)
                        .and_then(|c| c.get(1))
                        .map(|m| m.as_str().to_string())
                    {
                        let search_js_url = format!(
                            "https://open.spotifycdn.com/cdn/build/web-player/xpui-routes-search.{ch_hash}.js"
                        );
                        if let Ok(resp) = self.http.get(&search_js_url).send().await {
                            if let Ok(search_js) = resp.text().await {
                                discovered.extend(extract_pathfinder_hashes(&search_js));
                            }
                        }
                    }
                }
            }
        }

        self.last_hash_refresh.store(now_secs(), Ordering::Relaxed);
        let count = discovered.len();
        if count > 0 {
            let mut guard = self.session.write().await;
            for (k, v) in discovered {
                guard.operation_hashes.insert(k, v);
            }
            let _ = save_spotify_session(&guard);
        }

        Ok(count)
    }

    async fn pathfinder_query(&self, op_name: &str, variables: Value) -> Result<Value, String> {
        let mut refreshed_hashes = false;

        for attempt in 0..3 {
            let hash = self.resolve_pathfinder_hash(op_name).await?;
            let body = json!({
                "variables": variables,
                "operationName": op_name,
                "extensions": {
                    "persistedQuery": {
                        "version": 1,
                        "sha256Hash": hash
                    }
                }
            });

            let (token, client_tok, app_ver) = self.ensure_valid_token().await?;
            let mut should_retry = false;

            for endpoint in [PATHFINDER_V1_URL, PATHFINDER_V2_URL] {
                let resp = self
                    .http
                    .post(endpoint)
                    .bearer_auth(&token)
                    .header("client-token", &client_tok)
                    .header("app-platform", "WebPlayer")
                    .header("spotify-app-version", &app_ver)
                    .header("Origin", "https://open.spotify.com")
                    .header("Referer", "https://open.spotify.com/")
                    .json(&body)
                    .send()
                    .await
                    .map_err(|e| format!("Spotify Pathfinder error: {e}"))?;

                let status = resp.status();
                if status == reqwest::StatusCode::UNAUTHORIZED {
                    if attempt == 0 {
                        if let Some(app) = self.app_handle.get().cloned() {
                            if self.refresh_spotify_web_token(app).await.is_ok() {
                                should_retry = true;
                                break;
                            }
                        }
                    }
                    return Err("Sesión de Spotify expirada (401)".to_string());
                }
                if status == reqwest::StatusCode::NOT_FOUND {
                    continue;
                }

                let txt = resp.text().await.unwrap_or_default();
                if !status.is_success() {
                    if !refreshed_hashes && txt.contains("PersistedQuery") {
                        refreshed_hashes = true;
                        let _ = self.refresh_pathfinder_hashes(true).await;
                        should_retry = true;
                        break;
                    }
                    return Err(format!("Spotify Pathfinder {op_name} HTTP {status}: {txt}"));
                }

                let parsed: Value = serde_json::from_str(&txt)
                    .map_err(|e| format!("Spotify Pathfinder JSON error: {e}"))?;

                if let Some(errs) = parsed.get("errors").and_then(|e| e.as_array()) {
                    if !errs.is_empty() {
                        let msg = errs
                            .first()
                            .and_then(|e| e.get("message"))
                            .and_then(|m| m.as_str())
                            .unwrap_or("Pathfinder error");
                        let data_empty = parsed
                            .get("data")
                            .is_none_or(|d| d.is_null() || d.as_object().is_some_and(|o| o.is_empty()));
                        if !refreshed_hashes && msg.contains("PersistedQuery") {
                            refreshed_hashes = true;
                            let _ = self.refresh_pathfinder_hashes(true).await;
                            should_retry = true;
                            break;
                        }
                        if data_empty {
                            return Err(format!("Spotify Pathfinder {op_name}: {msg}"));
                        }
                    }
                }
                return Ok(parsed);
            }

            if !should_retry && !refreshed_hashes {
                refreshed_hashes = true;
                if self.refresh_pathfinder_hashes(true).await.is_ok() {
                    continue;
                }
            }
            if !should_retry {
                break;
            }
        }

        Err(format!("No se pudo completar {op_name} en Spotify Pathfinder"))
    }

    async fn spclient_get(&self, path: &str) -> Result<Value, String> {
        let url = if path.starts_with("http") {
            path.to_string()
        } else {
            format!("{SPCLIENT_BASE}{path}")
        };

        for attempt in 0..2 {
            let (token, client_tok, app_ver) = self.ensure_valid_token().await?;
            let resp = self
                .http
                .get(&url)
                .bearer_auth(&token)
                .header("client-token", &client_tok)
                .header("app-platform", "WebPlayer")
                .header("spotify-app-version", &app_ver)
                .header("Accept", "application/json")
                .send()
                .await
                .map_err(|e| format!("SpClient request error: {e}"))?;

            let status = resp.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                if let Some(app) = self.app_handle.get().cloned() {
                    if self.refresh_spotify_web_token(app).await.is_ok() {
                        continue;
                    }
                }
            }
            let txt = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(format!("SpClient HTTP {status}: {txt}"));
            }
            return serde_json::from_str(&txt)
                .map_err(|e| format!("SpClient JSON parse error: {e}"));
        }

        Err("SpClient request failed".to_string())
    }

    async fn spotify_write_request(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        for attempt in 0..3 {
            let (token, client_tok, app_ver) = self.ensure_valid_token().await?;
            let mut req = self
                .http
                .request(method.clone(), url)
                .bearer_auth(&token)
                .header("client-token", &client_tok)
                .header("app-platform", "WebPlayer")
                .header("spotify-app-version", &app_ver)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json");
            if let Some(json_body) = body {
                req = req.json(json_body);
            }

            let resp = req
                .send()
                .await
                .map_err(|e| format!("Spotify write error: {e}"))?;

            let status = resp.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                if let Some(app) = self.app_handle.get().cloned() {
                    if self.refresh_spotify_web_token(app).await.is_ok() {
                        continue;
                    }
                }
            }

            if status == reqwest::StatusCode::TOO_MANY_REQUESTS && attempt < 2 {
                let wait_secs = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .unwrap_or(2)
                    .clamp(1, 10);
                tokio::time::sleep(Duration::from_secs(wait_secs)).await;
                continue;
            }

            let txt = resp.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(format!("Spotify HTTP {status}: {txt}"));
            }
            if txt.trim().is_empty() {
                return Ok(Value::Null);
            }
            return Ok(serde_json::from_str(&txt).unwrap_or(Value::Null));
        }

        Err("Spotify write request failed after retries".to_string())
    }

    async fn resolve_spotify_user_id(&self) -> Result<String, String> {
        {
            let cur = self.session.read().await;
            if !cur.user_id.trim().is_empty() {
                return Ok(cur.user_id.clone());
            }
        }
        let acc = self.fetch_account().await?;
        if !acc.user_id.trim().is_empty() && acc.user_id != "spotify_user" {
            return Ok(acc.user_id);
        }
        let (token, _, _) = self.ensure_valid_token().await?;
        let resp = self
            .http
            .get("https://api.spotify.com/v1/me")
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|e| format!("Failed resolving Spotify user id: {e}"))?;
        let val = resp
            .json::<Value>()
            .await
            .map_err(|e| format!("Invalid /v1/me response: {e}"))?;
        let uid = val
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "No se pudo determinar el usuario de Spotify".to_string())?
            .to_string();
        {
            let mut guard = self.session.write().await;
            guard.user_id = uid.clone();
            let _ = save_spotify_session(&guard);
        }
        Ok(uid)
    }

    pub async fn set_like_track(&self, track_id: &str, like: bool) -> Result<(), String> {
        let clean = clean_spotify_id(track_id, "spotify:track:")
            .ok_or_else(|| "ID de canción inválido para Spotify".to_string())?;
        let encoded = url::form_urlencoded::byte_serialize(clean.as_bytes()).collect::<String>();
        let api_url = format!("https://api.spotify.com/v1/me/tracks?ids={encoded}");
        let method = if like {
            reqwest::Method::PUT
        } else {
            reqwest::Method::DELETE
        };

        if self.spotify_write_request(method, &api_url, None).await.is_ok() {
            return Ok(());
        }

        let uri = format!("spotify:track:{clean}");
        let op = if like { "addToLibrary" } else { "removeFromLibrary" };
        let _ = self
            .pathfinder_query(op, json!({ "libraryItemUris": [uri] }))
            .await?;
        Ok(())
    }

    pub async fn create_playlist(
        &self,
        name: &str,
        description: Option<&str>,
        is_public: bool,
    ) -> Result<Playlist, String> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("El nombre de la playlist no puede estar vacío".to_string());
        }
        let user_id = self.resolve_spotify_user_id().await?;
        let encoded_uid = url::form_urlencoded::byte_serialize(user_id.as_bytes()).collect::<String>();
        let payload = build_create_playlist_payload(clean_name, description, is_public);

        let primary_url = format!("https://api.spotify.com/v1/users/{encoded_uid}/playlists");
        let resp_val = match self
            .spotify_write_request(reqwest::Method::POST, &primary_url, Some(&payload))
            .await
        {
            Ok(v) => v,
            Err(primary_err) => {
                match self
                    .spotify_write_request(
                        reqwest::Method::POST,
                        "https://api.spotify.com/v1/me/playlists",
                        Some(&payload),
                    )
                    .await
                {
                    Ok(v) => v,
                    Err(_) => {
                        let rootlist_url = format!(
                            "{SPCLIENT_BASE}/playlist/v2/user/{encoded_uid}/rootlist"
                        );
                        self.spotify_write_request(
                            reqwest::Method::POST,
                            &rootlist_url,
                            Some(&payload),
                        )
                        .await
                        .map_err(|_| primary_err)?
                    }
                }
            }
        };

        let pid = resp_val
            .get("id")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                resp_val
                    .get("uri")
                    .and_then(Value::as_str)
                    .map(id_from_uri)
                    .filter(|s| !s.is_empty())
            })
            .ok_or_else(|| "Spotify no devolvió el ID de la playlist creada".to_string())?;

        let author = self
            .session
            .read()
            .await
            .account
            .as_ref()
            .map(|a| a.name.clone())
            .filter(|n| !n.trim().is_empty())
            .or_else(|| Some(user_id));

        let thumbnail_url = pick_pf_cover(resp_val.get("images"));

        Ok(Playlist {
            id: pid.to_string(),
            title: resp_val
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(clean_name)
                .to_string(),
            author,
            description: description
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from),
            thumbnail_url,
            track_count: Some(0),
            duration_text: None,
            tracks: Vec::new(),
            continuation: None,
        })
    }

    pub async fn add_tracks_to_playlist(
        &self,
        playlist_id: &str,
        track_ids: &[String],
    ) -> Result<(), String> {
        let clean_pid = clean_spotify_id(playlist_id, "spotify:playlist:")
            .ok_or_else(|| "ID de playlist inválido".to_string())?;
        let batches = build_add_tracks_batches(track_ids);
        if batches.is_empty() {
            return Err("No hay canciones válidas de Spotify para añadir".to_string());
        }
        let encoded_pid = url::form_urlencoded::byte_serialize(clean_pid.as_bytes()).collect::<String>();
        let url = format!("https://api.spotify.com/v1/playlists/{encoded_pid}/tracks");
        for batch in batches {
            let _ = self
                .spotify_write_request(reqwest::Method::POST, &url, Some(&batch))
                .await?;
        }
        Ok(())
    }

    pub async fn remove_tracks_from_playlist(
        &self,
        playlist_id: &str,
        track_ids: &[String],
    ) -> Result<(), String> {
        let clean_pid = clean_spotify_id(playlist_id, "spotify:playlist:")
            .ok_or_else(|| "ID de playlist inválido".to_string())?;
        let batches = build_remove_tracks_batches(track_ids);
        if batches.is_empty() {
            return Err("No hay canciones válidas de Spotify para quitar".to_string());
        }
        let encoded_pid = url::form_urlencoded::byte_serialize(clean_pid.as_bytes()).collect::<String>();
        let url = format!("https://api.spotify.com/v1/playlists/{encoded_pid}/tracks");
        for batch in batches {
            let _ = self
                .spotify_write_request(reqwest::Method::DELETE, &url, Some(&batch))
                .await?;
        }
        Ok(())
    }

    pub async fn update_playlist_details(
        &self,
        playlist_id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<(), String> {
        let clean_pid = clean_spotify_id(playlist_id, "spotify:playlist:")
            .ok_or_else(|| "ID de playlist inválido".to_string())?;
        let payload = build_update_playlist_payload(name, description)?;
        let encoded_pid = url::form_urlencoded::byte_serialize(clean_pid.as_bytes()).collect::<String>();
        let url = format!("https://api.spotify.com/v1/playlists/{encoded_pid}");
        let _ = self
            .spotify_write_request(reqwest::Method::PUT, &url, Some(&payload))
            .await?;
        Ok(())
    }

    pub async fn fetch_account(&self) -> Result<AccountSession, String> {
        let cur = self.session.read().await.clone();
        let mut user_id = cur.user_id.clone();
        let mut display_name = cur
            .account
            .as_ref()
            .map(|a| a.name.clone())
            .filter(|n| !n.trim().is_empty() && n != "Cuenta de Spotify")
            .unwrap_or_default();
        let mut avatar_url = cur.account.as_ref().and_then(|a| a.avatar_url.clone());
        let mut is_premium = cur.account.as_ref().is_some_and(|a| a.is_premium);
        let mut saw_authoritative_tier = false;

        if let Ok(pf) = self.pathfinder_query("profileAttributes", json!({})).await {
            let me = pf.pointer("/data/me").unwrap_or(&Value::Null);
            if let Some(u) = me.pointer("/profile/username").and_then(|v| v.as_str()) {
                if !u.trim().is_empty() {
                    user_id = u.to_string();
                }
            }
            if let Some(name) = me.pointer("/profile/name").and_then(|v| v.as_str()) {
                if !name.trim().is_empty() {
                    display_name = name.to_string();
                }
            }
            if let Some(av) = me
                .pointer("/profile/avatar/sources/0/url")
                .and_then(|v| v.as_str())
            {
                avatar_url = Some(av.to_string());
            }
            if let Some(prod) = me.pointer("/account/product").and_then(|v| v.as_str()) {
                is_premium = detect_spotify_product_is_premium(prod);
                saw_authoritative_tier = true;
            }
        }

        if let Ok(ps) = self.spclient_get("/melody/v1/product_state").await {
            let prod_type = ps.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let prod_cat = ps.get("catalogue").and_then(|v| v.as_str()).unwrap_or("");
            let type_prem = detect_spotify_product_is_premium(prod_type);
            let cat_prem = detect_spotify_product_is_premium(prod_cat);
            let on_demand = ps
                .get("on-demand")
                .and_then(|v| v.as_str())
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            if type_prem || cat_prem || on_demand {
                is_premium = true;
                saw_authoritative_tier = true;
            } else if ps
                .get("streaming-rules")
                .and_then(|v| v.as_str())
                .is_some_and(|rules| rules.contains("shuffle-mode"))
                || prod_type.eq_ignore_ascii_case("free")
                || prod_cat.eq_ignore_ascii_case("free")
            {
                is_premium = false;
                saw_authoritative_tier = true;
            }
        }

        if !saw_authoritative_tier || !is_premium {
            if let Ok((token, _, _)) = self.ensure_valid_token().await {
                if let Ok(resp) = self
                    .http
                    .get("https://api.spotify.com/v1/me")
                    .bearer_auth(&token)
                    .send()
                    .await
                {
                    if let Ok(me_val) = resp.json::<Value>().await {
                        if let Some(prod) = me_val.get("product").and_then(|v| v.as_str()) {
                            is_premium = detect_spotify_product_is_premium(prod);
                        }
                    }
                }
            }
        }

        if !user_id.trim().is_empty() && (display_name.is_empty() || avatar_url.is_none()) {
            let encoded = url::form_urlencoded::byte_serialize(user_id.as_bytes()).collect::<String>();
            if let Ok(prof) = self
                .spclient_get(&format!("/user-profile-view/v3/profile/{encoded}"))
                .await
            {
                if display_name.is_empty() {
                    if let Some(n) = prof.get("name").and_then(|v| v.as_str()) {
                        if !n.trim().is_empty() {
                            display_name = n.to_string();
                        }
                    }
                }
                if avatar_url.is_none() {
                    if let Some(img) = prof.get("image_url").and_then(|v| v.as_str()) {
                        if !img.trim().is_empty() {
                            avatar_url = Some(img.to_string());
                        }
                    }
                }
            }
        }

        if display_name.is_empty() {
            display_name = if user_id.is_empty() {
                "Cuenta de Spotify".to_string()
            } else {
                user_id.clone()
            };
        }
        if user_id.is_empty() {
            user_id = "spotify_user".to_string();
        }

        let plan_label = if is_premium {
            "Premium".to_string()
        } else {
            "Gratis".to_string()
        };

        let acc = UserAccount {
            name: display_name.clone(),
            handle: Some(format!("Spotify • {plan_label}")),
            avatar_url: avatar_url.clone(),
            is_premium,
            plan_label: plan_label.clone(),
        };

        {
            let mut guard = self.session.write().await;
            guard.user_id = user_id.clone();
            guard.account = Some(acc);
            let _ = save_spotify_session(&guard);
        }

        Ok(AccountSession {
            provider: ProviderKind::Spotify,
            user_id,
            display_name,
            avatar_url,
            is_premium,
            plan_label,
        })
    }

    pub async fn get_library_data(&self) -> Result<LibraryData, String> {
        let session_snapshot = self.session.read().await.clone();
        let cur_uid = session_snapshot.user_id.trim().to_ascii_lowercase();
        let cur_name = session_snapshot
            .account
            .as_ref()
            .map(|a| a.name.trim().to_ascii_lowercase())
            .unwrap_or_default();

        let mut playlists = Vec::new();
        let mut editable_playlist_ids = Vec::new();
        let mut liked_albums = Vec::new();
        let mut artists = Vec::new();

        if let Ok(val) = self
            .pathfinder_query(
                "libraryV3",
                json!({
                    "filters": [],
                    "order": null,
                    "textFilter": "",
                    "features": ["LIKED_SONGS", "YOUR_EPISODES_V2", "PRERELEASES", "EVENTS"],
                    "limit": 50,
                    "offset": 0,
                    "flatten": false,
                    "expandedFolders": [],
                    "folderUri": null,
                    "includeFoldersWhenFlattening": true
                }),
            )
            .await
        {
            if let Some(items) = val
                .pointer("/data/me/libraryV3/items")
                .and_then(|v| v.as_array())
            {
                for entry in items {
                    let item = entry.get("item").unwrap_or(entry);
                    let data = item.get("data").unwrap_or(item);
                    let typename = data
                        .get("__typename")
                        .and_then(|t| t.as_str())
                        .unwrap_or("");
                    match typename {
                        "Playlist" => {
                            if let Some(m) = parse_pf_playlist_item(data) {
                                let owner_uri_id = data
                                    .pointer("/ownerV2/data/uri")
                                    .and_then(Value::as_str)
                                    .map(id_from_uri)
                                    .unwrap_or_default()
                                    .to_ascii_lowercase();
                                let owner_username = data
                                    .pointer("/ownerV2/data/username")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .to_ascii_lowercase();
                                let owner_name = data
                                    .pointer("/ownerV2/data/name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .to_ascii_lowercase();
                                let is_collab = data
                                    .pointer("/attributes/collaborative")
                                    .or_else(|| data.get("collaborative"))
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let owned = is_collab
                                    || (!cur_uid.is_empty()
                                        && (owner_uri_id == cur_uid || owner_username == cur_uid))
                                    || (!cur_name.is_empty() && owner_name == cur_name);
                                if owned {
                                    editable_playlist_ids.push(m.id.clone());
                                }
                                playlists.push(m);
                            }
                        }
                        "Album" => {
                            if let Some(m) = parse_pf_album_item(data) {
                                liked_albums.push(m);
                            }
                        }
                        "Artist" => {
                            if let Some(m) = parse_pf_artist_item(data) {
                                artists.push(m);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        let history = self
            .get_liked_tracks()
            .await
            .map(|t| t.into_iter().take(20).collect())
            .unwrap_or_default();

        Ok(LibraryData {
            playlists,
            liked_albums,
            artists,
            history,
            editable_playlist_ids,
        })
    }

    pub async fn get_playlist(&self, id: &str) -> Result<Playlist, String> {
        if id == "VLLM" || id == "spotify-liked" {
            let tracks = self.get_liked_tracks().await?;
            return Ok(Playlist {
                id: "VLLM".to_string(),
                title: "Canciones que te gustan".to_string(),
                author: Some("Spotify".to_string()),
                description: None,
                thumbnail_url: tracks
                    .first()
                    .map(|t| t.thumbnail_url.clone())
                    .unwrap_or_default(),
                track_count: Some(tracks.len()),
                duration_text: None,
                tracks,
                continuation: None,
            });
        }

        if id == "FEmusic_history" {
            let tracks = self.get_liked_tracks().await?;
            return Ok(Playlist {
                id: "FEmusic_history".to_string(),
                title: "Biblioteca reciente".to_string(),
                author: Some("Spotify".to_string()),
                description: None,
                thumbnail_url: tracks
                    .first()
                    .map(|t| t.thumbnail_url.clone())
                    .unwrap_or_default(),
                track_count: Some(tracks.len()),
                duration_text: None,
                tracks,
                continuation: None,
            });
        }

        let clean_id = id.strip_prefix("spotify:playlist:").unwrap_or(id);
        let uri = format!("spotify:playlist:{clean_id}");

        let val = self
            .pathfinder_query(
                "fetchPlaylist",
                build_fetch_playlist_variables(&uri, 0, 100),
            )
            .await?;

        let pl = val
            .pointer("/data/playlistV2")
            .ok_or_else(|| format!("Playlist {clean_id} no encontrada"))?;

        let title = pl
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Playlist")
            .to_string();
        let author = pl
            .pointer("/ownerV2/data/name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let description = pl
            .get("description")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let thumbnail_url = pick_pf_cover(pl.pointer("/images/items/0/sources"));

        let is_premium = self.is_premium_active().await;
        let tracks: Vec<Track> = pl
            .pointer("/content/items")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|entry| {
                        let tr_data = entry.pointer("/itemV2/data").unwrap_or(entry);
                        parse_pf_track(tr_data, is_premium)
                    })
                    .collect()
            })
            .unwrap_or_default();

        self.cache_tracks(&tracks).await;

        Ok(Playlist {
            id: clean_id.to_string(),
            title,
            author,
            description,
            thumbnail_url,
            track_count: Some(tracks.len()),
            duration_text: None,
            tracks,
            continuation: None,
        })
    }

    pub async fn get_album(&self, id: &str) -> Result<Album, String> {
        let clean_id = id.strip_prefix("spotify:album:").unwrap_or(id);
        let uri = format!("spotify:album:{clean_id}");
        let val = self
            .pathfinder_query(
                "getAlbum",
                json!({
                    "uri": uri,
                    "locale": "",
                    "offset": 0,
                    "limit": 100
                }),
            )
            .await?;

        let alb = val
            .pointer("/data/albumUnion")
            .ok_or_else(|| format!("Álbum {clean_id} no encontrado"))?;

        let title = alb
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Álbum")
            .to_string();
        let thumbnail_url = pick_pf_cover(alb.pointer("/coverArt/sources"));
        let artists = parse_pf_artists(alb.pointer("/artists/items"));
        let year = alb
            .pointer("/date/isoString")
            .and_then(|v| v.as_str())
            .and_then(|s| s.get(..4))
            .map(|s| s.to_string());

        let is_premium = self.is_premium_active().await;
        let album_ref = Some(AlbumRef {
            id: Some(clean_id.to_string()),
            name: title.clone(),
        });

        let tracks: Vec<Track> = alb
            .pointer("/tracksV2/items")
            .or_else(|| alb.pointer("/tracks/items"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|entry| {
                        let td = entry.get("track").unwrap_or(entry);
                        let mut tr = parse_pf_track(td, is_premium)?;
                        if tr.album.is_none() {
                            tr.album = album_ref.clone();
                        }
                        if tr.thumbnail_url.is_empty() {
                            tr.thumbnail_url = thumbnail_url.clone();
                        }
                        Some(tr)
                    })
                    .collect()
            })
            .unwrap_or_default();

        self.cache_tracks(&tracks).await;

        Ok(Album {
            id: clean_id.to_string(),
            title,
            artists,
            year,
            thumbnail_url,
            track_count: Some(tracks.len()),
            duration_text: None,
            description: None,
            audio_playlist_id: None,
            tracks,
        })
    }

    pub async fn get_artist(&self, id: &str) -> Result<ArtistProfile, String> {
        let clean_id = id.strip_prefix("spotify:artist:").unwrap_or(id);
        let uri = format!("spotify:artist:{clean_id}");
        let val = self
            .pathfinder_query(
                "queryArtistOverview",
                json!({
                    "uri": uri,
                    "locale": "",
                    "includePrerelease": false
                }),
            )
            .await?;

        let art = val
            .pointer("/data/artistUnion")
            .ok_or_else(|| format!("Artista {clean_id} no encontrado"))?;

        let name = art
            .pointer("/profile/name")
            .and_then(|v| v.as_str())
            .unwrap_or("Artista")
            .to_string();
        let thumbnail_url = pick_pf_cover(art.pointer("/visuals/avatarImage/sources"));
        let followers = art
            .pointer("/stats/monthlyListeners")
            .and_then(|v| v.as_u64())
            .map(|n| format!("{n} oyentes mensuales"));

        let is_premium = self.is_premium_active().await;
        let top_songs: Vec<Track> = art
            .pointer("/discography/topTracks/items")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| {
                        let td = e.get("track").unwrap_or(e);
                        parse_pf_track(td, is_premium)
                    })
                    .collect()
            })
            .unwrap_or_default();

        self.cache_tracks(&top_songs).await;

        let albums: Vec<MediaItem> = art
            .pointer("/discography/albums/items")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| {
                        let rel = e.pointer("/releases/items/0").unwrap_or(e);
                        parse_pf_album_item(rel)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let singles: Vec<MediaItem> = art
            .pointer("/discography/singles/items")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| {
                        let rel = e.pointer("/releases/items/0").unwrap_or(e);
                        parse_pf_album_item(rel)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let related_artists: Vec<MediaItem> = art
            .pointer("/relatedContent/relatedArtists/items")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(parse_pf_artist_item).collect())
            .unwrap_or_default();

        Ok(ArtistProfile {
            id: clean_id.to_string(),
            name,
            description: None,
            thumbnail_url,
            subscribers: followers,
            shuffle_playlist_id: None,
            radio_playlist_id: None,
            top_songs,
            songs_browse_id: None,
            albums,
            singles,
            related_artists,
        })
    }

    async fn cache_tracks(&self, tracks: &[Track]) {
        if tracks.is_empty() {
            return;
        }
        let mut guard = self.track_cache.write().await;
        if guard.len() > 2000 {
            guard.clear();
        }
        for t in tracks {
            if !t.id.is_empty() {
                guard.insert(t.id.clone(), t.clone());
            }
        }
    }

    async fn cache_media_tracks(&self, items: &[MediaItem]) {
        let mut tracks = Vec::new();
        for item in items {
            if item.item_type == "track" && !item.id.is_empty() {
                tracks.push(Track {
                    id: item.id.clone(),
                    title: item.title.clone(),
                    artists: item.artists.clone(),
                    album: item.album.clone(),
                    duration_seconds: item.duration_seconds,
                    duration_text: item.duration_text.clone(),
                    thumbnail_url: item.thumbnail_url.clone(),
                    like_status: None,
                    set_video_id: None,
                    playlist_id: None,
                    is_explicit: false,
                    provider: ProviderKind::Spotify,
                    provider_uri: format!("spotify:track:{}", item.id),
                    isrc: None,
                    quality_badge: None,
                });
            }
        }
        self.cache_tracks(&tracks).await;
    }

    async fn fetch_track_via_embed(&self, clean_id: &str) -> Result<Track, String> {
        let embed_url = format!("https://open.spotify.com/embed/track/{clean_id}");
        let html = self
            .http
            .get(&embed_url)
            .send()
            .await
            .map_err(|e| format!("Spotify embed request failed: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Spotify embed read failed: {e}"))?;

        let re = Regex::new(r#"(?s)<script id="__NEXT_DATA__" type="application/json">(.*?)</script>"#)
            .map_err(|e| e.to_string())?;
        let json_str = re
            .captures(&html)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| "Missing __NEXT_DATA__ in Spotify embed".to_string())?;

        let parsed: Value = serde_json::from_str(json_str)
            .map_err(|e| format!("Invalid Spotify embed JSON: {e}"))?;
        let entity = parsed
            .pointer("/props/pageProps/state/data/entity")
            .ok_or_else(|| "Missing entity in Spotify embed JSON".to_string())?;

        let title = entity
            .get("name")
            .or_else(|| entity.get("title"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "Missing title in Spotify embed entity".to_string())?
            .to_string();

        let artists: Vec<ArtistRef> = entity
            .get("artists")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| {
                        let name = a.get("name").and_then(|n| n.as_str())?.to_string();
                        let id = a.get("uri").and_then(|u| u.as_str()).map(id_from_uri);
                        Some(ArtistRef { id, name })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let duration_ms = entity.get("duration").and_then(|d| d.as_u64());
        let duration_seconds = duration_ms.map(|ms| ms / 1000);
        let duration_text = duration_ms.map(format_duration_ms);
        let thumbnail_url = pick_pf_cover(entity.pointer("/visualIdentity/image"));

        Ok(Track {
            id: clean_id.to_string(),
            title,
            artists,
            album: None,
            duration_seconds,
            duration_text,
            thumbnail_url,
            like_status: None,
            set_video_id: None,
            playlist_id: None,
            is_explicit: entity
                .get("isExplicit")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            provider: ProviderKind::Spotify,
            provider_uri: format!("spotify:track:{clean_id}"),
            isrc: None,
            quality_badge: Some("160k OPUS".to_string()),
        })
    }

    pub async fn get_track_info(&self, id: &str) -> Result<Track, String> {
        let clean_id = id.strip_prefix("spotify:track:").unwrap_or(id);

        if let Some(mut cached) = self.track_cache.read().await.get(clean_id).cloned() {
            if cached.isrc.is_none() {
                if let Some((isrc, album)) = self.try_fetch_isrc_and_album(clean_id).await {
                    cached.isrc = Some(isrc);
                    if cached.album.is_none() {
                        cached.album = album;
                    }
                    self.cache_tracks(std::slice::from_ref(&cached)).await;
                }
            }
            return Ok(cached);
        }

        let mut resolved_track: Option<Track> = None;

        if let Ok(tr) = self.fetch_track_via_embed(clean_id).await {
            resolved_track = Some(tr);
        } else if let Ok(val) = self
            .pathfinder_query(
                "getTrack",
                json!({ "uri": format!("spotify:track:{clean_id}") }),
            )
            .await
        {
            let td = val.pointer("/data/trackUnion").unwrap_or(&Value::Null);
            let is_premium = self.is_premium_active().await;
            resolved_track = parse_pf_track(td, is_premium);
        }

        if let Some(mut tr) = resolved_track {
            if tr.isrc.is_none() {
                if let Some((isrc, album)) = self.try_fetch_isrc_and_album(clean_id).await {
                    tr.isrc = Some(isrc);
                    if tr.album.is_none() {
                        tr.album = album;
                    }
                }
            }
            self.cache_tracks(std::slice::from_ref(&tr)).await;
            return Ok(tr);
        }

        Err(format!("No se encontró la pista {clean_id} en Spotify"))
    }

    async fn try_fetch_isrc_and_album(&self, clean_id: &str) -> Option<(String, Option<AlbumRef>)> {
        let (token, _, _) = self.ensure_valid_token().await.ok()?;
        let resp = self
            .http
            .get(format!("https://api.spotify.com/v1/tracks/{clean_id}"))
            .bearer_auth(&token)
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let val = resp.json::<Value>().await.ok()?;
        let isrc = val
            .pointer("/external_ids/isrc")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)?;
        let album = val.pointer("/album/name").and_then(Value::as_str).map(|name| AlbumRef {
            id: val.pointer("/album/id").and_then(Value::as_str).map(String::from),
            name: name.to_string(),
        });
        Some((isrc, album))
    }

    pub async fn is_premium_active(&self) -> bool {
        let cur = self.session.read().await;
        cur.is_authenticated() && cur.account.as_ref().is_some_and(|a| a.is_premium)
    }
}

impl MusicProvider for SpotifyProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Spotify
    }

    fn check_account(&self) -> BoxFuture<'_, Result<AccountSession, String>> {
        Box::pin(async move { self.fetch_account().await })
    }

    fn get_home(&self) -> BoxFuture<'_, Result<Vec<HomeSection>, String>> {
        Box::pin(async move {
            let mut sections = Vec::new();
            let mut last_err: Option<String> = None;

            match self
                .pathfinder_query(
                    "home",
                    json!({
                        "timeZone": "UTC",
                        "sp_t": "",
                        "facet": "",
                        "sectionItemsLimit": 10
                    }),
                )
                .await
            {
                Ok(val) => {
                    if let Some(sec_arr) = val
                        .pointer("/data/home/sectionContainer/sections/items")
                        .and_then(|v| v.as_array())
                    {
                        for (idx, sec) in sec_arr.iter().enumerate() {
                            let title = sec
                                .pointer("/data/title/transformedLabel")
                                .or_else(|| sec.pointer("/data/title/text"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("Recomendado en Spotify")
                                .to_string();

                            let items: Vec<MediaItem> = sec
                                .pointer("/sectionItems/items")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|entry| {
                                            let content = entry
                                                .pointer("/content/data")
                                                .unwrap_or(entry);
                                            parse_pf_media_item(content)
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();

                            if !items.is_empty() {
                                self.cache_media_tracks(&items).await;
                                sections.push(HomeSection {
                                    title,
                                    strapline: if idx == 0 {
                                        Some("Spotify".to_string())
                                    } else {
                                        None
                                    },
                                    items,
                                    is_quick_picks: idx == 0,
                                });
                            }
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }

            if sections.is_empty() {
                if let Ok(lib) = self.get_library_data().await {
                    if !lib.playlists.is_empty() {
                        sections.push(HomeSection {
                            title: "Tus playlists en Spotify".to_string(),
                            strapline: Some("Biblioteca".to_string()),
                            items: lib.playlists,
                            is_quick_picks: false,
                        });
                    }
                    if !lib.liked_albums.is_empty() {
                        sections.push(HomeSection {
                            title: "Álbumes guardados".to_string(),
                            strapline: None,
                            items: lib.liked_albums,
                            is_quick_picks: false,
                        });
                    }
                }
            }

            if sections.is_empty() {
                if let Some(err) = last_err {
                    return Err(err);
                }
            }

            Ok(sections)
        })
    }

    fn get_user_playlists(&self) -> BoxFuture<'_, Result<Vec<Playlist>, String>> {
        Box::pin(async move {
            let lib = self.get_library_data().await?;
            let mut out = Vec::new();
            for item in lib.playlists.into_iter().take(20) {
                if let Ok(pl) = self.get_playlist(&item.id).await {
                    out.push(pl);
                }
            }
            Ok(out)
        })
    }

    fn get_liked_tracks(&self) -> BoxFuture<'_, Result<Vec<Track>, String>> {
        Box::pin(async move {
            let val = self
                .pathfinder_query(
                    "fetchLibraryTracks",
                    json!({
                        "offset": 0,
                        "limit": 50
                    }),
                )
                .await?;

            let is_premium = self.is_premium_active().await;
            let tracks: Vec<Track> = val
                .pointer("/data/me/library/tracks/items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|entry| {
                            let tr_data = entry.pointer("/track/data").unwrap_or(entry);
                            let mut tr = parse_pf_track(tr_data, is_premium)?;
                            tr.like_status = Some("LIKE".to_string());
                            Some(tr)
                        })
                        .collect()
                })
                .unwrap_or_default();

            self.cache_tracks(&tracks).await;

            Ok(tracks)
        })
    }

    fn get_playlist_tracks(&self, id: &str) -> BoxFuture<'_, Result<Vec<Track>, String>> {
        let pid = id.to_string();
        Box::pin(async move {
            let pl = self.get_playlist(&pid).await?;
            Ok(pl.tracks)
        })
    }

    fn search(&self, query: &str) -> BoxFuture<'_, Result<SearchResults, String>> {
        let q = query.to_string();
        Box::pin(async move {
            let val = self
                .pathfinder_query(
                    "searchDesktop",
                    json!({
                        "searchTerm": q,
                        "offset": 0,
                        "limit": 15,
                        "numberOfTopResults": 5,
                        "includeAudiobooks": false,
                        "includeArtistHasConcertsField": false,
                        "includePreReleases": false,
                        "includeAlbumPreReleases": false,
                        "includeAuthors": false,
                        "includeEpisodeContentRatingsV2": false,
                        "includeLocalConcertsField": false
                    }),
                )
                .await?;

            let res = val.pointer("/data/searchV2").unwrap_or(&Value::Null);
            let is_premium = self.is_premium_active().await;

            let tracks: Vec<Track> = res
                .pointer("/tracksV2/items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let td = e.pointer("/item/data").or_else(|| e.get("data")).unwrap_or(e);
                            parse_pf_track(td, is_premium)
                        })
                        .collect()
                })
                .unwrap_or_default();

            self.cache_tracks(&tracks).await;

            let albums: Vec<MediaItem> = res
                .pointer("/albumsV2/items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let ad = e.pointer("/item/data").or_else(|| e.get("data")).unwrap_or(e);
                            parse_pf_album_item(ad)
                        })
                        .collect()
                })
                .unwrap_or_default();

            let artists: Vec<MediaItem> = res
                .pointer("/artists/items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let ad = e.pointer("/item/data").or_else(|| e.get("data")).unwrap_or(e);
                            parse_pf_artist_item(ad)
                        })
                        .collect()
                })
                .unwrap_or_default();

            let playlists: Vec<MediaItem> = res
                .pointer("/playlists/items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let pd = e.pointer("/item/data").or_else(|| e.get("data")).unwrap_or(e);
                            parse_pf_playlist_item(pd)
                        })
                        .collect()
                })
                .unwrap_or_default();

            let top_result = tracks
                .first()
                .map(|t| MediaItem {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    subtitle: t
                        .artists
                        .iter()
                        .map(|a| a.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    thumbnail_url: t.thumbnail_url.clone(),
                    item_type: "track".to_string(),
                    video_id: Some(t.id.clone()),
                    browse_id: None,
                    playlist_id: None,
                    artists: t.artists.clone(),
                    album: t.album.clone(),
                    duration_seconds: t.duration_seconds,
                    duration_text: t.duration_text.clone(),
                })
                .or_else(|| artists.first().cloned())
                .or_else(|| albums.first().cloned());

            Ok(SearchResults {
                top_result,
                tracks,
                albums,
                artists,
                playlists,
                continuation: None,
            })
        })
    }
}

pub async fn start_spotify_login(app: AppHandle, provider: SpotifyProvider) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(SPOTIFY_LOGIN_WINDOW) {
        let _ = existing.set_focus();
        return Ok(());
    }

    let data_dir = spotify_webview_dir()?;
    let login_url = Url::parse(SPOTIFY_LOGIN_URL)
        .map_err(|e| format!("Invalid Spotify login URL: {e}"))?;

    let needs_clear = {
        let mut guard = provider.session.write().await;
        let flag = guard.needs_cookie_clear;
        guard.needs_cookie_clear = false;
        flag
    };

    let completed = Arc::new(AtomicBool::new(false));
    let done_close = Arc::clone(&completed);
    let done_title = Arc::clone(&completed);

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<CapturedWebPayload>();

    let win = WebviewWindowBuilder::new(
        &app,
        SPOTIFY_LOGIN_WINDOW,
        WebviewUrl::External(login_url),
    )
    .title("Conectar Spotify — Sonora")
    .inner_size(520.0, 720.0)
    .center()
    .resizable(true)
    .data_directory(data_dir)
    .initialization_script(SPOTIFY_CAPTURE_INIT_SCRIPT)
    .on_document_title_changed(move |_w, title| {
        if let Some(json_str) = title.strip_prefix(TITLE_BRIDGE_PREFIX) {
            if let Ok(payload) = serde_json::from_str::<CapturedWebPayload>(json_str) {
                if payload.is_anonymous != Some(true)
                    && payload.access_token.is_some()
                    && payload.client_token.is_some()
                {
                    let _ = tx.send(payload);
                }
            }
        }
    })
    .build()
    .map_err(|e| format!("Failed opening Spotify login window: {e}"))?;

    if needs_clear {
        let _ = win.clear_all_browsing_data();
    }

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
        let first = tokio::time::timeout(Duration::from_secs(300), rx.recv()).await;
        let Ok(Some(mut latest)) = first else {
            if let Some(w) = app_task.get_webview_window(SPOTIFY_LOGIN_WINDOW) {
                let _ = w.destroy();
            }
            return;
        };

        // Brief settle window (up to 900ms) so open.spotify.com emits initial Pathfinder hashes
        let deadline = tokio::time::Instant::now() + Duration::from_millis(900);
        while let Ok(Some(more)) = tokio::time::timeout_at(deadline, rx.recv()).await {
            if more.access_token.is_some() {
                latest.access_token = more.access_token;
            }
            if more.client_token.is_some() {
                latest.client_token = more.client_token;
            }
            if more.expires_at_ms.is_some() {
                latest.expires_at_ms = more.expires_at_ms;
            }
            if more.app_version.is_some() {
                latest.app_version = more.app_version;
            }
            if more.username.is_some() {
                latest.username = more.username;
            }
            if more.display_name.is_some() {
                latest.display_name = more.display_name;
            }
            if more.avatar_url.is_some() {
                latest.avatar_url = more.avatar_url;
            }
            if more.product.is_some() {
                latest.product = more.product;
            }
            for (k, v) in more.operation_hashes {
                latest.operation_hashes.insert(k, v);
            }
            if latest.operation_hashes.contains_key("home") {
                break;
            }
        }

        let Some(access) = latest.access_token.filter(|s| !s.trim().is_empty()) else {
            if let Some(w) = app_task.get_webview_window(SPOTIFY_LOGIN_WINDOW) {
                let _ = w.destroy();
            }
            return;
        };
        let Some(client_tok) = latest.client_token.filter(|s| !s.trim().is_empty()) else {
            if let Some(w) = app_task.get_webview_window(SPOTIFY_LOGIN_WINDOW) {
                let _ = w.destroy();
            }
            return;
        };

        let is_prem = latest
            .product
            .as_deref()
            .is_some_and(detect_spotify_product_is_premium);
        let plan = if is_prem { "Premium" } else { "Gratis" }.to_string();
        let disp = latest
            .display_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| latest.username.clone())
            .unwrap_or_else(|| "Cuenta de Spotify".to_string());

        let fallback_acc = UserAccount {
            name: disp.clone(),
            handle: Some(format!("Spotify • {plan}")),
            avatar_url: latest.avatar_url.clone(),
            is_premium: is_prem,
            plan_label: plan.clone(),
        };

        let expires_at = latest
            .expires_at_ms
            .map(|ms| ms / 1000)
            .unwrap_or_else(|| now_secs() + 3300);

        let data = SpotifySessionData {
            access_token: access,
            client_token: client_tok,
            expires_at,
            app_version: latest
                .app_version
                .unwrap_or_else(|| DEFAULT_APP_VERSION.to_string()),
            operation_hashes: latest.operation_hashes,
            account: Some(fallback_acc.clone()),
            user_id: latest.username.unwrap_or_default(),
            needs_cookie_clear: false,
        };

        *provider_task.session.write().await = data.clone();
        let _ = save_spotify_session(&data);

        let acc_session = match provider_task.fetch_account().await {
            Ok(acc) => acc,
            Err(e) => {
                eprintln!("Spotify internal profile warning (continuing with web session): {e}");
                AccountSession {
                    provider: ProviderKind::Spotify,
                    user_id: if data.user_id.is_empty() {
                        "spotify_user".to_string()
                    } else {
                        data.user_id.clone()
                    },
                    display_name: fallback_acc.name.clone(),
                    avatar_url: fallback_acc.avatar_url.clone(),
                    is_premium: fallback_acc.is_premium,
                    plan_label: fallback_acc.plan_label.clone(),
                }
            }
        };

        if done_title
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let auth_acc = UserAccount {
                name: acc_session.display_name.clone(),
                handle: Some(format!("Spotify • {}", acc_session.plan_label)),
                avatar_url: acc_session.avatar_url.clone(),
                is_premium: acc_session.is_premium,
                plan_label: acc_session.plan_label.clone(),
            };
            let _ = app_task.emit("provider:auth_changed", acc_session);
            let _ = app_task.emit(
                "auth:changed",
                AuthStatus {
                    authenticated: true,
                    account: Some(auth_acc),
                },
            );

            if let Some(w) = app_task.get_webview_window(SPOTIFY_LOGIN_WINDOW) {
                let _ = w.destroy();
            }
        }
    });

    Ok(())
}

fn clean_spotify_id<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    let trimmed = raw.trim().strip_prefix(prefix).unwrap_or(raw.trim());
    if trimmed.is_empty()
        || trimmed.contains(':')
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(trimmed)
}

pub fn build_spotify_track_uris(track_ids: &[String]) -> Vec<String> {
    track_ids
        .iter()
        .filter_map(|id| clean_spotify_id(id, "spotify:track:"))
        .map(|clean| format!("spotify:track:{clean}"))
        .collect()
}

pub fn build_create_playlist_payload(
    name: &str,
    description: Option<&str>,
    is_public: bool,
) -> Value {
    json!({
        "name": name.trim(),
        "description": description.unwrap_or("").trim(),
        "public": is_public
    })
}

pub fn build_add_tracks_batches(track_ids: &[String]) -> Vec<Value> {
    let uris = build_spotify_track_uris(track_ids);
    uris.chunks(100)
        .map(|chunk| json!({ "uris": chunk }))
        .collect()
}

pub fn build_remove_tracks_batches(track_ids: &[String]) -> Vec<Value> {
    let uris = build_spotify_track_uris(track_ids);
    uris.chunks(100)
        .map(|chunk| {
            let tracks: Vec<Value> = chunk.iter().map(|u| json!({ "uri": u })).collect();
            json!({ "tracks": tracks })
        })
        .collect()
}

pub fn build_update_playlist_payload(
    name: &str,
    description: Option<&str>,
) -> Result<Value, String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("El nombre de la playlist no puede estar vacío".to_string());
    }
    Ok(json!({
        "name": clean,
        "description": description.unwrap_or("").trim()
    }))
}

fn id_from_uri(uri: &str) -> String {
    uri.rsplit(':').next().unwrap_or(uri).to_string()
}

fn pick_pf_cover(sources_val: Option<&Value>) -> String {
    let Some(arr) = sources_val.and_then(|v| v.as_array()) else {
        return String::new();
    };
    arr.iter()
        .max_by_key(|s| s.get("width").and_then(|w| w.as_u64()).unwrap_or(0))
        .and_then(|s| s.get("url"))
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .to_string()
}

fn parse_pf_artists(val: Option<&Value>) -> Vec<ArtistRef> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let name = a
                        .pointer("/profile/name")
                        .or_else(|| a.get("name"))
                        .and_then(|n| n.as_str())?
                        .to_string();
                    let id = a
                        .get("uri")
                        .and_then(|u| u.as_str())
                        .map(id_from_uri);
                    Some(ArtistRef { id, name })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn format_duration_ms(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn parse_pf_track(v: &Value, _is_premium: bool) -> Option<Track> {
    let uri = v.get("uri").and_then(|u| u.as_str())?;
    if !uri.contains(":track:") {
        return None;
    }
    let id = id_from_uri(uri);
    let title = v.get("name").and_then(|n| n.as_str())?.to_string();
    let artists = parse_pf_artists(v.pointer("/artists/items"));

    let album_obj = v.pointer("/albumOfTrack");
    let album = album_obj.and_then(|al| {
        let name = al.get("name").and_then(|n| n.as_str())?.to_string();
        let aid = al.get("uri").and_then(|u| u.as_str()).map(id_from_uri);
        Some(AlbumRef { id: aid, name })
    });

    let thumbnail_url = pick_pf_cover(
        album_obj
            .and_then(|al| al.pointer("/coverArt/sources"))
            .or_else(|| v.pointer("/coverArt/sources")),
    );

    let duration_ms = v
        .pointer("/duration/totalMilliseconds")
        .or_else(|| v.pointer("/trackDuration/totalMilliseconds"))
        .and_then(|d| d.as_u64());
    let duration_seconds = duration_ms.map(|ms| ms / 1000);
    let duration_text = duration_ms.map(format_duration_ms);
    let is_explicit = v
        .pointer("/contentRating/label")
        .and_then(|l| l.as_str())
        .is_some_and(|l| l.eq_ignore_ascii_case("EXPLICIT"));

    Some(Track {
        id,
        title,
        artists,
        album,
        duration_seconds,
        duration_text,
        thumbnail_url,
        like_status: None,
        set_video_id: None,
        playlist_id: None,
        is_explicit,
        provider: ProviderKind::Spotify,
        provider_uri: uri.to_string(),
        isrc: None,
        quality_badge: Some("160K OPUS".to_string()),
    })
}

fn parse_pf_media_item(v: &Value) -> Option<MediaItem> {
    let typename = v.get("__typename").and_then(|t| t.as_str()).unwrap_or("");
    match typename {
        "Playlist" => parse_pf_playlist_item(v),
        "Album" => parse_pf_album_item(v),
        "Artist" => parse_pf_artist_item(v),
        "Track" => {
            let tr = parse_pf_track(v, false)?;
            Some(MediaItem {
                id: tr.id.clone(),
                title: tr.title,
                subtitle: tr
                    .artists
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                thumbnail_url: tr.thumbnail_url,
                item_type: "track".to_string(),
                video_id: Some(tr.id),
                browse_id: None,
                playlist_id: None,
                artists: tr.artists,
                album: tr.album,
                duration_seconds: tr.duration_seconds,
                duration_text: tr.duration_text,
            })
        }
        _ => {
            if v.get("uri").and_then(|u| u.as_str()).is_some_and(|u| u.contains(":playlist:")) {
                parse_pf_playlist_item(v)
            } else if v.get("uri").and_then(|u| u.as_str()).is_some_and(|u| u.contains(":album:")) {
                parse_pf_album_item(v)
            } else if v.get("uri").and_then(|u| u.as_str()).is_some_and(|u| u.contains(":artist:")) {
                parse_pf_artist_item(v)
            } else {
                None
            }
        }
    }
}

fn parse_pf_playlist_item(v: &Value) -> Option<MediaItem> {
    let uri = v.get("uri").and_then(|u| u.as_str())?;
    let id = id_from_uri(uri);
    let title = v.get("name").and_then(|n| n.as_str())?.to_string();
    let owner = v
        .pointer("/ownerV2/data/name")
        .and_then(|n| n.as_str())
        .unwrap_or("Spotify")
        .to_string();
    let thumbnail_url = pick_pf_cover(v.pointer("/images/items/0/sources"));

    Some(MediaItem {
        id: id.clone(),
        title,
        subtitle: format!("Playlist • {owner}"),
        thumbnail_url,
        item_type: "playlist".to_string(),
        video_id: None,
        browse_id: Some(id.clone()),
        playlist_id: Some(id),
        artists: Vec::new(),
        album: None,
        duration_seconds: None,
        duration_text: None,
    })
}

fn parse_pf_album_item(v: &Value) -> Option<MediaItem> {
    let uri = v.get("uri").and_then(|u| u.as_str())?;
    let id = id_from_uri(uri);
    let title = v.get("name").and_then(|n| n.as_str())?.to_string();
    let artists = parse_pf_artists(v.pointer("/artists/items"));
    let artist_str = artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let thumbnail_url = pick_pf_cover(v.pointer("/coverArt/sources"));

    Some(MediaItem {
        id: id.clone(),
        title,
        subtitle: if artist_str.is_empty() {
            "Álbum".to_string()
        } else {
            artist_str
        },
        thumbnail_url,
        item_type: "album".to_string(),
        video_id: None,
        browse_id: Some(id),
        playlist_id: None,
        artists,
        album: None,
        duration_seconds: None,
        duration_text: None,
    })
}

fn parse_pf_artist_item(v: &Value) -> Option<MediaItem> {
    let uri = v.get("uri").and_then(|u| u.as_str())?;
    let id = id_from_uri(uri);
    let title = v
        .pointer("/profile/name")
        .or_else(|| v.get("name"))
        .and_then(|n| n.as_str())?
        .to_string();
    let thumbnail_url = pick_pf_cover(v.pointer("/visuals/avatarImage/sources"));

    Some(MediaItem {
        id: id.clone(),
        title,
        subtitle: "Artista".to_string(),
        thumbnail_url,
        item_type: "artist".to_string(),
        video_id: None,
        browse_id: Some(id),
        playlist_id: None,
        artists: Vec::new(),
        album: None,
        duration_seconds: None,
        duration_text: None,
    })
}

fn build_fetch_playlist_variables(uri: &str, offset: usize, limit: usize) -> Value {
    json!({
        "uri": uri,
        "offset": offset,
        "limit": limit,
        "enableWatchFeedEntrypoint": false,
        "includeEpisodeContentRatingsV2": false
    })
}

fn extract_pathfinder_hashes(js: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(re) = Regex::new(r#""([a-zA-Z0-9_-]+)"\s*,\s*"(?:query|mutation)"\s*,\s*"([a-f0-9]{64})""#) else {
        return map;
    };
    for cap in re.captures_iter(js) {
        if let (Some(op), Some(hash)) = (cap.get(1), cap.get(2)) {
            map.insert(op.as_str().to_string(), hash.as_str().to_string());
        }
    }
    map
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_spotify_session_requires_access_and_client_tokens() {
        let empty = SpotifySessionData::default();
        assert!(!empty.is_authenticated());

        let partial = SpotifySessionData {
            access_token: "abc".to_string(),
            ..Default::default()
        };
        assert!(!partial.is_authenticated());

        let valid = SpotifySessionData {
            access_token: "abc".to_string(),
            client_token: "def".to_string(),
            ..Default::default()
        };
        assert!(valid.is_authenticated());
    }

    #[test]
    fn parses_pathfinder_track_with_honest_quality_badge() {
        let sample = json!({
            "uri": "spotify:track:4cOdK2wGLETKBW3PvgPWqT",
            "name": "Never Gonna Give You Up",
            "artists": { "items": [{ "uri": "spotify:artist:0gxyHStUsqpMadRV0Di1Qt", "profile": { "name": "Rick Astley" } }] },
            "albumOfTrack": {
                "uri": "spotify:album:6N9PS4QXF1D0OWPk0Sxtb4",
                "name": "Whenever You Need Somebody",
                "coverArt": { "sources": [{ "url": "https://i.scdn.co/image/test", "width": 640 }] }
            },
            "duration": { "totalMilliseconds": 213000 }
        });

        let tr_prem = parse_pf_track(&sample, true).expect("track should parse");
        assert_eq!(tr_prem.id, "4cOdK2wGLETKBW3PvgPWqT");
        assert_eq!(tr_prem.quality_badge.as_deref(), Some("160K OPUS"));
        assert_eq!(tr_prem.duration_seconds, Some(213));

        let tr_free = parse_pf_track(&sample, false).expect("track should parse");
        assert_eq!(tr_free.quality_badge.as_deref(), Some("160K OPUS"));
    }

    #[test]
    fn extracts_pathfinder_operation_hashes_from_bundle_js() {
        let js = r#"
            a=new P.l("searchDesktop","query","dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc",null);
            b=new P.l("addToLibrary","mutation","896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148",null);
        "#;
        let hashes = extract_pathfinder_hashes(js);
        assert_eq!(
            hashes.get("searchDesktop").map(String::as_str),
            Some("dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc")
        );
        assert_eq!(
            hashes.get("addToLibrary").map(String::as_str),
            Some("896ebcb47815681340860d121cb5d494e157e2a78d3950385cd54e0393c67148")
        );
    }

    #[test]
    fn fetch_playlist_variables_include_watch_feed_flag() {
        let vars = build_fetch_playlist_variables("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M", 0, 100);
        assert_eq!(vars.get("uri").and_then(|v| v.as_str()), Some("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"));
        assert_eq!(vars.get("enableWatchFeedEntrypoint").and_then(|v| v.as_bool()), Some(false));
        assert_eq!(vars.get("includeEpisodeContentRatingsV2").and_then(|v| v.as_bool()), Some(false));
    }

    #[test]
    fn detects_spotify_free_vs_premium_products() {
        assert!(detect_spotify_product_is_premium("premium"));
        assert!(detect_spotify_product_is_premium("Premium Duo"));
        assert!(!detect_spotify_product_is_premium("free"));
        assert!(!detect_spotify_product_is_premium("open"));
        assert!(!detect_spotify_product_is_premium("ad-supported"));
        assert!(!detect_spotify_product_is_premium(""));
    }

    #[test]
    fn builds_create_update_and_batched_100_track_playlist_payloads() {
        let create_payload = build_create_playlist_payload("  Entrenar  ", Some("  Gym  "), false);
        assert_eq!(create_payload["name"], "Entrenar");
        assert_eq!(create_payload["description"], "Gym");
        assert_eq!(create_payload["public"], false);

        // 205 tracks -> 3 batches of 100, 100, 5 with strict spotify:track:{id} URIs, skipping invalid IDs
        let mut ids: Vec<String> = (0..205).map(|i| format!("trackId{i:04}")).collect();
        ids.push("bad:colon:id".to_string());
        ids.push("   ".to_string());
        let add_batches = build_add_tracks_batches(&ids);
        assert_eq!(add_batches.len(), 3);
        assert_eq!(add_batches[0]["uris"].as_array().unwrap().len(), 100);
        assert_eq!(add_batches[0]["uris"][0], "spotify:track:trackId0000");
        assert_eq!(add_batches[1]["uris"].as_array().unwrap().len(), 100);
        assert_eq!(add_batches[2]["uris"].as_array().unwrap().len(), 5);

        let rm_batches = build_remove_tracks_batches(&[
            "spotify:track:4cOdK2wGLETKBW3PvgPWqT".to_string(),
            "7ouMYWpwJ422jRcDASZB7P".to_string(),
        ]);
        assert_eq!(rm_batches.len(), 1);
        assert_eq!(rm_batches[0]["tracks"][0]["uri"], "spotify:track:4cOdK2wGLETKBW3PvgPWqT");
        assert_eq!(rm_batches[0]["tracks"][1]["uri"], "spotify:track:7ouMYWpwJ422jRcDASZB7P");

        let upd = build_update_playlist_payload("Nuevo Título", Some("Nueva desc")).expect("valid");
        assert_eq!(upd["name"], "Nuevo Título");
        assert!(build_update_playlist_payload("   ", None).is_err());
    }
}
