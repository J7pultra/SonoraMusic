use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use reqwest::Client;
use rquickjs::{Context, Runtime};
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot, RwLock};
use url::Url;

use crate::audio::potoken::PoTokenService;
use crate::auth::sapisid::WEB_REMIX_USER_AGENT;

const N_CACHE_CAPACITY: usize = 1024;

const BROWSER_SHIM_JS: &str = r#"
var window = globalThis;
var self = globalThis;
if (!globalThis.location) {
  globalThis.location = {
    href: "https://music.youtube.com/",
    hostname: "music.youtube.com",
    host: "music.youtube.com",
    origin: "https://music.youtube.com",
    protocol: "https:",
    pathname: "/",
    search: "",
    hash: ""
  };
}
if (!globalThis.navigator) {
  globalThis.navigator = {
    userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    language: "es-ES",
    languages: ["es-ES", "es", "en"],
    platform: "Win32"
  };
}
if (!globalThis.document) {
  globalThis.document = {
    createElement: function() { return { style: {}, setAttribute: function(){}, appendChild: function(){} }; },
    createTextNode: function() { return {}; },
    getElementById: function() { return null; },
    getElementsByTagName: function() { return []; },
    querySelector: function() { return null; },
    querySelectorAll: function() { return []; },
    addEventListener: function() {},
    removeEventListener: function() {},
    documentElement: { style: {} },
    head: { appendChild: function(){} },
    body: { appendChild: function(){} },
    location: globalThis.location,
    cookie: ""
  };
}
if (!globalThis.performance) {
  globalThis.performance = {
    now: function() { return Date.now(); },
    timing: { navigationStart: Date.now() },
    getEntriesByType: function() { return []; }
  };
}
if (!globalThis.setTimeout) {
  globalThis.setTimeout = function() { return 1; };
  globalThis.clearTimeout = function() {};
  globalThis.setInterval = function() { return 1; };
  globalThis.clearInterval = function() {};
}
if (!globalThis.XMLHttpRequest) {
  globalThis.XMLHttpRequest = function() {};
}
if (!globalThis.matchMedia) {
  globalThis.matchMedia = function() { return { matches: false, addListener: function(){}, removeListener: function(){} }; };
}
if (!globalThis.requestAnimationFrame) {
  globalThis.requestAnimationFrame = function() { return 1; };
  globalThis.cancelAnimationFrame = function() {};
}
"#;

#[derive(Debug, Deserialize)]
struct DecipherJsOutput {
    sig: Option<String>,
    n: Option<String>,
    err: Option<String>,
}

enum CipherWorkerMsg {
    Load {
        script: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Decipher {
        url: String,
        sp: String,
        s: String,
        reply: oneshot::Sender<Result<DecipherJsOutput, String>>,
    },
}

#[derive(Debug, Clone)]
struct PlayerMeta {
    player_id: String,
    js_url: String,
    sts: u64,
    fetched_at: u64,
    n_fn_snippet: Option<String>,
}

#[derive(Debug)]
struct BoundedNCache {
    player_id: String,
    map: HashMap<String, String>,
    order: VecDeque<String>,
    capacity: usize,
}

impl BoundedNCache {
    fn new(capacity: usize) -> Self {
        Self {
            player_id: String::new(),
            map: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    fn get(&mut self, player_id: &str, n_in: &str) -> Option<String> {
        if self.player_id != player_id {
            self.map.clear();
            self.order.clear();
            self.player_id = player_id.to_string();
            return None;
        }
        let val = self.map.get(n_in)?.clone();
        self.order.retain(|k| k != n_in);
        self.order.push_back(n_in.to_string());
        Some(val)
    }

    fn insert(&mut self, player_id: &str, n_in: String, n_out: String) {
        if self.player_id != player_id {
            self.map.clear();
            self.order.clear();
            self.player_id = player_id.to_string();
        }
        if self.map.contains_key(&n_in) {
            self.order.retain(|k| k != &n_in);
        } else {
            while self.order.len() >= self.capacity {
                if let Some(oldest) = self.order.pop_front() {
                    self.map.remove(&oldest);
                }
            }
        }
        self.order.push_back(n_in.clone());
        self.map.insert(n_in, n_out);
    }
}

#[derive(Clone)]
pub struct PlayerCipher {
    meta: Arc<RwLock<Option<PlayerMeta>>>,
    n_cache: Arc<std::sync::Mutex<BoundedNCache>>,
    potoken_svc: Arc<OnceLock<PoTokenService>>,
    load_lock: Arc<tokio::sync::Mutex<()>>,
    worker_tx: mpsc::UnboundedSender<CipherWorkerMsg>,
}

impl Default for PlayerCipher {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerCipher {
    pub fn new() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<CipherWorkerMsg>();

        std::thread::spawn(move || {
            let rt = Runtime::new().expect("Failed creating QuickJS runtime");
            rt.set_memory_limit(128 * 1024 * 1024);
            let mut ctx: Option<Context> = None;

            while let Some(msg) = rx.blocking_recv() {
                match msg {
                    CipherWorkerMsg::Load { script, reply } => {
                        let res = (|| -> Result<(), String> {
                            let new_ctx = Context::full(&rt)
                                .map_err(|e| format!("QuickJS context error: {e}"))?;
                            new_ctx.with(|c| {
                                c.eval::<(), _>(BROWSER_SHIM_JS)
                                    .map_err(|e| format!("QuickJS shim error: {e} ({:?})", c.catch()))?;
                                c.eval::<(), _>(script.as_str())
                                    .map_err(|e| format!("QuickJS base.js eval error: {e} ({:?})", c.catch()))?;
                                Ok::<(), String>(())
                            })?;
                            ctx = Some(new_ctx);
                            Ok(())
                        })();
                        let _ = reply.send(res);
                    }
                    CipherWorkerMsg::Decipher { url, sp, s, reply } => {
                        let Some(ref active_ctx) = ctx else {
                            let _ = reply.send(Err("Player cipher VM not loaded".to_string()));
                            continue;
                        };
                        let res = active_ctx.with(|c| {
                            let u_json = serde_json::to_string(&url).unwrap_or_else(|_| "\"\"".to_string());
                            let sp_json = serde_json::to_string(&sp).unwrap_or_else(|_| "\"sig\"".to_string());
                            let s_json = serde_json::to_string(&s).unwrap_or_else(|_| "\"\"".to_string());
                            let call = format!(
                                "JSON.stringify(globalThis.__SONORA_DECIPHER__({u_json}, {sp_json}, {s_json}))"
                            );
                            let raw: String = c
                                .eval(call.as_str())
                                .map_err(|e| format!("QuickJS decipher eval error: {e}"))?;
                            serde_json::from_str::<DecipherJsOutput>(&raw)
                                .map_err(|e| format!("Invalid decipher JSON: {e}"))
                        });
                        let _ = reply.send(res);
                    }
                }
            }
        });

        Self {
            meta: Arc::new(RwLock::new(None)),
            n_cache: Arc::new(std::sync::Mutex::new(BoundedNCache::new(N_CACHE_CAPACITY))),
            potoken_svc: Arc::new(OnceLock::new()),
            load_lock: Arc::new(tokio::sync::Mutex::new(())),
            worker_tx: tx,
        }
    }

    pub fn set_potoken_service(&self, svc: PoTokenService) {
        let _ = self.potoken_svc.set(svc);
    }

    pub async fn get_signature_timestamp(&self, http: &Client) -> Result<u64, String> {
        let now = now_secs();
        if let Some(ref m) = *self.meta.read().await {
            if now.saturating_sub(m.fetched_at) < 3600 {
                return Ok(m.sts);
            }
        }
        self.refresh_player(http).await
    }

    pub async fn refresh_player(&self, http: &Client) -> Result<u64, String> {
        let _guard = self.load_lock.lock().await;
        let now = now_secs();

        let html = http
            .get("https://music.youtube.com/")
            .header(reqwest::header::USER_AGENT, WEB_REMIX_USER_AGENT)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("Failed fetching music.youtube.com for player JS: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Failed reading music.youtube.com HTML: {e}"))?;

        let js_re = Regex::new(r#"/s/player/[a-zA-Z0-9_-]+/(?:player_es6|player_ias)\.vflset/[^"']+/base\.js"#)
            .map_err(|e| e.to_string())?;
        let rel_path = js_re
            .find(&html)
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| "Could not find player base.js path in music.youtube.com".to_string())?;

        let player_id = extract_player_id(&rel_path);
        if let Some(ref m) = *self.meta.read().await {
            if m.player_id == player_id && now.saturating_sub(m.fetched_at) < 3600 {
                return Ok(m.sts);
            }
        }

        let js_url = format!("https://music.youtube.com{rel_path}");
        let js_code = http
            .get(&js_url)
            .header(reqwest::header::USER_AGENT, WEB_REMIX_USER_AGENT)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("Failed fetching player base.js: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Failed reading player base.js: {e}"))?;

        let sts_re = Regex::new(r"signatureTimestamp[:=](\d+)").map_err(|e| e.to_string())?;
        let sts = sts_re
            .captures(&js_code)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .ok_or_else(|| "Could not extract signatureTimestamp from base.js".to_string())?;

        let instrumented = instrument_base_js(&js_code)?;
        let n_fn_snippet = extract_standalone_n_snippet(&js_code);

        let (tx, rx) = oneshot::channel();
        self.worker_tx
            .send(CipherWorkerMsg::Load {
                script: instrumented,
                reply: tx,
            })
            .map_err(|_| "Cipher worker channel closed".to_string())?;

        rx.await
            .map_err(|_| "Cipher worker dropped load reply".to_string())??;

        let mut guard = self.meta.write().await;
        *guard = Some(PlayerMeta {
            player_id,
            js_url,
            sts,
            fetched_at: now,
            n_fn_snippet,
        });

        Ok(sts)
    }

    pub async fn decipher_signature_cipher(
        &self,
        http: &Client,
        signature_cipher: &str,
    ) -> Result<String, String> {
        let _ = self.get_signature_timestamp(http).await?;

        let mut raw_url: Option<String> = None;
        let mut sp = String::from("sig");
        let mut s = String::new();

        for (k, v) in url::form_urlencoded::parse(signature_cipher.as_bytes()) {
            match k.as_ref() {
                "url" => raw_url = Some(v.into_owned()),
                "sp" => sp = v.into_owned(),
                "s" => s = v.into_owned(),
                _ => {}
            }
        }

        let base_url = raw_url.ok_or_else(|| "Missing url in signatureCipher".to_string())?;

        let (tx, rx) = oneshot::channel();
        self.worker_tx
            .send(CipherWorkerMsg::Decipher {
                url: base_url.clone(),
                sp: sp.clone(),
                s,
                reply: tx,
            })
            .map_err(|_| "Cipher worker channel closed".to_string())?;

        let out = rx
            .await
            .map_err(|_| "Cipher worker dropped decipher reply".to_string())??;

        if let Some(err) = out.err {
            return Err(format!("JS decipher error: {err}"));
        }

        let mut resolved_n = out.n.clone();
        if let Some(n_in) = extract_query_param(&base_url, "n") {
            let need_n_fallback = resolved_n
                .as_deref()
                .is_none_or(|v| v.is_empty() || v == n_in.as_str());
            if need_n_fallback {
                if let Some(solved) = self.solve_n_cached_or_worker(&n_in).await {
                    resolved_n = Some(solved);
                }
            } else if let Some(ref solved) = resolved_n {
                self.store_n_cache(&n_in, solved).await;
            }
        }

        build_final_url(&base_url, &sp, out.sig.as_deref(), resolved_n.as_deref())
    }

    pub async fn decipher_direct_url(&self, http: &Client, direct_url: &str) -> Result<String, String> {
        // If a direct URL contains an `n` query param, run n-transform (cache -> QuickJS -> potoken-worker)
        let Some(n_in) = extract_query_param(direct_url, "n") else {
            return Ok(direct_url.to_string());
        };
        if self.get_signature_timestamp(http).await.is_err() {
            return Ok(direct_url.to_string());
        }

        let player_id = self
            .meta
            .read()
            .await
            .as_ref()
            .map(|m| m.player_id.clone())
            .unwrap_or_default();
        if let Ok(mut cache) = self.n_cache.lock() {
            if let Some(cached_n) = cache.get(&player_id, &n_in) {
                return Ok(replace_n_param(direct_url, &cached_n));
            }
        }

        let (tx, rx) = oneshot::channel();
        if self
            .worker_tx
            .send(CipherWorkerMsg::Decipher {
                url: direct_url.to_string(),
                sp: String::new(),
                s: String::new(),
                reply: tx,
            })
            .is_ok()
        {
            if let Ok(Ok(out)) = rx.await {
                if let Some(ref n_val) = out.n {
                    if !n_val.is_empty() && n_val != &n_in {
                        self.store_n_cache(&n_in, n_val).await;
                        return Ok(replace_n_param(direct_url, n_val));
                    }
                }
            }
        }

        if let Some(fallback_n) = self.solve_n_cached_or_worker(&n_in).await {
            return Ok(replace_n_param(direct_url, &fallback_n));
        }

        Ok(direct_url.to_string())
    }

    async fn store_n_cache(&self, n_in: &str, n_out: &str) {
        let player_id = self
            .meta
            .read()
            .await
            .as_ref()
            .map(|m| m.player_id.clone())
            .unwrap_or_default();
        if let Ok(mut cache) = self.n_cache.lock() {
            cache.insert(&player_id, n_in.to_string(), n_out.to_string());
        }
    }

    async fn solve_n_cached_or_worker(&self, n_in: &str) -> Option<String> {
        let (player_id, snippet) = {
            let g = self.meta.read().await;
            match g.as_ref() {
                Some(m) => (m.player_id.clone(), m.n_fn_snippet.clone()),
                None => return None,
            }
        };
        if let Ok(mut cache) = self.n_cache.lock() {
            if let Some(hit) = cache.get(&player_id, n_in) {
                return Some(hit);
            }
        }
        let svc = self.potoken_svc.get()?.clone();
        let code = snippet?;
        let solved = svc.eval_n_in_worker(&code, n_in).await.ok()?;
        if !solved.is_empty() && solved != n_in {
            if let Ok(mut cache) = self.n_cache.lock() {
                cache.insert(&player_id, n_in.to_string(), solved.clone());
            }
            return Some(solved);
        }
        None
    }

    pub async fn player_js_url(&self) -> Option<String> {
        self.meta.read().await.as_ref().map(|m| m.js_url.clone())
    }
}

fn extract_player_id(path: &str) -> String {
    Regex::new(r"/s/player/([a-zA-Z0-9_-]+)/")
        .ok()
        .and_then(|re| re.captures(path))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

fn extract_query_param(url_str: &str, key: &str) -> Option<String> {
    let parsed = Url::parse(url_str).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == key {
            return Some(v.into_owned());
        }
    }
    None
}

fn replace_n_param(url_str: &str, new_n: &str) -> String {
    if let Ok(mut parsed) = Url::parse(url_str) {
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| {
                if k == "n" {
                    (k.into_owned(), new_n.to_string())
                } else {
                    (k.into_owned(), v.into_owned())
                }
            })
            .collect();
        parsed.query_pairs_mut().clear().extend_pairs(pairs);
        return parsed.to_string();
    }
    url_str.to_string()
}

fn extract_standalone_n_snippet(js_code: &str) -> Option<String> {
    let re = Regex::new(
        r#"\.get\("n"\)\)&&\([a-zA-Z0-9_$]+=([a-zA-Z0-9_$]+)(?:\[(\d+)\])?\([a-zA-Z0-9_$]+\)"#,
    )
    .ok()?;
    let cap = re.captures(js_code)?;
    let fn_name = cap.get(1)?.as_str();
    let arr_idx = cap.get(2).and_then(|m| m.as_str().parse::<usize>().ok());

    let resolved_name = if let Some(idx) = arr_idx {
        let arr_re = Regex::new(&format!(r"var {}=\[(.*?)\]", regex::escape(fn_name))).ok()?;
        let elems = arr_re.captures(js_code)?.get(1)?.as_str();
        elems
            .split(',')
            .nth(idx)?
            .trim()
            .to_string()
    } else {
        fn_name.to_string()
    };

    let def_pat = format!(
        r"(?:var\s+{0}|(?:window|g)\.{0})\s*=\s*(function\([^)]*\)\{{)",
        regex::escape(&resolved_name)
    );
    let def_re = Regex::new(&def_pat).ok()?;
    let m = def_re.captures(js_code)?.get(1)?;
    let start = m.start();
    let bytes = js_code.as_bytes();
    let mut depth = 0i32;
    let mut in_str = None::<u8>;
    let mut escaped = false;
    let mut i = start;
    while i < bytes.len() && (i - start) < 48_000 {
        let b = bytes[i];
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                in_str = None;
            }
        } else {
            match b {
                b'\'' | b'"' | b'`' => in_str = Some(b),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(js_code[start..=i].to_string());
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn find_sig_helper_fn(js_code: &str) -> Option<String> {
    let patterns = [
        r#"([a-zA-Z0-9_$]+)=function\([a-zA-Z0-9_$]+,[a-zA-Z0-9_$]+="",[a-zA-Z0-9_$]+=""\)\{[a-zA-Z0-9_$]+=new [a-zA-Z0-9_$.]+\([a-zA-Z0-9_$]+,!0\);[a-zA-Z0-9_$]+\.set\("alr","yes"\)"#,
        r#"([a-zA-Z0-9_$]+)=function\([a-zA-Z0-9_$]+,[a-zA-Z0-9_$]+(?:="[^"]*")?,[a-zA-Z0-9_$]+(?:="[^"]*")?\)\{[^\}]{0,160}\.set\("alr","yes"\)"#,
    ];
    for pat in patterns {
        if let Ok(re) = Regex::new(pat) {
            if let Some(name) = re
                .captures(js_code)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
            {
                return Some(name);
            }
        }
    }
    None
}

fn find_n_transform_expr(js_code: &str) -> Option<String> {
    // 1. Structural URL-wrapper helper (t = fn(t, !1))
    if let Ok(vb_re) = Regex::new(
        r#"([a-zA-Z0-9_$]+)=function\(([a-zA-Z0-9_$]+),[a-zA-Z0-9_$]+=!1\)\{[a-zA-Z0-9_$]+\(\d+,\d+,[a-zA-Z0-9_$]+\);if\([a-zA-Z0-9_$]+\["#,
    ) {
        if let Some(name) = vb_re
            .captures(js_code)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
        {
            return Some(format!("try{{t={name}(t,!1);}}catch(_e){{}}"));
        }
    }

    // 2. `.get("n"))&&(b=fn(b))` or `(b=arr[idx](b))` with `t.set("n", b)`
    if let Ok(n_re) = Regex::new(
        r#"\.get\("n"\)\)&&\([a-zA-Z0-9_$]+=([a-zA-Z0-9_$]+(?:\[\d+\])?)\([a-zA-Z0-9_$]+\)"#,
    ) {
        if let Some(callable) = n_re
            .captures(js_code)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
        {
            return Some(format!(
                "try{{var __nv=t.get('n');if(__nv){{t.set('n',{callable}(__nv));}}}}catch(_e){{}}"
            ));
        }
    }

    None
}

fn instrument_base_js(js_code: &str) -> Result<String, String> {
    let jw_fn = find_sig_helper_fn(js_code)
        .ok_or_else(|| "Could not locate signature decipher helper in base.js".to_string())?;

    let vb_call = find_n_transform_expr(js_code).unwrap_or_default();

    let hook = format!(
        ";globalThis.__SONORA_DECIPHER__=function(u,sp,s){{try{{var t={jw_fn}(u,sp,s);{vb_call}return{{sig:sp?(t.get(sp)||null):null,n:t.get('n')||null,err:null}};}}catch(e){{return{{sig:null,n:null,err:String(e)}};}}}};"
    );

    let end_marker = "})(_yt_player);";
    if let Some(idx) = js_code.rfind(end_marker) {
        let mut out = String::with_capacity(js_code.len() + hook.len() + 32);
        out.push_str(&js_code[..idx]);
        out.push_str(&hook);
        out.push_str("}).call(globalThis,_yt_player);");
        Ok(out)
    } else {
        Err("Unexpected base.js footer wrapper".to_string())
    }
}

fn build_final_url(
    base_url: &str,
    sp: &str,
    sig_raw: Option<&str>,
    n_val: Option<&str>,
) -> Result<String, String> {
    let mut parsed = Url::parse(base_url).map_err(|e| format!("Invalid stream URL: {e}"))?;

    let decoded_sig = sig_raw.map(|raw| {
        url::form_urlencoded::parse(format!("v={raw}").as_bytes())
            .next()
            .map(|(_, v)| v.into_owned())
            .unwrap_or_else(|| raw.to_string())
    });

    let mut pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| {
            let k_ref = k.as_ref();
            k_ref != "alr" && k_ref != sp && (n_val.is_none() || k_ref != "n")
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    pairs.push(("alr".to_string(), "yes".to_string()));
    if let Some(sig) = decoded_sig {
        if !sig.is_empty() {
            pairs.push((sp.to_string(), sig));
        }
    }
    if let Some(n) = n_val {
        if !n.is_empty() {
            pairs.push(("n".to_string(), n.to_string()));
        }
    }

    parsed.query_pairs_mut().clear().extend_pairs(pairs);
    Ok(parsed.to_string())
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
    fn quickjs_shim_and_instrumentation_work() {
        let fake_base_js = r#"
var _yt_player={};(function(g){var jw,Vb,Qb;
g.Tb=function(u){this.u=u;this.p={};var q=u.split('?')[1]||'';q.split('&').forEach(function(kv){var a=kv.split('=');if(a[0])this.p[a[0]]=a[1]||'';}.bind(this));};
g.Tb.prototype.set=function(k,v){this.p[k]=v;};
g.Tb.prototype.get=function(k){return this.p[k];};
jw=function(a,b="",c=""){a=new g.Tb(a,!0);a.set("alr","yes");c&&a.set(b,encodeURIComponent(c.split("").reverse().join("")));return a};
Vb=function(a,b=!1){Qb(23,1165,a);if(a["path"]!=="/x"){a.set("n","decoded_n");}return a};
Qb=function(){};
})(_yt_player);
"#;
        let instrumented = instrument_base_js(fake_base_js).expect("instrumentation failed");
        let rt = Runtime::new().expect("rt");
        let ctx = Context::full(&rt).expect("ctx");
        let out_json: String = ctx.with(|c| {
            c.eval::<(), _>(BROWSER_SHIM_JS)
                .map_err(|e| format!("shim: {e} ({:?})", c.catch()))
                .unwrap();
            c.eval::<(), _>(instrumented.as_str())
                .map_err(|e| format!("basejs: {e} ({:?})", c.catch()))
                .unwrap();
            c.eval::<String, _>(
                r#"JSON.stringify(globalThis.__SONORA_DECIPHER__("https://rr1.googlevideo.com/videoplayback?n=abc", "sig", "123="))"#,
            )
            .map_err(|e| format!("decipher: {e} ({:?})", c.catch()))
            .unwrap()
        });

        let parsed: DecipherJsOutput = serde_json::from_str(&out_json).expect("json");
        assert!(parsed.err.is_none());
        assert_eq!(parsed.sig.as_deref(), Some("%3D321"));
        assert_eq!(parsed.n.as_deref(), Some("decoded_n"));

        let built = build_final_url(
            "https://rr1.googlevideo.com/videoplayback?n=abc",
            "sig",
            parsed.sig.as_deref(),
            parsed.n.as_deref(),
        )
        .expect("build url");
        assert!(built.contains("alr=yes"));
        assert!(built.contains("sig=%3D321"));
        assert!(built.contains("n=decoded_n"));
    }

    #[test]
    fn cascading_n_transform_array_indexed_pattern_and_cache_work() {
        let fake_array_base_js = r#"
var _yt_player={};(function(g){var jw,nArr;
g.Tb=function(u){this.u=u;this.p={};var q=u.split('?')[1]||'';q.split('&').forEach(function(kv){var a=kv.split('=');if(a[0])this.p[a[0]]=a[1]||'';}.bind(this));};
g.Tb.prototype.set=function(k,v){this.p[k]=v;};
g.Tb.prototype.get=function(k){return this.p[k];};
jw=function(a,b="",c=""){a=new g.Tb(a,!0);a.set("alr","yes");c&&a.set(b,c);return a};
var nFn=function(x){return x+"_ok";};
nArr=[nFn];
if(a.get("n"))&&(b=nArr[0](b));
})(_yt_player);
"#;
        let instrumented = instrument_base_js(fake_array_base_js).expect("cascade should instrument");
        let rt = Runtime::new().expect("rt");
        let ctx = Context::full(&rt).expect("ctx");
        let out_json: String = ctx.with(|c| {
            c.eval::<(), _>(BROWSER_SHIM_JS).unwrap();
            let cleaned = instrumented.replace("if(a.get(\"n\"))&&(b=nArr[0](b));", "");
            c.eval::<(), _>(cleaned.as_str()).unwrap();
            c.eval::<String, _>(
                r#"JSON.stringify(globalThis.__SONORA_DECIPHER__("https://rr1.googlevideo.com/videoplayback?n=raw1", "sig", "xyz"))"#,
            )
            .unwrap()
        });
        let parsed: DecipherJsOutput = serde_json::from_str(&out_json).expect("json");
        assert_eq!(parsed.n.as_deref(), Some("raw1_ok"));

        let mut cache = BoundedNCache::new(1024);
        cache.insert("p1", "raw1".into(), "raw1_ok".into());
        assert_eq!(cache.get("p1", "raw1").as_deref(), Some("raw1_ok"));
        assert_eq!(cache.get("p2", "raw1"), None);
    }
}
