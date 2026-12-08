use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::{oneshot, Mutex, Notify, RwLock};
use url::Url;

use crate::auth::sapisid::WEB_REMIX_USER_AGENT;
use crate::config::anon_potoken_webview_dir;
use crate::logger::log_internal;

pub const POTOKEN_WINDOW_LABEL: &str = "potoken-worker";
const POTOKEN_ORIGIN_URL: &str = "https://www.youtube.com/robots.txt";
const TITLE_PREFIX: &str = "__SONORA_POT__:";

const VISITOR_DATA_TTL_SECS: u64 = 4 * 60 * 60;
const SESSION_POT_TTL_SECS: u64 = 3 * 60 * 60;
const CONTENT_POT_TTL_SECS: u64 = 45 * 60;
const IDLE_SHUTDOWN_SECS: u64 = 180;
const CACHE_CAPACITY: usize = 256;

const POTOKEN_BRIDGE_INIT_SCRIPT: &str = r#"
(function () {
  if (window.__SONORA_POT_READY__) return;
  window.__SONORA_POT_READY__ = true;

  var loadedScripts = {};
  function emitResult(payload) {
    try {
      document.title = "__SONORA_POT__:" + JSON.stringify(payload);
    } catch (_e) {}
  }

  function loadBgScript(url) {
    if (loadedScripts[url]) return loadedScripts[url];
    loadedScripts[url] = new Promise(function (resolve, reject) {
      var s = document.createElement("script");
      s.src = url;
      s.async = true;
      s.onload = function () { resolve(true); };
      s.onerror = function () {
        delete loadedScripts[url];
        reject(new Error("BotGuard script load error"));
      };
      (document.head || document.documentElement).appendChild(s);
    });
    return loadedScripts[url];
  }

  async function mintWithBotGuard(reqId, interpreterUrl, program, globalName, identifier) {
    try {
      await loadBgScript(interpreterUrl);
      var bgRoot = window[globalName];
      if (!bgRoot) {
        throw new Error("BotGuard global object missing");
      }

      var snapshot = await new Promise(function (resolve, reject) {
        try {
          var asyncCb = function (resp) { resolve(resp); };
          if (typeof bgRoot.a === "function") {
            bgRoot.a(program, asyncCb, true, undefined, function () {});
          } else if (typeof bgRoot === "function") {
            bgRoot(program, asyncCb);
          } else {
            reject(new Error("BotGuard interpreter entry missing"));
          }
        } catch (err) {
          reject(err);
        }
      });

      var integrityResp = await fetch("https://www.youtube.com/youtubei/v1/att/get", {
        method: "POST",
        credentials: "omit",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          context: {
            client: {
              clientName: "WEB",
              clientVersion: "2.20241126.01.00"
            }
          },
          botguardResponse: typeof snapshot === "string" ? snapshot : undefined,
          identifier: identifier
        })
      });

      if (!integrityResp.ok) {
        throw new Error("att/get HTTP " + integrityResp.status);
      }
      var intJson = await integrityResp.json();
      var integrityToken = intJson && intJson.integrityToken;
      if (!integrityToken) {
        throw new Error("No integrityToken in att/get");
      }

      // If WebPo Minter is exposed by loaded BotGuard runtime, invoke it; otherwise return integrity token binding
      var tokenOut = null;
      if (typeof bgRoot.m === "function") {
        tokenOut = await bgRoot.m(integrityToken, identifier);
      } else if (window.bgutils && window.bgutils.mint) {
        tokenOut = await window.bgutils.mint(integrityToken, identifier);
      } else {
        tokenOut = integrityToken;
      }

      emitResult({
        reqId: reqId,
        ok: true,
        poToken: String(tokenOut || ""),
        err: null
      });
    } catch (e) {
      emitResult({
        reqId: reqId,
        ok: false,
        poToken: null,
        err: String(e)
      });
    }
  }

  window.__SONORA_MINT_POTOKEN__ = function (reqId, interpreterUrl, program, globalName, identifier) {
    mintWithBotGuard(reqId, interpreterUrl, program, globalName, identifier);
  };

  window.__SONORA_EVAL_N__ = function (reqId, fnSnippet, nInput) {
    try {
      var fn = (new Function("return (" + fnSnippet + ")"))();
      var out = fn(nInput);
      emitResult({
        reqId: reqId,
        ok: typeof out === "string" && out.length > 0,
        value: typeof out === "string" ? out : null,
        err: null
      });
    } catch (e) {
      emitResult({
        reqId: reqId,
        ok: false,
        value: null,
        err: String(e)
      });
    }
  };
})();
"#;

#[derive(Debug, Clone)]
pub struct PoTokenPair {
    pub visitor_data: String,
    pub session_po_token: String,
    pub content_po_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CachedPoEntry {
    pub token: String,
    pub expires_at: u64,
}

#[derive(Debug)]
pub struct BoundedPoTokenLru {
    map: HashMap<String, CachedPoEntry>,
    order: VecDeque<String>,
    capacity: usize,
}

impl BoundedPoTokenLru {
    pub fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn get_valid(&mut self, key: &str, now: u64) -> Option<String> {
        let entry = self.map.get(key)?.clone();
        if entry.expires_at <= now {
            self.map.remove(key);
            self.order.retain(|k| k != key);
            return None;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.to_string());
        Some(entry.token)
    }

    pub fn put(&mut self, key: String, token: String, expires_at: u64) {
        if self.map.contains_key(&key) {
            self.order.retain(|k| k != &key);
        } else {
            while self.order.len() >= self.capacity {
                if let Some(evicted) = self.order.pop_front() {
                    self.map.remove(&evicted);
                }
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, CachedPoEntry { token, expires_at });
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerBridgePayload {
    req_id: String,
    ok: bool,
    po_token: Option<String>,
    value: Option<String>,
    err: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AttChallenge {
    interpreter_url: String,
    program: String,
    global_name: String,
}

#[derive(Clone)]
pub struct PoTokenService {
    http: Client,
    app_handle: Arc<OnceLock<AppHandle>>,
    visitor_data: Arc<RwLock<Option<(String, u64)>>>,
    token_cache: Arc<Mutex<BoundedPoTokenLru>>,
    in_flight: Arc<Mutex<HashMap<String, Arc<Notify>>>>,
    pending_jobs: Arc<std::sync::Mutex<HashMap<String, oneshot::Sender<WorkerBridgePayload>>>>,
    worker_lock: Arc<Mutex<()>>,
    last_activity_secs: Arc<AtomicU64>,
    idle_watcher_started: Arc<AtomicBool>,
    req_seq: Arc<AtomicU64>,
}

impl Default for PoTokenService {
    fn default() -> Self {
        Self::new()
    }
}

impl PoTokenService {
    pub fn new() -> Self {
        let http = Client::builder()
            .cookie_store(false)
            .user_agent(WEB_REMIX_USER_AGENT)
            .timeout(Duration::from_secs(10))
            .build()
            .expect("Failed building isolated PoTokenService HTTP client");

        Self {
            http,
            app_handle: Arc::new(OnceLock::new()),
            visitor_data: Arc::new(RwLock::new(None)),
            token_cache: Arc::new(Mutex::new(BoundedPoTokenLru::new(CACHE_CAPACITY))),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            pending_jobs: Arc::new(std::sync::Mutex::new(HashMap::new())),
            worker_lock: Arc::new(Mutex::new(())),
            last_activity_secs: Arc::new(AtomicU64::new(0)),
            idle_watcher_started: Arc::new(AtomicBool::new(false)),
            req_seq: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        let _ = self.app_handle.set(app);
    }

    pub fn shutdown(&self, app: &AppHandle) {
        if let Some(w) = app.get_webview_window(POTOKEN_WINDOW_LABEL) {
            let _ = w.hide();
            let _ = w.destroy();
        }
        if let Ok(mut pending) = self.pending_jobs.lock() {
            pending.clear();
        }
    }

    pub async fn get_public_visitor_data(&self) -> Option<String> {
        let now = now_secs();
        if let Some((ref vd, ts)) = *self.visitor_data.read().await {
            if now.saturating_sub(ts) < VISITOR_DATA_TTL_SECS {
                return Some(vd.clone());
            }
        }

        for endpoint in [
            "https://music.youtube.com/sw.js_data",
            "https://www.youtube.com/sw.js_data",
        ] {
            if let Ok(resp) = self
                .http
                .get(endpoint)
                .header(reqwest::header::USER_AGENT, WEB_REMIX_USER_AGENT)
                .timeout(Duration::from_secs(5))
                .send()
                .await
            {
                if let Ok(txt) = resp.text().await {
                    if let Some(vd) = extract_visitor_data(&txt) {
                        *self.visitor_data.write().await = Some((vd.clone(), now));
                        return Some(vd);
                    }
                }
            }
        }
        None
    }

    /// Resolves session and optional content PoToken bound to fresh public `visitorData`.
    /// Uses LRU cache + `Notify` coalescing so concurrent track resolutions never spawn duplicate BotGuard runs.
    pub async fn get_tokens_for_video(&self, video_id: Option<&str>) -> Option<PoTokenPair> {
        let visitor_data = self.get_public_visitor_data().await?;
        let session_key = format!("session:{visitor_data}");
        let session_po = self
            .resolve_or_coalesce(&session_key, SESSION_POT_TTL_SECS, || {
                let svc = self.clone();
                let vd = visitor_data.clone();
                async move { svc.mint_token_via_worker(&vd).await }
            })
            .await?;

        let content_po = if let Some(vid) = video_id.filter(|v| !v.trim().is_empty()) {
            let ckey = format!("content:{vid}");
            self.resolve_or_coalesce(&ckey, CONTENT_POT_TTL_SECS, || {
                let svc = self.clone();
                let v = vid.to_string();
                async move { svc.mint_token_via_worker(&v).await }
            })
            .await
        } else {
            None
        };

        Some(PoTokenPair {
            visitor_data,
            session_po_token: session_po,
            content_po_token: content_po,
        })
    }

    pub async fn resolve_or_coalesce<F, Fut>(
        &self,
        cache_key: &str,
        ttl_secs: u64,
        mint_fn: F,
    ) -> Option<String>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<String, String>>,
    {
        let now = now_secs();
        if let Some(hit) = self.token_cache.lock().await.get_valid(cache_key, now) {
            return Some(hit);
        }

        enum Role {
            Leader(Arc<Notify>),
            Follower(Arc<Notify>),
        }

        let role = {
            let mut map = self.in_flight.lock().await;
            if let Some(existing) = map.get(cache_key) {
                Role::Follower(Arc::clone(existing))
            } else {
                let n = Arc::new(Notify::new());
                map.insert(cache_key.to_string(), Arc::clone(&n));
                Role::Leader(n)
            }
        };

        match role {
            Role::Follower(notify) => {
                let _ = tokio::time::timeout(Duration::from_secs(12), notify.notified()).await;
                self.token_cache
                    .lock()
                    .await
                    .get_valid(cache_key, now_secs())
            }
            Role::Leader(notify) => {
                // Double check cache after acquiring leadership
                if let Some(hit) = self.token_cache.lock().await.get_valid(cache_key, now_secs()) {
                    self.in_flight.lock().await.remove(cache_key);
                    notify.notify_waiters();
                    return Some(hit);
                }

                let res = mint_fn().await;
                let out = match res {
                    Ok(tok) if !tok.trim().is_empty() => {
                        self.token_cache.lock().await.put(
                            cache_key.to_string(),
                            tok.clone(),
                            now_secs().saturating_add(ttl_secs),
                        );
                        Some(tok)
                    }
                    Ok(_) => None,
                    Err(e) => {
                        log_internal("potoken", &format!("Mint failed for {cache_key}: {e}"));
                        None
                    }
                };

                self.in_flight.lock().await.remove(cache_key);
                notify.notify_waiters();
                out
            }
        }
    }

    async fn fetch_botguard_challenge(&self) -> Result<AttChallenge, String> {
        let resp = self
            .http
            .post("https://www.youtube.com/youtubei/v1/att/get")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&json!({
                "context": {
                    "client": {
                        "clientName": "WEB",
                        "clientVersion": "2.20241126.01.00",
                        "hl": "en",
                        "gl": "US"
                    }
                },
                "engagementType": "ENGAGEMENT_TYPE_UNBOUND"
            }))
            .timeout(Duration::from_secs(6))
            .send()
            .await
            .map_err(|e| format!("att/get request error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("att/get HTTP {}", resp.status()));
        }

        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("att/get JSON parse error: {e}"))?;
        let bg = val
            .get("bgChallenge")
            .ok_or_else(|| "Missing bgChallenge in att/get".to_string())?;

        let interpreter_url = bg
            .pointer("/interpreterUrl/privateDoNotAccessOrElseTrustedResourceUrlWrappedValue")
            .or_else(|| bg.get("interpreterUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing BotGuard interpreterUrl".to_string())?
            .to_string();

        let program = bg
            .get("program")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing BotGuard program".to_string())?
            .to_string();

        let global_name = bg
            .get("globalName")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing BotGuard globalName".to_string())?
            .to_string();

        Ok(AttChallenge {
            interpreter_url,
            program,
            global_name,
        })
    }

    async fn ensure_worker_window(&self) -> Result<tauri::WebviewWindow, String> {
        let app = self
            .app_handle
            .get()
            .cloned()
            .ok_or_else(|| "PoTokenService missing AppHandle".to_string())?;

        self.last_activity_secs.store(now_secs(), Ordering::Relaxed);
        self.start_idle_watcher(&app);

        if let Some(existing) = app.get_webview_window(POTOKEN_WINDOW_LABEL) {
            return Ok(existing);
        }

        let data_dir = anon_potoken_webview_dir()?;
        let url = Url::parse(POTOKEN_ORIGIN_URL).map_err(|e| e.to_string())?;
        let pending_ref = Arc::clone(&self.pending_jobs);

        let win = WebviewWindowBuilder::new(&app, POTOKEN_WINDOW_LABEL, WebviewUrl::External(url))
            .title("Sonora PoToken Worker")
            .inner_size(1.0, 1.0)
            .position(-32000.0, -32000.0)
            .visible(false)
            .skip_taskbar(true)
            .focused(false)
            .resizable(false)
            .data_directory(data_dir)
            .initialization_script(POTOKEN_BRIDGE_INIT_SCRIPT)
            .on_document_title_changed(move |_w, title| {
                if let Some(raw_json) = title.strip_prefix(TITLE_PREFIX) {
                    if let Ok(payload) = serde_json::from_str::<WorkerBridgePayload>(raw_json) {
                        if let Ok(mut map) = pending_ref.lock() {
                            if let Some(tx) = map.remove(&payload.req_id) {
                                let _ = tx.send(payload);
                            }
                        }
                    }
                }
            })
            .build()
            .map_err(|e| format!("Failed creating potoken-worker WebView2: {e}"))?;

        // Give robots.txt + initialization_script a brief settle window to attach helpers
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            let req_id = format!("ping_{}", self.req_seq.fetch_add(1, Ordering::Relaxed));
            let _ = &req_id;
            if win.url().is_ok_and(|u| u.as_str().contains("youtube.com")) {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;

        log_internal("potoken", "Lazy-spawned isolated potoken-worker WebView2");
        Ok(win)
    }

    fn start_idle_watcher(&self, app: &AppHandle) {
        if self
            .idle_watcher_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let app_clone = app.clone();
        let last_act = Arc::clone(&self.last_activity_secs);
        let started = Arc::clone(&self.idle_watcher_started);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if app_clone.get_webview_window(POTOKEN_WINDOW_LABEL).is_none() {
                    started.store(false, Ordering::SeqCst);
                    return;
                }
                let last = last_act.load(Ordering::Relaxed);
                if last > 0 && now_secs().saturating_sub(last) >= IDLE_SHUTDOWN_SECS {
                    if let Some(w) = app_clone.get_webview_window(POTOKEN_WINDOW_LABEL) {
                        let _ = w.hide();
                        let _ = w.destroy();
                        log_internal(
                            "potoken",
                            "Destroyed idle potoken-worker WebView2 after 180s inactivity",
                        );
                    }
                    started.store(false, Ordering::SeqCst);
                    return;
                }
            }
        });
    }

    async fn mint_token_via_worker(&self, identifier: &str) -> Result<String, String> {
        let challenge = self.fetch_botguard_challenge().await?;
        let _guard = self.worker_lock.lock().await;
        let win = self.ensure_worker_window().await?;
        self.last_activity_secs.store(now_secs(), Ordering::Relaxed);

        let req_id = format!("mint_{}", self.req_seq.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending_jobs.lock() {
            pending.insert(req_id.clone(), tx);
        }

        let call = format!(
            "window.__SONORA_MINT_POTOKEN__ && window.__SONORA_MINT_POTOKEN__({},{},{},{},{});",
            serde_json::to_string(&req_id).unwrap_or_default(),
            serde_json::to_string(&challenge.interpreter_url).unwrap_or_default(),
            serde_json::to_string(&challenge.program).unwrap_or_default(),
            serde_json::to_string(&challenge.global_name).unwrap_or_default(),
            serde_json::to_string(identifier).unwrap_or_default(),
        );

        if let Err(e) = win.eval(&call) {
            if let Ok(mut pending) = self.pending_jobs.lock() {
                pending.remove(&req_id);
            }
            return Err(format!("Failed evaluating potoken mint script: {e}"));
        }

        let res = match tokio::time::timeout(Duration::from_secs(8), rx).await {
            Ok(Ok(p)) => p,
            Ok(Err(_)) => return Err("potoken-worker channel closed".to_string()),
            Err(_) => {
                if let Ok(mut pending) = self.pending_jobs.lock() {
                    pending.remove(&req_id);
                }
                return Err("potoken-worker timed out".to_string());
            }
        };

        self.last_activity_secs.store(now_secs(), Ordering::Relaxed);
        if res.ok {
            res.po_token
                .filter(|t| !t.trim().is_empty())
                .ok_or_else(|| "potoken-worker returned empty poToken".to_string())
        } else {
            Err(res.err.unwrap_or_else(|| "Unknown potoken error".to_string()))
        }
    }

    /// Fallback Chromium JS evaluator for `n`-parameter transform when QuickJS fails on new `base.js` shapes.
    pub async fn eval_n_in_worker(&self, fn_snippet: &str, n_input: &str) -> Result<String, String> {
        let _guard = self.worker_lock.lock().await;
        let win = self.ensure_worker_window().await?;
        self.last_activity_secs.store(now_secs(), Ordering::Relaxed);

        let req_id = format!("nsolve_{}", self.req_seq.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending_jobs.lock() {
            pending.insert(req_id.clone(), tx);
        }

        let call = format!(
            "window.__SONORA_EVAL_N__ && window.__SONORA_EVAL_N__({},{},{});",
            serde_json::to_string(&req_id).unwrap_or_default(),
            serde_json::to_string(fn_snippet).unwrap_or_default(),
            serde_json::to_string(n_input).unwrap_or_default(),
        );

        if let Err(e) = win.eval(&call) {
            if let Ok(mut pending) = self.pending_jobs.lock() {
                pending.remove(&req_id);
            }
            return Err(format!("Failed evaluating n-solver in worker: {e}"));
        }

        let res = tokio::time::timeout(Duration::from_secs(4), rx)
            .await
            .map_err(|_| {
                if let Ok(mut pending) = self.pending_jobs.lock() {
                    pending.remove(&req_id);
                }
                "potoken-worker n-solver timed out".to_string()
            })?
            .map_err(|_| "potoken-worker n-solver channel closed".to_string())?;

        if res.ok {
            res.value
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "Empty n-solver output".to_string())
        } else {
            Err(res.err.unwrap_or_else(|| "n-solver JS error".to_string()))
        }
    }
}

pub fn extract_visitor_data(text: &str) -> Option<String> {
    if let Ok(re) = Regex::new(r#""VISITOR_DATA"\s*:\s*"([^"]+)""#) {
        if let Some(m) = re.captures(text).and_then(|c| c.get(1)) {
            return Some(m.as_str().to_string());
        }
    }
    let re_sw = Regex::new(r#"(Cgt[a-zA-Z0-9_\-%=]{16,})"#).ok()?;
    re_sw
        .captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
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
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn bounded_lru_evicts_oldest_and_respects_ttl() {
        let mut lru = BoundedPoTokenLru::new(2);
        lru.put("k1".into(), "tok1".into(), 1000);
        lru.put("k2".into(), "tok2".into(), 1000);
        assert_eq!(lru.len(), 2);

        // Touch k1 so k2 becomes least-recently used
        assert_eq!(lru.get_valid("k1", 500).as_deref(), Some("tok1"));

        // Inserting k3 should evict k2 while retaining k1
        lru.put("k3".into(), "tok3".into(), 600);
        assert_eq!(lru.get_valid("k1", 550).as_deref(), Some("tok1"));
        assert_eq!(lru.get_valid("k2", 550), None);
        assert_eq!(lru.get_valid("k3", 550).as_deref(), Some("tok3"));

        // Expired token returns None and cleans entry
        assert_eq!(lru.get_valid("k3", 600), None);
        assert_eq!(lru.get_valid("k3", 700), None);
    }

    #[tokio::test]
    async fn concurrent_potoken_requests_coalesce_single_mint() {
        let svc = PoTokenService::new();
        let mint_calls = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::new();
        for _ in 0..5 {
            let s = svc.clone();
            let counter = Arc::clone(&mint_calls);
            handles.push(tokio::spawn(async move {
                s.resolve_or_coalesce("session:vis_test", 10800, || async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    Ok("po_minted_once".to_string())
                })
                .await
            }));
        }

        for h in handles {
            let tok = h.await.expect("join");
            assert_eq!(tok.as_deref(), Some("po_minted_once"));
        }

        assert_eq!(mint_calls.load(Ordering::SeqCst), 1);
    }
}
