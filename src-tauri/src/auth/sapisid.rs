use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, COOKIE, ORIGIN, REFERER, USER_AGENT};
use sha1::{Digest, Sha1};

use crate::auth::AuthSession;

pub const YTM_ORIGIN: &str = "https://music.youtube.com";
pub const WEB_REMIX_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Generates `SAPISIDHASH {timestamp}_{sha1_hex}` for YouTube InnerTube authenticated requests.
pub fn compute_sapisidhash(sapisid: &str, origin: &str, timestamp_secs: u64) -> String {
    let payload = format!("{timestamp_secs} {sapisid} {origin}");
    let mut hasher = Sha1::new();
    hasher.update(payload.as_bytes());
    let digest = hasher.finalize();
    let hash_hex = hex::encode(digest);
    format!("SAPISIDHASH {timestamp_secs}_{hash_hex}")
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
        if let Some(sapisid) = session.sapisid_value() {
            let auth = compute_sapisidhash(sapisid, YTM_ORIGIN, unix_timestamp_secs());
            if let Ok(val) = HeaderValue::from_str(&auth) {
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
