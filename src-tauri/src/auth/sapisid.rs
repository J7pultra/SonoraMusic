use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, COOKIE, ORIGIN, REFERER, USER_AGENT};
use sha1::{Digest, Sha1};

use crate::auth::AuthSession;

pub const YTM_ORIGIN: &str = "https://music.youtube.com";
pub const WEB_REMIX_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Generates `SAPISIDHASH` (and `SAPISID1PHASH`/`SAPISID3PHASH` when 1P/3P APISID cookies exist)
/// for YouTube InnerTube authenticated requests.
pub fn compute_sapisidhash(sapisid: &str, origin: &str, timestamp_secs: u64) -> String {
    let payload = format!("{timestamp_secs} {sapisid} {origin}");
    let mut hasher = Sha1::new();
    hasher.update(payload.as_bytes());
    let digest = hasher.finalize();
    let hash_hex = hex::encode(digest);
    format!("SAPISIDHASH {timestamp_secs}_{hash_hex}")
}

fn compute_sapisid_scheme(scheme: &str, key: &str, origin: &str, ts: u64) -> String {
    let payload = format!("{ts} {key} {origin}");
    let mut hasher = Sha1::new();
    hasher.update(payload.as_bytes());
    let hash_hex = hex::encode(hasher.finalize());
    format!("{scheme} {ts}_{hash_hex}")
}

pub fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Builds the full InnerTube HTTP header set including `Authorization: SAPISIDHASH ...` when signed in.
pub fn build_ytm_headers(session: &AuthSession) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ORIGIN, HeaderValue::from_static(YTM_ORIGIN));
    headers.insert(
        REFERER,
        HeaderValue::from_static("https://music.youtube.com/"),
    );
    headers.insert("X-Origin", HeaderValue::from_static(YTM_ORIGIN));
    headers.insert("X-Goog-AuthUser", HeaderValue::from_static("0"));
    headers.insert(
        "X-Youtube-Client-Name",
        HeaderValue::from_static("67"),
    );
    headers.insert(
        "X-Youtube-Client-Version",
        HeaderValue::from_static("1.20241127.01.00"),
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(WEB_REMIX_USER_AGENT));

    if session.is_authenticated() {
        let cookie_str = session.cookie_header();
        if let Ok(val) = HeaderValue::from_str(&cookie_str) {
            headers.insert(COOKIE, val);
        }
        let ts = unix_timestamp_secs();
        let mut auth_parts = Vec::new();
        if let Some(sapisid) = session.sapisid_value() {
            auth_parts.push(compute_sapisid_scheme("SAPISIDHASH", sapisid, YTM_ORIGIN, ts));
        }
        if let Some(p1) = session.cookies.get("__Secure-1PAPISID").filter(|v| !v.is_empty()) {
            auth_parts.push(compute_sapisid_scheme("SAPISID1PHASH", p1, YTM_ORIGIN, ts));
        }
        if let Some(p3) = session.cookies.get("__Secure-3PAPISID").filter(|v| !v.is_empty()) {
            auth_parts.push(compute_sapisid_scheme("SAPISID3PHASH", p3, YTM_ORIGIN, ts));
        }
        if !auth_parts.is_empty() {
            if let Ok(val) = HeaderValue::from_str(&auth_parts.join(" ")) {
                headers.insert(AUTHORIZATION, val);
            }
        }
    }

    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sapisidhash_matches_expected_format() {
        let header = compute_sapisidhash("test_sapisid", "https://music.youtube.com", 1_700_000_000);
        assert!(header.starts_with("SAPISIDHASH 1700000000_"));
        assert_eq!(header.len(), "SAPISIDHASH 1700000000_".len() + 40);
    }
}
