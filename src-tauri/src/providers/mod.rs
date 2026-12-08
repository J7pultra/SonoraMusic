pub mod apple;
pub mod soundcloud;
pub mod spotify;
pub mod youtube;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::models::{HomeSection, Playlist, SearchResults, Track};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    #[default]
    #[serde(alias = "youtube", alias = "youtube_music", alias = "youTubeMusic")]
    YouTubeMusic,
    #[serde(alias = "spotify")]
    Spotify,
    #[serde(alias = "apple", alias = "apple_music", alias = "appleMusic")]
    AppleMusic,
    #[serde(rename = "soundcloud", alias = "soundCloud", alias = "sound_cloud")]
    SoundCloud,
}

impl ProviderKind {
    pub fn as_theme_key(self) -> &'static str {
        match self {
            ProviderKind::YouTubeMusic => "youtube",
            ProviderKind::Spotify => "spotify",
            ProviderKind::AppleMusic => "apple",
            ProviderKind::SoundCloud => "soundcloud",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "spotify" => ProviderKind::Spotify,
            "apple" | "applemusic" | "apple_music" => ProviderKind::AppleMusic,
            "soundcloud" | "sound_cloud" => ProviderKind::SoundCloud,
            _ => ProviderKind::YouTubeMusic,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ProviderKind::YouTubeMusic => "YouTube Music",
            ProviderKind::Spotify => "Spotify",
            ProviderKind::AppleMusic => "Apple Music",
            ProviderKind::SoundCloud => "SoundCloud",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSession {
    pub provider: ProviderKind,
    pub user_id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub is_premium: bool,
    pub plan_label: String,
}

pub trait MusicProvider: Send + Sync {
    fn kind(&self) -> ProviderKind;
    fn check_account(&self) -> BoxFuture<'_, Result<AccountSession, String>>;
    fn get_home(&self) -> BoxFuture<'_, Result<Vec<HomeSection>, String>>;
    fn get_user_playlists(&self) -> BoxFuture<'_, Result<Vec<Playlist>, String>>;
    fn get_liked_tracks(&self) -> BoxFuture<'_, Result<Vec<Track>, String>>;
    fn get_playlist_tracks(&self, id: &str) -> BoxFuture<'_, Result<Vec<Track>, String>>;
    fn search(&self, query: &str) -> BoxFuture<'_, Result<SearchResults, String>>;
}
