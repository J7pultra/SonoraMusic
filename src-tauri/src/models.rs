use serde::{Deserialize, Serialize};

use crate::providers::ProviderKind;

pub const DEFAULT_DISCORD_CLIENT_ID: &str = "1177081335727267940";
pub const FALLBACK_DISCORD_CLIENT_ID: &str = "463151177836658699";
pub const SECONDARY_FALLBACK_DISCORD_CLIENT_ID: &str = "495666957501071390";
pub const LEGACY_DISCORD_CLIENT_IDS: &[&str] = &[
    "1314820912345678901",
    "886578863147192350",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArtistRef {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AlbumRef {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_seconds: Option<u64>,
    pub duration_text: Option<String>,
    pub thumbnail_url: String,
    pub like_status: Option<String>,
    pub set_video_id: Option<String>,
    pub playlist_id: Option<String>,
    pub is_explicit: bool,
    pub provider: ProviderKind,
    pub provider_uri: String,
    pub isrc: Option<String>,
    pub quality_badge: Option<String>,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            artists: Vec::new(),
            album: None,
            duration_seconds: None,
            duration_text: None,
            thumbnail_url: String::new(),
            like_status: None,
            set_video_id: None,
            playlist_id: None,
            is_explicit: false,
            provider: ProviderKind::YouTubeMusic,
            provider_uri: String::new(),
            isrc: None,
            quality_badge: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail_url: String,
    /// One of: "track", "album", "playlist", "artist"
    pub item_type: String,
    pub video_id: Option<String>,
    pub browse_id: Option<String>,
    pub playlist_id: Option<String>,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub duration_seconds: Option<u64>,
    pub duration_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<String>,
    pub thumbnail_url: String,
    pub track_count: Option<usize>,
    pub duration_text: Option<String>,
    pub description: Option<String>,
    pub audio_playlist_id: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub thumbnail_url: String,
    pub track_count: Option<usize>,
    pub duration_text: Option<String>,
    pub tracks: Vec<Track>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistProfile {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub thumbnail_url: String,
    pub subscribers: Option<String>,
    pub shuffle_playlist_id: Option<String>,
    pub radio_playlist_id: Option<String>,
    pub top_songs: Vec<Track>,
    pub songs_browse_id: Option<String>,
    pub albums: Vec<MediaItem>,
    pub singles: Vec<MediaItem>,
    pub related_artists: Vec<MediaItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chip {
    pub title: String,
    pub params: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeSection {
    pub title: String,
    pub strapline: Option<String>,
    pub items: Vec<MediaItem>,
    pub is_quick_picks: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeFeed {
    pub sections: Vec<HomeSection>,
    pub continuation: Option<String>,
    pub chips: Vec<Chip>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub top_result: Option<MediaItem>,
    pub tracks: Vec<Track>,
    pub albums: Vec<MediaItem>,
    pub artists: Vec<MediaItem>,
    pub playlists: Vec<MediaItem>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSuggestion {
    pub text: String,
    pub is_query: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub time_ms: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsData {
    pub lines: Vec<LyricLine>,
    pub synced: bool,
    pub source: String,
    pub plain_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct UserAccount {
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
    pub is_premium: bool,
    pub plan_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub authenticated: bool,
    pub account: Option<UserAccount>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct LibraryData {
    pub playlists: Vec<MediaItem>,
    pub liked_albums: Vec<MediaItem>,
    pub artists: Vec<MediaItem>,
    pub history: Vec<Track>,
    pub editable_playlist_ids: Vec<String>,
}

impl Default for LibraryData {
    fn default() -> Self {
        Self {
            playlists: Vec::new(),
            liked_albums: Vec::new(),
            artists: Vec::new(),
            history: Vec::new(),
            editable_playlist_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AudioQuality {
    #[default]
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AppConfig {
    pub audio_quality: AudioQuality,
    pub cache_max_mb: u64,
    pub discord_enabled: bool,
    pub discord_client_id: String,
    pub start_minimized: bool,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub global_shortcut: String,
    pub volume: f64,
    pub equalizer_enabled: bool,
    pub equalizer_gains: [f32; 10],
    pub normalization_enabled: bool,
    pub mix_mode: String,
    pub mix_duration_seconds: u32,
    pub offline_mode_enabled: bool,
    pub dynamic_island_mode: String,
    pub dynamic_island_pinned: bool,
    pub active_provider: String,
    pub theme_preference: String,
    pub spotify_client_id: String,
    pub performance_mode: String,
    pub sync_playback_history: bool,
    pub schema_version: u8,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            audio_quality: AudioQuality::High,
            cache_max_mb: 500,
            discord_enabled: true,
            discord_client_id: DEFAULT_DISCORD_CLIENT_ID.to_string(),
            start_minimized: false,
            minimize_to_tray: false,
            close_to_tray: false,
            global_shortcut: "Ctrl+Shift+K".to_string(),
            volume: 0.85,
            equalizer_enabled: false,
            equalizer_gains: [0.0; 10],
            normalization_enabled: false,
            mix_mode: "dj".to_string(),
            mix_duration_seconds: 8,
            offline_mode_enabled: false,
            dynamic_island_mode: "on_background".to_string(),
            dynamic_island_pinned: false,
            active_provider: "youtube".to_string(),
            theme_preference: "auto".to_string(),
            spotify_client_id: String::new(),
            performance_mode: "auto".to_string(),
            sync_playback_history: true,
            schema_version: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct PersistedQueue {
    pub tracks: Vec<Track>,
    pub current_index: Option<usize>,
    pub position_seconds: f64,
    pub shuffle: bool,
    pub repeat: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    pub total_bytes: u64,
    pub file_count: usize,
    pub max_bytes: u64,
}
