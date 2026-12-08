use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::RwLock;
use url::Url;

use crate::config::{apple_session_path, atomic_write_json, read_json_or_default};
use crate::models::{
    Album, AlbumRef, ArtistProfile, ArtistRef, HomeSection, LibraryData, MediaItem, Playlist,
    SearchResults, Track, UserAccount,
};
use crate::providers::{AccountSession, MusicProvider, ProviderKind};

const APPLE_MUSIC_URL: &str = "https://music.apple.com/us/new";
const APPLE_AMP_BASE: &str = "https://amp-api.music.apple.com/v1";
const APPLE_LOGIN_WINDOW: &str = "apple-login";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AppleSessionData {
    pub media_user_token: String,
    pub developer_token: String,
    pub storefront: String,
    pub account: Option<UserAccount>,
    pub updated_at: u64,
}

impl AppleSessionData {
    pub fn is_authenticated(&self) -> bool {
        !self.media_user_token.trim().is_empty() && !self.developer_token.trim().is_empty()
    }
}

pub type SharedAppleSession = Arc<RwLock<AppleSessionData>>;

pub fn load_apple_session() -> AppleSessionData {
    apple_session_path()
        .map(|p| read_json_or_default(&p))
        .unwrap_or_default()
}

pub fn save_apple_session(s: &AppleSessionData) -> Result<(), String> {
    let path = apple_session_path()?;
    atomic_write_json(&path, s)
}

pub fn clear_apple_session_file() -> Result<(), String> {
    let path = apple_session_path()?;
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed removing Apple Music session: {e}"))?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct AppleMusicProvider {
    http: Client,
    session: SharedAppleSession,
    track_cache: Arc<RwLock<HashMap<String, Track>>>,
}

impl AppleMusicProvider {
    pub fn new(session: SharedAppleSession) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("Failed creating Apple Music HTTP client");
        Self {
            http,
            session,
            track_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    async fn cache_tracks(&self, tracks: &[Track]) {
        if tracks.is_empty() {
            return;
        }
        let mut guard = self.track_cache.write().await;
        if guard.len() > 2500 {
            guard.clear();
        }
        for t in tracks {
            if !t.id.is_empty() {
                guard.insert(t.id.clone(), t.clone());
            }
        }
    }

    pub fn session_state(&self) -> &SharedAppleSession {
        &self.session
    }

    pub async fn clear_session(&self) -> Result<(), String> {
        *self.session.write().await = AppleSessionData::default();
        clear_apple_session_file()
    }

    pub async fn fetch_developer_token(http: &Client) -> Result<String, String> {
        let html = http
            .get(APPLE_MUSIC_URL)
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .send()
            .await
            .map_err(|e| format!("Apple Music web fetch error: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Apple Music HTML read error: {e}"))?;

        let js_re = Regex::new(r#"/assets/index[^"\s>]+\.js"#).map_err(|e| e.to_string())?;
        let rel = js_re
            .find(&html)
            .map(|m| m.as_str())
            .ok_or_else(|| "No se encontró el script principal de Apple Music".to_string())?;

        let js = http
            .get(format!("https://music.apple.com{rel}"))
            .send()
            .await
            .map_err(|e| format!("Apple Music JS fetch error: {e}"))?
            .text()
            .await
            .map_err(|e| format!("Apple Music JS read error: {e}"))?;

        let jwt_re = Regex::new(r"eyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}")
            .map_err(|e| e.to_string())?;
        let tok = jwt_re
            .find(&js)
            .map(|m| m.as_str().to_string())
            .ok_or_else(|| "No se pudo extraer developerToken de Apple Music".to_string())?;

        Ok(tok)
    }

    async fn ensure_dev_token(&self) -> Result<(String, String, String), String> {
        let mut s = self.session.read().await.clone();
        if s.developer_token.trim().is_empty() {
            let dev = Self::fetch_developer_token(&self.http).await?;
            s.developer_token = dev;
            if s.is_authenticated() {
                let _ = save_apple_session(&s);
            }
            *self.session.write().await = s.clone();
        }
        let sf = if s.storefront.is_empty() {
            "us".to_string()
        } else {
            s.storefront
        };
        Ok((s.developer_token, s.media_user_token, sf))
    }

    async fn amp_get(&self, path: &str) -> Result<Value, String> {
        let (dev_tok, mut user_tok, _sf) = self.ensure_dev_token().await?;
        if path.starts_with("/me") && user_tok.trim().is_empty() {
            return Err("Sin sesión activa en Apple Music".to_string());
        }
        let url = if path.starts_with("http") {
            path.to_string()
        } else {
            format!("{APPLE_AMP_BASE}{path}")
        };

        let mut req = self
            .http
            .get(&url)
            .bearer_auth(&dev_tok)
            .header("Origin", "https://music.apple.com")
            .header("Referer", "https://music.apple.com/");
        if !user_tok.trim().is_empty() {
            req = req.header("Music-User-Token", &user_tok);
        }

        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("Apple Music API error: {e}"))?;

        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            if let Ok(fresh_dev) = Self::fetch_developer_token(&self.http).await {
                {
                    let mut guard = self.session.write().await;
                    guard.developer_token = fresh_dev.clone();
                    user_tok = guard.media_user_token.clone();
                    let _ = save_apple_session(&guard);
                }
                let mut retry = self
                    .http
                    .get(&url)
                    .bearer_auth(&fresh_dev)
                    .header("Origin", "https://music.apple.com")
                    .header("Referer", "https://music.apple.com/");
                if !user_tok.trim().is_empty() {
                    retry = retry.header("Music-User-Token", &user_tok);
                }
                resp = retry
                    .send()
                    .await
                    .map_err(|e| format!("Apple Music retry error: {e}"))?;
            }
        }

        let status = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("Apple Music HTTP {status}: {txt}"));
        }
        serde_json::from_str(&txt).map_err(|e| format!("Apple Music JSON error: {e}"))
    }

    pub async fn fetch_account(&self) -> Result<AccountSession, String> {
        let mut storefront = "us".to_string();
        if let Ok(sf_val) = self.amp_get("/me/storefront").await {
            if let Some(id) = sf_val
                .get("data")
                .and_then(|d| d.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.get("id"))
                .and_then(|s| s.as_str())
            {
                storefront = id.to_string();
            }
        }

        let mut is_premium = false;
        let mut explicit_inactive = false;
        let mut plan_label = "Gratis".to_string();
        if let Ok(sub_val) = self.amp_get("/me/account/subscription").await {
            let active = sub_val
                .get("data")
                .and_then(|d| {
                    d.get("active").or_else(|| {
                        d.as_array()
                            .and_then(|arr| arr.first())
                            .and_then(|x| x.get("active"))
                    })
                })
                .or_else(|| sub_val.get("active"))
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let serialized = sub_val.to_string().to_lowercase();
            if active
                || serialized.contains("\"active\":true")
                || serialized.contains("\"active\": true")
            {
                is_premium = true;
                plan_label = "Premium".to_string();
            } else if serialized.contains("\"active\":false")
                || serialized.contains("\"active\": false")
            {
                explicit_inactive = true;
            }
        }
        if !is_premium && !explicit_inactive && self.amp_get("/me/library/songs?limit=1").await.is_ok() {
            // If library endpoint succeeds with Apple Music Cloud Library access, subscription is active
            is_premium = true;
            plan_label = "Premium".to_string();
        }

        let acc = UserAccount {
            name: "Apple Music".to_string(),
            handle: Some(format!("Apple Music • {plan_label}")),
            avatar_url: None,
            is_premium,
            plan_label: plan_label.clone(),
        };

        {
            let mut guard = self.session.write().await;
            guard.storefront = storefront;
            guard.account = Some(acc);
            guard.updated_at = now_secs();
            let _ = save_apple_session(&guard);
        }

        Ok(AccountSession {
            provider: ProviderKind::AppleMusic,
            user_id: "apple_user".to_string(),
            display_name: "Apple Music".to_string(),
            avatar_url: None,
            is_premium,
            plan_label,
        })
    }

    pub async fn get_library_data(&self) -> Result<LibraryData, String> {
        let mut playlists = Vec::new();
        if let Ok(val) = self.amp_get("/me/library/playlists?limit=50").await {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    if let Some(m) = parse_apple_playlist_item(item) {
                        playlists.push(m);
                    }
                }
            }
        }

        let mut liked_albums = Vec::new();
        if let Ok(val) = self.amp_get("/me/library/albums?limit=50").await {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    if let Some(m) = parse_apple_album_item(item) {
                        liked_albums.push(m);
                    }
                }
            }
        }

        let mut history = Vec::new();
        if let Ok(val) = self.amp_get("/me/recent/played/tracks?limit=30").await {
            if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                for item in arr {
                    if let Some(tr) = parse_apple_track(item) {
                        history.push(tr);
                    }
                }
            }
        }

        self.cache_tracks(&history).await;

        Ok(LibraryData {
            playlists,
            liked_albums,
            artists: Vec::new(),
            history,
            editable_playlist_ids: Vec::new(),
        })
    }

    pub async fn get_playlist(&self, id: &str) -> Result<Playlist, String> {
        if id == "VLLM" || id == "apple-library-songs" {
            let tracks = self.get_liked_tracks().await?;
            return Ok(Playlist {
                id: "VLLM".to_string(),
                title: "Canciones en biblioteca".to_string(),
                author: Some("Apple Music".to_string()),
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
            let val = self.amp_get("/me/recent/played/tracks?limit=30").await?;
            let tracks: Vec<Track> = val
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| arr.iter().filter_map(parse_apple_track).collect())
                .unwrap_or_default();
            return Ok(Playlist {
                id: "FEmusic_history".to_string(),
                title: "Escuchados recientemente".to_string(),
                author: Some("Apple Music".to_string()),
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

        let (_, _, sf) = self.ensure_dev_token().await?;
        let is_library_pl = id.starts_with("p.");
        let path = if is_library_pl {
            format!("/me/library/playlists/{id}?include=tracks")
        } else {
            format!("/catalog/{sf}/playlists/{id}?include=tracks")
        };

        let val = self.amp_get(&path).await?;
        let root = val
            .get("data")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .ok_or_else(|| "Playlist no encontrada en Apple Music".to_string())?;
        let attrs = root.get("attributes").unwrap_or(&Value::Null);
        let title = attrs
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Playlist")
            .to_string();
        let thumbnail_url = format_apple_artwork(attrs.get("artwork"), 544);

        let mut tracks: Vec<Track> = root
            .get("relationships")
            .and_then(|r| r.get("tracks"))
            .and_then(|t| t.get("data"))
            .and_then(|d| d.as_array())
            .map(|arr| arr.iter().filter_map(parse_apple_track).collect())
            .unwrap_or_default();

        if tracks.is_empty() && is_library_pl {
            if let Ok(tr_val) = self.amp_get(&format!("/me/library/playlists/{id}/tracks?limit=100")).await {
                if let Some(arr) = tr_val.get("data").and_then(|d| d.as_array()) {
                    tracks = arr.iter().filter_map(parse_apple_track).collect();
                }
            }
        }
        self.cache_tracks(&tracks).await;

        Ok(Playlist {
            id: id.to_string(),
            title,
            author: attrs
                .get("curatorName")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| Some("Apple Music".to_string())),
            description: attrs
                .get("description")
                .and_then(|d| d.get("standard"))
                .and_then(|s| s.as_str())
                .map(|s| s.to_string()),
            thumbnail_url,
            track_count: Some(tracks.len()),
            duration_text: None,
            tracks,
            continuation: None,
        })
    }

    pub async fn get_album(&self, id: &str) -> Result<Album, String> {
        let (_, _, sf) = self.ensure_dev_token().await?;
        let path = if id.starts_with("l.") {
            format!("/me/library/albums/{id}?include=tracks")
        } else {
            format!("/catalog/{sf}/albums/{id}?include=tracks")
        };
        let val = self.amp_get(&path).await?;
        let root = val
            .get("data")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .ok_or_else(|| "Álbum no encontrado".to_string())?;
        let attrs = root.get("attributes").unwrap_or(&Value::Null);
        let title = attrs
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Álbum")
            .to_string();
        let artist_name = attrs
            .get("artistName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let thumbnail_url = format_apple_artwork(attrs.get("artwork"), 544);
        let tracks: Vec<Track> = root
            .get("relationships")
            .and_then(|r| r.get("tracks"))
            .and_then(|t| t.get("data"))
            .and_then(|d| d.as_array())
            .map(|arr| arr.iter().filter_map(parse_apple_track).collect())
            .unwrap_or_default();

        Ok(Album {
            id: id.to_string(),
            title,
            artists: vec![ArtistRef {
                id: None,
                name: artist_name,
            }],
            year: attrs
                .get("releaseDate")
                .and_then(|v| v.as_str())
                .and_then(|s| s.get(..4))
                .map(|s| s.to_string()),
            thumbnail_url,
            track_count: Some(tracks.len()),
            duration_text: None,
            description: None,
            audio_playlist_id: Some(id.to_string()),
            tracks,
        })
    }

    pub async fn get_artist(&self, id: &str) -> Result<ArtistProfile, String> {
        let (_, _, sf) = self.ensure_dev_token().await?;
        let val = self
            .amp_get(&format!("/catalog/{sf}/artists/{id}?views=top-songs,full-albums,singles"))
            .await?;
        let root = val
            .get("data")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .ok_or_else(|| "Artista no encontrado".to_string())?;
        let attrs = root.get("attributes").unwrap_or(&Value::Null);
        let name = attrs
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Artista")
            .to_string();
        let thumbnail_url = format_apple_artwork(attrs.get("artwork"), 800);
        let views = root.get("views").unwrap_or(&Value::Null);

        let top_songs = views
            .get("top-songs")
            .and_then(|v| v.get("data"))
            .and_then(|d| d.as_array())
            .map(|arr| arr.iter().filter_map(parse_apple_track).collect())
            .unwrap_or_default();
        let albums = views
            .get("full-albums")
            .and_then(|v| v.get("data"))
            .and_then(|d| d.as_array())
            .map(|arr| arr.iter().filter_map(parse_apple_album_item).collect())
            .unwrap_or_default();
        let singles = views
            .get("singles")
            .and_then(|v| v.get("data"))
            .and_then(|d| d.as_array())
            .map(|arr| arr.iter().filter_map(parse_apple_album_item).collect())
            .unwrap_or_default();

        Ok(ArtistProfile {
            id: id.to_string(),
            name,
            description: None,
            thumbnail_url,
            subscribers: None,
            shuffle_playlist_id: None,
            radio_playlist_id: None,
            top_songs,
            songs_browse_id: None,
            albums,
            singles,
            related_artists: Vec::new(),
        })
    }

    pub async fn get_track_info(&self, id: &str) -> Result<Track, String> {
        if let Some(cached) = self.track_cache.read().await.get(id).cloned() {
            if cached.isrc.is_some() {
                return Ok(cached);
            }
            if !id.starts_with("i.") {
                return Ok(cached);
            }
        }

        let (_, _, sf) = self.ensure_dev_token().await?;
        let path = if id.starts_with("i.") {
            format!("/me/library/songs/{id}?include=catalog")
        } else {
            format!("/catalog/{sf}/songs/{id}")
        };
        let val = self.amp_get(&path).await?;
        let mut track = val
            .get("data")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .and_then(parse_apple_track)
            .ok_or_else(|| format!("No se encontró información de pista Apple {id}"))?;

        if track.isrc.is_none() && !track.provider_uri.trim().is_empty() && !track.provider_uri.starts_with("i.") {
            let cat_id = track.provider_uri.clone();
            if let Ok(cat_val) = self.amp_get(&format!("/catalog/{sf}/songs/{cat_id}")).await {
                if let Some(cat_tr) = cat_val
                    .get("data")
                    .and_then(|d| d.as_array())
                    .and_then(|a| a.first())
                    .and_then(parse_apple_track)
                {
                    track.isrc = cat_tr.isrc;
                    if track.duration_seconds.is_none() {
                        track.duration_seconds = cat_tr.duration_seconds;
                        track.duration_text = cat_tr.duration_text;
                    }
                }
            }
        }

        self.cache_tracks(std::slice::from_ref(&track)).await;
        Ok(track)
    }
}

impl MusicProvider for AppleMusicProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::AppleMusic
    }

    fn check_account(&self) -> BoxFuture<'_, Result<AccountSession, String>> {
        Box::pin(async move { self.fetch_account().await })
    }

    fn get_home(&self) -> BoxFuture<'_, Result<Vec<HomeSection>, String>> {
        Box::pin(async move {
            let (_, _, sf) = self.ensure_dev_token().await?;
            let mut sections = Vec::new();

            if let Ok(rec) = self.amp_get("/me/recent/played/tracks?limit=12").await {
                let items: Vec<MediaItem> = rec
                    .get("data")
                    .and_then(|d| d.as_array())
                    .map(|arr| arr.iter().filter_map(parse_apple_track_as_media).collect())
                    .unwrap_or_default();
                if !items.is_empty() {
                    sections.push(HomeSection {
                        title: "Escuchados recientemente".to_string(),
                        strapline: Some("Apple Music".to_string()),
                        items,
                        is_quick_picks: true,
                    });
                }
            }

            if let Ok(charts) = self
                .amp_get(&format!("/catalog/{sf}/charts?types=songs,albums,playlists&limit=12"))
                .await
            {
                if let Some(songs) = charts
                    .get("results")
                    .and_then(|r| r.get("songs"))
                    .and_then(|s| s.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.get("data"))
                    .and_then(|d| d.as_array())
                {
                    let items: Vec<MediaItem> =
                        songs.iter().filter_map(parse_apple_track_as_media).collect();
                    if !items.is_empty() {
                        sections.push(HomeSection {
                            title: "Éxitos del momento".to_string(),
                            strapline: Some("Top Charts".to_string()),
                            items,
                            is_quick_picks: false,
                        });
                    }
                }
                if let Some(pls) = charts
                    .get("results")
                    .and_then(|r| r.get("playlists"))
                    .and_then(|s| s.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.get("data"))
                    .and_then(|d| d.as_array())
                {
                    let items: Vec<MediaItem> =
                        pls.iter().filter_map(parse_apple_playlist_item).collect();
                    if !items.is_empty() {
                        sections.push(HomeSection {
                            title: "Playlists destacadas".to_string(),
                            strapline: None,
                            items,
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
            let Ok(val) = self.amp_get("/me/library/songs?limit=100").await else {
                return Ok(Vec::new());
            };
            let tracks: Vec<Track> = val
                .get("data")
                .and_then(|d| d.as_array())
                .map(|arr| arr.iter().filter_map(parse_apple_track).collect())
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
            let (_, _, sf) = self.ensure_dev_token().await?;
            let encoded = url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>();
            let val = self
                .amp_get(&format!(
                    "/catalog/{sf}/search?term={encoded}&types=songs,albums,artists,playlists&limit=12"
                ))
                .await?;
            let res = val.get("results").unwrap_or(&Value::Null);

            let tracks: Vec<Track> = res
                .get("songs")
                .and_then(|s| s.get("data"))
                .and_then(|d| d.as_array())
                .map(|arr| arr.iter().filter_map(parse_apple_track).collect())
                .unwrap_or_default();
            let albums: Vec<MediaItem> = res
                .get("albums")
                .and_then(|s| s.get("data"))
                .and_then(|d| d.as_array())
                .map(|arr| arr.iter().filter_map(parse_apple_album_item).collect())
                .unwrap_or_default();
            let artists: Vec<MediaItem> = res
                .get("artists")
                .and_then(|s| s.get("data"))
                .and_then(|d| d.as_array())
                .map(|arr| arr.iter().filter_map(parse_apple_artist_item).collect())
                .unwrap_or_default();
            let playlists: Vec<MediaItem> = res
                .get("playlists")
                .and_then(|s| s.get("data"))
                .and_then(|d| d.as_array())
                .map(|arr| arr.iter().filter_map(parse_apple_playlist_item).collect())
                .unwrap_or_default();

            let top_result = tracks
                .first()
                .map(|t| MediaItem {
                    id: t.id.clone(),
                    title: t.title.clone(),
                    subtitle: t.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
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

pub async fn start_apple_login(app: AppHandle, provider: AppleMusicProvider) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(APPLE_LOGIN_WINDOW) {
        let _ = existing.set_focus();
        return Ok(());
    }

    let dev_token = AppleMusicProvider::fetch_developer_token(&provider.http).await?;
    {
        let mut guard = provider.session.write().await;
        guard.developer_token = dev_token.clone();
    }

    let login_url = Url::parse("https://music.apple.com/us/login")
        .map_err(|e| format!("Invalid Apple login URL: {e}"))?;

    let completed = Arc::new(AtomicBool::new(false));
    let done_close = Arc::clone(&completed);

    let data_dir = crate::config::apple_webview_dir()?;
    let _ = std::fs::remove_dir_all(&data_dir);
    let _ = std::fs::create_dir_all(&data_dir);

    let win = WebviewWindowBuilder::new(&app, APPLE_LOGIN_WINDOW, WebviewUrl::External(login_url))
        .title("Conectar Apple Music — Sonora")
        .inner_size(540.0, 740.0)
        .center()
        .resizable(true)
        .data_directory(data_dir)
        .build()
        .map_err(|e| format!("Failed opening Apple Music login window: {e}"))?;

    let _ = win.clear_all_browsing_data();

    let app_close = app.clone();
    win.on_window_event(move |ev| {
        if let tauri::WindowEvent::Destroyed = ev {
            if !done_close.swap(true, Ordering::SeqCst) {
                let _ = app_close.emit("auth:login-cancelled", ());
            }
        }
    });

    let app_poll = app.clone();
    let done_poll = Arc::clone(&completed);

    tauri::async_runtime::spawn(async move {
        // Wait briefly for clear_all_browsing_data to settle before polling cookies
        tokio::time::sleep(Duration::from_millis(750)).await;
        while !done_poll.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(550)).await;
            if done_poll.load(Ordering::SeqCst) {
                break;
            }
            let Some(login_win) = app_poll.get_webview_window(APPLE_LOGIN_WINDOW) else {
                break;
            };

            let win_clone = login_win.clone();
            let (tx, rx) = tokio::sync::oneshot::channel::<Option<String>>();
            if app_poll
                .run_on_main_thread(move || {
                    let tok = extract_media_user_token(&win_clone);
                    let _ = tx.send(tok);
                })
                .is_err()
            {
                break;
            }

            if let Ok(Some(media_token)) = rx.await {
                let fallback_acc = UserAccount {
                    name: "Cuenta de Apple Music".to_string(),
                    handle: Some("Apple Music • Conectada".to_string()),
                    avatar_url: None,
                    is_premium: false,
                    plan_label: "Conectada".to_string(),
                };
                let data = AppleSessionData {
                    media_user_token: media_token,
                    developer_token: dev_token.clone(),
                    storefront: "us".to_string(),
                    account: Some(fallback_acc.clone()),
                    updated_at: now_secs(),
                };
                *provider.session.write().await = data.clone();
                let _ = save_apple_session(&data);

                let acc_session = match provider.fetch_account().await {
                    Ok(acc) => acc,
                    Err(e) => {
                        eprintln!("Apple Music subscription check warning: {e}");
                        AccountSession {
                            provider: ProviderKind::AppleMusic,
                            user_id: "apple_user".to_string(),
                            display_name: fallback_acc.name.clone(),
                            avatar_url: None,
                            is_premium: false,
                            plan_label: fallback_acc.plan_label.clone(),
                        }
                    }
                };

                if done_poll
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    let auth_acc = UserAccount {
                        name: acc_session.display_name.clone(),
                        handle: Some(format!("Apple Music • {}", acc_session.plan_label)),
                        avatar_url: acc_session.avatar_url.clone(),
                        is_premium: acc_session.is_premium,
                        plan_label: acc_session.plan_label.clone(),
                    };
                    let _ = app_poll.emit("provider:auth_changed", acc_session);
                    let _ = app_poll.emit(
                        "auth:changed",
                        crate::models::AuthStatus {
                            authenticated: true,
                            account: Some(auth_acc),
                        },
                    );
                    let _ = login_win.destroy();
                    break;
                }
            }
        }
    });

    Ok(())
}

fn extract_media_user_token(win: &WebviewWindow) -> Option<String> {
    if let Ok(url) = Url::parse("https://music.apple.com/") {
        if let Ok(cookies) = win.cookies_for_url(url) {
            for c in cookies {
                let name = c.name();
                if name == "media-user-token" && !c.value().trim().is_empty() {
                    return Some(c.value().to_string());
                }
            }
        }
    }
    if let Ok(all) = win.cookies() {
        for c in all {
            if c.domain().unwrap_or("").contains("apple.com")
                && c.name() == "media-user-token"
                && !c.value().trim().is_empty()
            {
                return Some(c.value().to_string());
            }
        }
    }
    None
}

fn format_apple_artwork(val: Option<&Value>, size: u32) -> String {
    let Some(raw) = val.and_then(|v| v.get("url")).and_then(|u| u.as_str()) else {
        return String::new();
    };
    raw.replace("{w}", &size.to_string())
        .replace("{h}", &size.to_string())
}

fn parse_apple_track(v: &Value) -> Option<Track> {
    let id = v.get("id").and_then(|i| i.as_str())?.to_string();
    let attrs = v.get("attributes")?;
    let title = attrs.get("name").and_then(|n| n.as_str())?.to_string();
    let artist_name = attrs
        .get("artistName")
        .and_then(|n| n.as_str())
        .unwrap_or("Apple Music")
        .to_string();
    let album_name = attrs
        .get("albumName")
        .and_then(|n| n.as_str())
        .map(|s| AlbumRef {
            id: None,
            name: s.to_string(),
        });
    let dur_ms = attrs.get("durationInMillis").and_then(|d| d.as_u64());
    let duration_seconds = dur_ms.map(|ms| ms / 1000);
    let duration_text = duration_seconds.map(|s| format!("{}:{:02}", s / 60, s % 60));
    let isrc = attrs
        .get("isrc")
        .and_then(|i| i.as_str())
        .map(|s| s.to_string());
    let catalog_id = attrs
        .get("playParams")
        .and_then(|p| p.get("catalogId").or_else(|| p.get("id")))
        .and_then(|c| c.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| id.clone());

    Some(Track {
        id: id.clone(),
        title,
        artists: vec![ArtistRef {
            id: None,
            name: artist_name,
        }],
        album: album_name,
        duration_seconds,
        duration_text,
        thumbnail_url: format_apple_artwork(attrs.get("artwork"), 544),
        like_status: None,
        set_video_id: None,
        playlist_id: None,
        is_explicit: attrs
            .get("contentRating")
            .and_then(|c| c.as_str())
            .is_some_and(|r| r == "explicit"),
        provider: ProviderKind::AppleMusic,
        provider_uri: catalog_id,
        isrc,
        quality_badge: None,
    })
}

fn parse_apple_track_as_media(v: &Value) -> Option<MediaItem> {
    let tr = parse_apple_track(v)?;
    let subtitle = tr
        .artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Some(MediaItem {
        id: tr.id.clone(),
        title: tr.title,
        subtitle,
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

fn parse_apple_playlist_item(v: &Value) -> Option<MediaItem> {
    let id = v.get("id").and_then(|i| i.as_str())?.to_string();
    let attrs = v.get("attributes")?;
    let title = attrs.get("name").and_then(|n| n.as_str())?.to_string();
    let subtitle = attrs
        .get("curatorName")
        .and_then(|n| n.as_str())
        .unwrap_or("Playlist")
        .to_string();
    Some(MediaItem {
        id: id.clone(),
        title,
        subtitle,
        thumbnail_url: format_apple_artwork(attrs.get("artwork"), 544),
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

fn parse_apple_album_item(v: &Value) -> Option<MediaItem> {
    let id = v.get("id").and_then(|i| i.as_str())?.to_string();
    let attrs = v.get("attributes")?;
    let title = attrs.get("name").and_then(|n| n.as_str())?.to_string();
    let artist = attrs
        .get("artistName")
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .to_string();
    Some(MediaItem {
        id: id.clone(),
        title,
        subtitle: artist.clone(),
        thumbnail_url: format_apple_artwork(attrs.get("artwork"), 544),
        item_type: "album".to_string(),
        video_id: None,
        browse_id: Some(id),
        playlist_id: None,
        artists: vec![ArtistRef {
            id: None,
            name: artist,
        }],
        album: None,
        duration_seconds: None,
        duration_text: None,
    })
}

fn parse_apple_artist_item(v: &Value) -> Option<MediaItem> {
    let id = v.get("id").and_then(|i| i.as_str())?.to_string();
    let attrs = v.get("attributes")?;
    let title = attrs.get("name").and_then(|n| n.as_str())?.to_string();
    Some(MediaItem {
        id: id.clone(),
        title,
        subtitle: "Artista".to_string(),
        thumbnail_url: format_apple_artwork(attrs.get("artwork"), 544),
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

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
