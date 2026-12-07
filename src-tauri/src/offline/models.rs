use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct OfflineTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_sec: Option<u64>,
    pub audio_filename: String,
    pub mime_type: String,
    pub file_size_bytes: u64,
    pub bitrate_kbps: u64,
    pub quality_badge: String,
    pub has_cover: bool,
    pub has_lyrics: bool,
    pub downloaded_at: u64,
    pub playlist_ids: Vec<String>,
    pub saved_individually: bool,
}

impl Default for OfflineTrack {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_sec: None,
            audio_filename: String::new(),
            mime_type: "audio/mp4".to_string(),
            file_size_bytes: 0,
            bitrate_kbps: 0,
            quality_badge: String::new(),
            has_cover: false,
            has_lyrics: false,
            downloaded_at: 0,
            playlist_ids: Vec::new(),
            saved_individually: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct OfflinePlaylist {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub cover_filename: Option<String>,
    pub track_ids: Vec<String>,
    pub downloaded_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct OfflineIndex {
    pub tracks: HashMap<String, OfflineTrack>,
    pub playlists: HashMap<String, OfflinePlaylist>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePlaylistInput {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineLibraryResponse {
    pub tracks: Vec<OfflineTrack>,
    pub playlists: Vec<OfflinePlaylist>,
    pub total_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgressEvent {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub percent: f64,
    pub bytes_downloaded: u64,
    pub total_bytes: u64,
    /// "queued" | "downloading" | "paused" | "completed" | "error" | "cancelled"
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadQueueState {
    pub is_paused: bool,
    pub active_video_id: Option<String>,
    pub queued_video_ids: Vec<String>,
    pub queue_count: usize,
    pub progress: HashMap<String, DownloadProgressEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineErrorEvent {
    pub video_id: String,
    pub message: String,
    pub rate_limited: bool,
}
