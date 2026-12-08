use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::auth::sapisid::unix_timestamp_secs;
use crate::config::{atomic_write_json, cache_dir};
use crate::models::{AppConfig, CacheStats};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedTrackMeta {
    pub video_id: String,
    pub mime_type: String,
    pub size: u64,
    pub last_accessed: u64,
}

#[derive(Debug, Clone)]
pub struct PrefetchChunk {
    pub bytes: Bytes,
    pub mime_type: String,
    pub total_length: Option<u64>,
}

#[derive(Clone)]
pub struct AudioCache {
    dir: PathBuf,
    config: Arc<RwLock<AppConfig>>,
    prefetch: Arc<RwLock<HashMap<String, PrefetchChunk>>>,
    io_lock: Arc<tokio::sync::Mutex<()>>,
}

impl AudioCache {
    pub fn new(config: Arc<RwLock<AppConfig>>) -> Self {
        let dir = cache_dir().unwrap_or_else(|_| std::env::temp_dir().join("sonora_audio_cache"));
        let _ = fs::create_dir_all(&dir);
        Self {
            dir,
            config,
            prefetch: Arc::new(RwLock::new(HashMap::new())),
            io_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn audio_path(&self, video_id: &str) -> PathBuf {
        let clean = sanitize_id(video_id);
        self.dir.join(format!("{clean}.audio"))
    }

    pub fn part_path(&self, video_id: &str) -> PathBuf {
        let clean = sanitize_id(video_id);
        self.dir.join(format!("{clean}.part"))
    }

    pub fn meta_path(&self, video_id: &str) -> PathBuf {
        let clean = sanitize_id(video_id);
        self.dir.join(format!("{clean}.meta.json"))
    }

    pub async fn get_cached(&self, video_id: &str) -> Option<(PathBuf, CachedTrackMeta)> {
        let audio = self.audio_path(video_id);
        let meta_p = self.meta_path(video_id);
        if !audio.exists() || !meta_p.exists() {
            return None;
        }
        let bytes = fs::read(&meta_p).ok()?;
        let mut meta: CachedTrackMeta = serde_json::from_slice(&bytes).ok()?;
        let actual_len = fs::metadata(&audio).ok()?.len();
        if actual_len == 0 || actual_len != meta.size {
            return None;
        }
        meta.last_accessed = unix_timestamp_secs();
        let _ = atomic_write_json(&meta_p, &meta);
        Some((audio, meta))
    }

    pub async fn commit_part(
        &self,
        video_id: &str,
        part_file: &Path,
        mime_type: &str,
    ) -> Result<(), String> {
        let _guard = self.io_lock.lock().await;
        let audio = self.audio_path(video_id);
        let meta_p = self.meta_path(video_id);

        let size = fs::metadata(part_file)
            .map_err(|e| format!("Missing part file: {e}"))?
            .len();
        if size == 0 {
            let _ = fs::remove_file(part_file);
            return Err("Empty audio file".to_string());
        }

        if audio.exists() {
            let _ = fs::remove_file(&audio);
        }
        fs::rename(part_file, &audio)
            .map_err(|e| format!("Failed promoting cache file: {e}"))?;

        let meta = CachedTrackMeta {
            video_id: video_id.to_string(),
            mime_type: mime_type.to_string(),
            size,
            last_accessed: unix_timestamp_secs(),
        };
        atomic_write_json(&meta_p, &meta)?;
        drop(_guard);

        self.enforce_lru().await;
        Ok(())
    }

    pub async fn put_prefetch(&self, video_id: &str, chunk: PrefetchChunk) {
        let mut guard = self.prefetch.write().await;
        if guard.len() >= 4 {
            if let Some(first_key) = guard.keys().next().cloned() {
                guard.remove(&first_key);
            }
        }
        guard.insert(video_id.to_string(), chunk);
    }

    pub async fn get_prefetch(&self, video_id: &str) -> Option<PrefetchChunk> {
        let guard = self.prefetch.read().await;
        guard.get(video_id).cloned()
    }

    pub async fn remove(&self, video_id: &str) {
        self.prefetch.write().await.remove(video_id);
        let _guard = self.io_lock.lock().await;
        let _ = fs::remove_file(self.audio_path(video_id));
        let _ = fs::remove_file(self.meta_path(video_id));
        let _ = fs::remove_file(self.part_path(video_id));
    }

    pub async fn enforce_lru(&self) {
        let max_mb = self.config.read().await.cache_max_mb;
        let max_bytes = max_mb.saturating_mul(1024 * 1024);
        let _guard = self.io_lock.lock().await;

        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(_) => return,
        };

        let mut items: Vec<(PathBuf, PathBuf, u64, u64)> = Vec::new();
        let mut total_size: u64 = 0;

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("audio") {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let meta_p = self.dir.join(format!("{stem}.meta.json"));
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let accessed = fs::read(&meta_p)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<CachedTrackMeta>(&b).ok())
                    .map(|m| m.last_accessed)
                    .unwrap_or(0);
                total_size = total_size.saturating_add(size);
                items.push((path, meta_p, size, accessed));
            }
        }

        if max_bytes == 0 || total_size <= max_bytes {
            if max_bytes == 0 {
                for (audio_p, meta_p, _, _) in items {
                    let _ = fs::remove_file(audio_p);
                    let _ = fs::remove_file(meta_p);
                }
            }
            return;
        }

        items.sort_by_key(|item| item.3);
        for (audio_p, meta_p, size, _) in items {
            if total_size <= max_bytes {
                break;
            }
            let _ = fs::remove_file(audio_p);
            let _ = fs::remove_file(meta_p);
            total_size = total_size.saturating_sub(size);
        }
    }

    pub async fn stats(&self) -> CacheStats {
        let max_mb = self.config.read().await.cache_max_mb;
        let max_bytes = max_mb.saturating_mul(1024 * 1024);
        let mut total_bytes: u64 = 0;
        let mut file_count: usize = 0;

        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("audio") {
                    if let Ok(m) = entry.metadata() {
                        total_bytes = total_bytes.saturating_add(m.len());
                        file_count += 1;
                    }
                }
            }
        }

        CacheStats {
            total_bytes,
            file_count,
            max_bytes,
        }
    }

    pub async fn clear(&self) -> Result<(), String> {
        let _guard = self.io_lock.lock().await;
        {
            let mut pf = self.prefetch.write().await;
            pf.clear();
        }
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }
}

fn sanitize_id(id: &str) -> String {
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
