use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::RwLock;

use crate::auth::sapisid::unix_timestamp_secs;
use crate::config::{atomic_write_json, offline_dir, read_json_or_default};
use crate::models::LyricsData;
use crate::offline::models::{
    OfflineIndex, OfflineLibraryResponse, OfflinePlaylist, OfflinePlaylistInput, OfflineTrack,
};

#[derive(Clone)]
pub struct OfflineStore {
    root: PathBuf,
    audio_dir: PathBuf,
    covers_dir: PathBuf,
    lyrics_dir: PathBuf,
    index_path: PathBuf,
    index: Arc<RwLock<OfflineIndex>>,
    io_lock: Arc<tokio::sync::Mutex<()>>,
}

impl OfflineStore {
    pub fn new() -> Result<Self, String> {
        let root = offline_dir()?;
        Self::from_root(root)
    }

    pub fn from_root(root: PathBuf) -> Result<Self, String> {
        let audio_dir = root.join("audio");
        let covers_dir = root.join("covers");
        let lyrics_dir = root.join("lyrics");
        fs::create_dir_all(&audio_dir)
            .map_err(|e| format!("Failed creating offline audio dir: {e}"))?;
        fs::create_dir_all(&covers_dir)
            .map_err(|e| format!("Failed creating offline covers dir: {e}"))?;
        fs::create_dir_all(&lyrics_dir)
            .map_err(|e| format!("Failed creating offline lyrics dir: {e}"))?;

        let index_path = root.join("index.json");
        let mut loaded: OfflineIndex = read_json_or_default(&index_path);

        // Clean any stale tracks whose physical audio file vanished
        loaded
            .tracks
            .retain(|_, tr| audio_dir.join(&tr.audio_filename).exists());

        Ok(Self {
            root,
            audio_dir,
            covers_dir,
            lyrics_dir,
            index_path,
            index: Arc::new(RwLock::new(loaded)),
            io_lock: Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub fn audio_file_path(&self, filename: &str) -> PathBuf {
        self.audio_dir.join(filename)
    }

    pub fn part_file_path(&self, video_id: &str) -> PathBuf {
        self.audio_dir.join(format!("{}.part", sanitize_id(video_id)))
    }

    pub fn cover_file_path(&self, video_id: &str) -> PathBuf {
        self.covers_dir
            .join(format!("{}.jpg", sanitize_id(video_id)))
    }

    pub fn lyrics_file_path(&self, video_id: &str) -> PathBuf {
        self.lyrics_dir
            .join(format!("{}.json", sanitize_id(video_id)))
    }

    pub fn playlist_cover_path(&self, playlist_id: &str) -> PathBuf {
        self.covers_dir
            .join(format!("pl_{}.jpg", sanitize_id(playlist_id)))
    }

    pub async fn get_audio_for_stream(&self, video_id: &str) -> Option<(PathBuf, String, u64)> {
        let guard = self.index.read().await;
        let track = guard.tracks.get(video_id)?;
        let path = self.audio_file_path(&track.audio_filename);
        let size = fs::metadata(&path).ok()?.len();
        if size == 0 {
            return None;
        }
        Some((path, track.mime_type.clone(), size))
    }

    pub async fn has_track(&self, video_id: &str) -> bool {
        let guard = self.index.read().await;
        if let Some(tr) = guard.tracks.get(video_id) {
            return self.audio_file_path(&tr.audio_filename).exists();
        }
        false
    }

    pub async fn get_offline_lyrics(&self, video_id: &str) -> Option<LyricsData> {
        let path = self.lyrics_file_path(video_id);
        if !path.exists() {
            return None;
        }
        let bytes = fs::read(&path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn save_offline_lyrics(&self, video_id: &str, lyrics: &LyricsData) -> Result<(), String> {
        let path = self.lyrics_file_path(video_id);
        atomic_write_json(&path, lyrics)
    }

    pub async fn upsert_track(
        &self,
        mut track: OfflineTrack,
        playlist_id: Option<&str>,
        saved_individually: bool,
    ) -> Result<(), String> {
        let _io = self.io_lock.lock().await;
        let mut guard = self.index.write().await;

        if let Some(existing) = guard.tracks.get(&track.id) {
            for pid in &existing.playlist_ids {
                if !track.playlist_ids.contains(pid) {
                    track.playlist_ids.push(pid.clone());
                }
            }
            if existing.saved_individually {
                track.saved_individually = true;
            }
        }
        if saved_individually {
            track.saved_individually = true;
        }
        if let Some(pid) = playlist_id {
            if !track.playlist_ids.iter().any(|p| p == pid) {
                track.playlist_ids.push(pid.to_string());
            }
        }

        guard.tracks.insert(track.id.clone(), track);
        atomic_write_json(&self.index_path, &*guard)
    }

    pub async fn associate_existing_track_with_playlist(
        &self,
        video_id: &str,
        playlist_id: Option<&str>,
        saved_individually: bool,
    ) -> Result<(), String> {
        let _io = self.io_lock.lock().await;
        let mut guard = self.index.write().await;
        if let Some(tr) = guard.tracks.get_mut(video_id) {
            if saved_individually {
                tr.saved_individually = true;
            }
            if let Some(pid) = playlist_id {
                if !tr.playlist_ids.iter().any(|p| p == pid) {
                    tr.playlist_ids.push(pid.to_string());
                }
            }
            atomic_write_json(&self.index_path, &*guard)?;
        }
        Ok(())
    }

    pub async fn upsert_playlist(
        &self,
        input: &OfflinePlaylistInput,
        track_ids: Vec<String>,
        cover_filename: Option<String>,
    ) -> Result<(), String> {
        let _io = self.io_lock.lock().await;
        let mut guard = self.index.write().await;
        let existing_cover = guard
            .playlists
            .get(&input.id)
            .and_then(|p| p.cover_filename.clone());

        let pl = OfflinePlaylist {
            id: input.id.clone(),
            title: input.title.clone(),
            subtitle: input.subtitle.clone(),
            cover_filename: cover_filename.or(existing_cover),
            track_ids,
            downloaded_at: unix_timestamp_secs(),
        };
        guard.playlists.insert(input.id.clone(), pl);
        atomic_write_json(&self.index_path, &*guard)
    }

    pub async fn delete_track(&self, video_id: &str) -> Result<(), String> {
        let _io = self.io_lock.lock().await;
        let mut guard = self.index.write().await;
        if let Some(removed) = guard.tracks.remove(video_id) {
            self.remove_track_files(&removed);
        }
        for pl in guard.playlists.values_mut() {
            pl.track_ids.retain(|id| id != video_id);
        }
        atomic_write_json(&self.index_path, &*guard)
    }

    pub async fn delete_playlist(
        &self,
        playlist_id: &str,
        delete_tracks: bool,
    ) -> Result<(), String> {
        let _io = self.io_lock.lock().await;
        let mut guard = self.index.write().await;
        guard.playlists.remove(playlist_id);

        let mut to_remove: Vec<String> = Vec::new();
        for (vid, tr) in guard.tracks.iter_mut() {
            tr.playlist_ids.retain(|pid| pid != playlist_id);
            if delete_tracks && tr.playlist_ids.is_empty() && !tr.saved_individually {
                to_remove.push(vid.clone());
            }
        }

        for vid in to_remove {
            if let Some(removed) = guard.tracks.remove(&vid) {
                self.remove_track_files(&removed);
            }
        }

        let pl_cover = self.playlist_cover_path(playlist_id);
        if pl_cover.exists() {
            let _ = fs::remove_file(pl_cover);
        }

        atomic_write_json(&self.index_path, &*guard)
    }

    pub async fn clear_all(&self) -> Result<(), String> {
        let _io = self.io_lock.lock().await;
        let mut guard = self.index.write().await;
        *guard = OfflineIndex::default();

        for dir in [&self.audio_dir, &self.covers_dir, &self.lyrics_dir] {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }

        atomic_write_json(&self.index_path, &*guard)
    }

    pub async fn get_library(&self) -> OfflineLibraryResponse {
        let guard = self.index.read().await;
        let mut tracks: Vec<OfflineTrack> = guard.tracks.values().cloned().collect();
        tracks.sort_by_key(|t| std::cmp::Reverse(t.downloaded_at));

        let mut playlists: Vec<OfflinePlaylist> = guard.playlists.values().cloned().collect();
        playlists.sort_by_key(|p| std::cmp::Reverse(p.downloaded_at));

        let total_size_bytes = self.compute_disk_usage(&guard);

        OfflineLibraryResponse {
            tracks,
            playlists,
            total_size_bytes,
        }
    }

    fn compute_disk_usage(&self, index: &OfflineIndex) -> u64 {
        let mut total: u64 = 0;
        for tr in index.tracks.values() {
            total = total.saturating_add(tr.file_size_bytes);
            if tr.has_cover {
                if let Ok(m) = fs::metadata(self.cover_file_path(&tr.id)) {
                    total = total.saturating_add(m.len());
                }
            }
            if tr.has_lyrics {
                if let Ok(m) = fs::metadata(self.lyrics_file_path(&tr.id)) {
                    total = total.saturating_add(m.len());
                }
            }
        }
        let _ = &self.root;
        total
    }

    fn remove_track_files(&self, track: &OfflineTrack) {
        let audio = self.audio_file_path(&track.audio_filename);
        let part = self.part_file_path(&track.id);
        let cover = self.cover_file_path(&track.id);
        let lyrics = self.lyrics_file_path(&track.id);
        for p in [audio, part, cover, lyrics] {
            if p.exists() {
                let _ = fs::remove_file(p);
            }
        }
    }
}

pub fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{LyricLine, LyricsData};
    use crate::offline::models::OfflineTrack;

    #[tokio::test]
    async fn offline_store_roundtrip_and_smart_playlist_deletion() {
        let tmp = std::env::temp_dir().join(format!(
            "sonora_offline_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = OfflineStore::from_root(tmp.clone()).expect("init store");

        let audio_bytes = b"FAKE_M4A_AUDIO_PAYLOAD_1234567890";
        let filename = "track1.m4a".to_string();
        fs::write(store.audio_file_path(&filename), audio_bytes).unwrap();
        fs::write(store.cover_file_path("track1"), b"JPEGDATA").unwrap();
        store
            .save_offline_lyrics(
                "track1",
                &LyricsData {
                    lines: vec![LyricLine {
                        time_ms: Some(1000),
                        text: "Test lyric".to_string(),
                    }],
                    synced: true,
                    source: "synced".to_string(),
                    plain_text: None,
                },
            )
            .unwrap();

        let tr1 = OfflineTrack {
            id: "track1".to_string(),
            title: "Track 1".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration_sec: Some(180),
            audio_filename: filename.clone(),
            mime_type: "audio/mp4".to_string(),
            file_size_bytes: audio_bytes.len() as u64,
            bitrate_kbps: 256,
            quality_badge: "256k AAC".to_string(),
            has_cover: true,
            has_lyrics: true,
            downloaded_at: 100,
            playlist_ids: Vec::new(),
            saved_individually: true,
        };
        store.upsert_track(tr1, Some("pl1"), true).await.unwrap();

        let tr2_bytes = b"TRACK_2_PAYLOAD";
        fs::write(store.audio_file_path("track2.m4a"), tr2_bytes).unwrap();
        let tr2 = OfflineTrack {
            id: "track2".to_string(),
            title: "Track 2".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration_sec: Some(200),
            audio_filename: "track2.m4a".to_string(),
            mime_type: "audio/mp4".to_string(),
            file_size_bytes: tr2_bytes.len() as u64,
            bitrate_kbps: 256,
            quality_badge: "256k AAC".to_string(),
            has_cover: false,
            has_lyrics: false,
            downloaded_at: 101,
            playlist_ids: Vec::new(),
            saved_individually: false,
        };
        store.upsert_track(tr2, Some("pl1"), false).await.unwrap();

        store
            .upsert_playlist(
                &OfflinePlaylistInput {
                    id: "pl1".to_string(),
                    title: "Mi Playlist".to_string(),
                    subtitle: "Yo".to_string(),
                    thumbnail_url: None,
                },
                vec!["track1".to_string(), "track2".to_string()],
                None,
            )
            .await
            .unwrap();

        // Verify audio + lyrics + index.json exist
        assert!(tmp.join("index.json").exists());
        assert!(store.get_audio_for_stream("track1").await.is_some());
        assert!(store.get_offline_lyrics("track1").await.is_some());

        // Deleting pl1 should keep track1 (saved_individually=true) and delete track2
        store.delete_playlist("pl1", true).await.unwrap();
        assert!(store.has_track("track1").await);
        assert!(!store.has_track("track2").await);

        let _ = fs::remove_dir_all(&tmp);
    }
}
