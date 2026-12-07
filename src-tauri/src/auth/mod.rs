pub mod login_window;
pub mod sapisid;

use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::config::{atomic_write_json, read_json_or_default, session_path};
use crate::models::{AuthStatus, UserAccount};

pub const CRITICAL_COOKIE_NAMES: &[&str] = &[
    "SAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PAPISID",
    "HSID",
    "SSID",
    "APISID",
    "SID",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "SIDCC",
    "LOGIN_INFO",
    "PREF",
    "SOCS",
    "VISITOR_INFO1_LIVE",
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AuthSession {
    pub cookies: HashMap<String, String>,
    pub account: Option<UserAccount>,
    pub updated_at: u64,
}

impl AuthSession {
    pub fn is_authenticated(&self) -> bool {
        let has_sapisid = self.cookies.contains_key("SAPISID")
            || self.cookies.contains_key("__Secure-3PAPISID");
        let has_sid = self.cookies.contains_key("SID")
            || self.cookies.contains_key("__Secure-3PSID")
            || self.cookies.contains_key("LOGIN_INFO");
        has_sapisid && has_sid
    }

    pub fn sapisid_value(&self) -> Option<&str> {
        self.cookies
            .get("SAPISID")
            .or_else(|| self.cookies.get("__Secure-3PAPISID"))
            .or_else(|| self.cookies.get("__Secure-1PAPISID"))
            .map(|s| s.as_str())
    }

    pub fn cookie_header(&self) -> String {
        let mut pairs: Vec<String> = self
            .cookies
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        pairs.sort();
        pairs.join("; ")
    }

    pub fn to_status(&self) -> AuthStatus {
        AuthStatus {
            authenticated: self.is_authenticated(),
            account: if self.is_authenticated() {
                self.account.clone()
            } else {
                None
            },
        }
    }
}

pub type SharedAuth = Arc<RwLock<AuthSession>>;

pub fn load_session() -> AuthSession {
    session_path()
        .map(|p| read_json_or_default(&p))
        .unwrap_or_default()
}

pub fn save_session(session: &AuthSession) -> Result<(), String> {
    let path = session_path()?;
    atomic_write_json(&path, session)
}

pub fn clear_session_file() -> Result<(), String> {
    let path = session_path()?;
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to remove session file: {e}"))?;
    }
    Ok(())
}
