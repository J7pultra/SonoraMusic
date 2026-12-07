use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use reqwest::Client;
use rquickjs::{Context, Runtime};
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot, RwLock};
use url::Url;

use crate::auth::sapisid::WEB_REMIX_USER_AGENT;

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
    js_url: String,
    sts: u64,
    fetched_at: u64,
}

#[derive(Clone)]
pub struct PlayerCipher {
    meta: Arc<RwLock<Option<PlayerMeta>>>,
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
            load_lock: Arc::new(tokio::sync::Mutex::new(())),
            worker_tx: tx,
        }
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
        if let Some(ref m) = *self.meta.read().await {
            if now.saturating_sub(m.fetched_at) < 3600 {
                return Ok(m.sts);
            }
        }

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
            js_url,
            sts,
            fetched_at: now,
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

        build_final_url(&base_url, &sp, out.sig.as_deref(), out.n.as_deref())
    }

    pub async fn decipher_direct_url(&self, http: &Client, direct_url: &str) -> Result<String, String> {
        // If a direct URL contains an `n` query param, run n-transform when loaded to avoid YouTube throttling
        if !direct_url.contains("&n=") && !direct_url.contains("?n=") {
            return Ok(direct_url.to_string());
        }
        if self.get_signature_timestamp(http).await.is_err() {
            return Ok(direct_url.to_string());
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
            .is_err()
        {
            return Ok(direct_url.to_string());
        }

        if let Ok(Ok(out)) = rx.await {
            if let Some(ref n_val) = out.n {
                if !n_val.is_empty() {
                    if let Ok(mut parsed) = Url::parse(direct_url) {
                        let pairs: Vec<(String, String)> = parsed
                            .query_pairs()
                            .map(|(k, v)| {
                                if k == "n" {
                                    (k.into_owned(), n_val.clone())
                                } else {
                                    (k.into_owned(), v.into_owned())
                                }
                            })
                            .collect();
                        parsed.query_pairs_mut().clear().extend_pairs(pairs);
                        return Ok(parsed.to_string());
                    }
                }
            }
        }
        Ok(direct_url.to_string())
    }

    pub async fn player_js_url(&self) -> Option<String> {
        self.meta.read().await.as_ref().map(|m| m.js_url.clone())
    }
}

fn instrument_base_js(js_code: &str) -> Result<String, String> {
    let jw_re = Regex::new(
        r#"([a-zA-Z0-9_$]+)=function\(([a-zA-Z0-9_$]+),([a-zA-Z0-9_$]+)="",([a-zA-Z0-9_$]+)=""\)\{[a-zA-Z0-9_$]+=new [a-zA-Z0-9_$.]+\([a-zA-Z0-9_$]+,!0\);[a-zA-Z0-9_$]+\.set\("alr","yes"\)"#,
    )
    .map_err(|e| e.to_string())?;

    let jw_fn = jw_re
        .captures(js_code)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| "Could not locate signature decipher helper in base.js".to_string())?;

    let vb_re = Regex::new(
        r#"([a-zA-Z0-9_$]+)=function\(([a-zA-Z0-9_$]+),[a-zA-Z0-9_$]+=!1\)\{[a-zA-Z0-9_$]+\(\d+,\d+,[a-zA-Z0-9_$]+\);if\([a-zA-Z0-9_$]+\["#,
    )
    .map_err(|e| e.to_string())?;

    let vb_fn = vb_re
        .captures(js_code)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());

    let vb_call = match vb_fn {
        Some(ref name) => format!("try{{t={name}(t,!1);}}catch(_e){{}}"),
        None => String::new(),
    };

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
}
