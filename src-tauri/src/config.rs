use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{de::DeserializeOwned, Serialize};

use crate::models::{AppConfig, PersistedQueue};

pub fn app_data_dir() -> Result<PathBuf, String> {
    let dirs = ProjectDirs::from("com", "sonora", "Sonora")
        .ok_or_else(|| "Unable to resolve application data directory".to_string())?;
    let path = dirs.data_local_dir().to_path_buf();
    fs::create_dir_all(&path).map_err(|e| format!("Failed to create app data dir: {e}"))?;
    Ok(path)
}

pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create parent dir: {e}"))?;
    }
    let tmp_path = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("Failed to serialize JSON: {e}"))?;

    let mut file = fs::File::create(&tmp_path)
        .map_err(|e| format!("Failed to create temp file {}: {e}", tmp_path.display()))?;
    file.write_all(&json)
        .map_err(|e| format!("Failed to write temp file: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("Failed to sync temp file: {e}"))?;
    drop(file);

    // On Windows, fs::rename replaces existing target if we remove or overwrite carefully
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path)
        .map_err(|e| format!("Failed to atomically move {} to {}: {e}", tmp_path.display(), path.display()))?;
    Ok(())
}

pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => T::default(),
    }
}

pub fn config_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("config.json"))
}

pub fn queue_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("queue.json"))
}

pub fn session_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("session.json"))
}

pub fn spotify_session_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("spotify_session.json"))
}

pub fn apple_session_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("apple_session.json"))
}

pub fn soundcloud_session_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("soundcloud_session.json"))
}

pub fn soundcloud_client_id_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("soundcloud_client_id.json"))
}

pub fn soundcloud_webview_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("soundcloud_webview");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create soundcloud_webview dir: {e}"))?;
    Ok(dir)
}

pub fn taste_profile_path() -> Result<PathBuf, String> {
    Ok(app_data_dir()?.join("taste_profile.json"))
}

pub fn spotify_webview_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("spotify_webview");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create spotify_webview dir: {e}"))?;
    Ok(dir)
}

pub fn google_webview_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("google_webview");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create google_webview dir: {e}"))?;
    Ok(dir)
}

pub fn anon_potoken_webview_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("anon_potoken_webview");
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create anon_potoken_webview dir: {e}"))?;
    Ok(dir)
}

pub fn apple_webview_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("apple_webview");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create apple_webview dir: {e}"))?;
    Ok(dir)
}

pub fn cache_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("audio_cache");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create cache dir: {e}"))?;
    Ok(dir)
}

pub fn offline_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("offline");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create offline dir: {e}"))?;
    Ok(dir)
}

pub fn bin_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("bin");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create bin dir: {e}"))?;
    Ok(dir)
}

pub fn ytdlp_cache_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("ytdlp_cache");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create ytdlp_cache dir: {e}"))?;
    Ok(dir)
}

pub fn cleanup_legacy_spotify_cache() -> Result<(), String> {
    let legacy = app_data_dir()?.join(["librespot", "_cache"].concat());
    if legacy.exists() {
        let _ = fs::remove_dir_all(&legacy);
    }
    Ok(())
}

pub fn load_config() -> AppConfig {
    let mut cfg: AppConfig = config_path()
        .map(|p| read_json_or_default(&p))
        .unwrap_or_default();
    let mut changed = false;

    let trimmed = cfg.discord_client_id.trim();
    if trimmed.is_empty()
        || crate::models::LEGACY_DISCORD_CLIENT_IDS.contains(&trimmed)
    {
        cfg.discord_client_id = crate::models::DEFAULT_DISCORD_CLIENT_ID.to_string();
        changed = true;
    }

    let valid_island_modes = ["on_background", "on_minimize", "always", "off"];
    if cfg.schema_version < 2 {
        if cfg.dynamic_island_mode.trim().is_empty() || cfg.dynamic_island_mode == "on_minimize" {
            cfg.dynamic_island_mode = "on_background".to_string();
        }
        cfg.schema_version = 2;
        changed = true;
    }
    if cfg.schema_version < 3 {
        // Real close on X by default (never stay open in background unless user enables it)
        cfg.close_to_tray = false;
        cfg.minimize_to_tray = false;
        cfg.schema_version = 3;
        changed = true;
    }
    if cfg.schema_version < 4 {
        // Default to on_background so Alt+Tab / switching apps triggers Dynamic Island automatically
        if cfg.dynamic_island_mode.trim().is_empty() || cfg.dynamic_island_mode == "on_minimize" {
            cfg.dynamic_island_mode = "on_background".to_string();
        }
        cfg.schema_version = 4;
        changed = true;
    }
    if !valid_island_modes.contains(&cfg.dynamic_island_mode.as_str()) {
        cfg.dynamic_island_mode = "on_background".to_string();
        changed = true;
    }
    if !["youtube", "spotify", "apple", "soundcloud"].contains(&cfg.active_provider.as_str()) {
        cfg.active_provider = "youtube".to_string();
        changed = true;
    }
    if !["auto", "youtube", "spotify", "apple", "soundcloud"].contains(&cfg.theme_preference.as_str()) {
        cfg.theme_preference = "auto".to_string();
        changed = true;
    }
    if !["auto", "normal", "light"].contains(&cfg.performance_mode.as_str()) {
        cfg.performance_mode = "auto".to_string();
        changed = true;
    }

    if changed {
        let _ = save_config(&cfg);
    }
    cfg
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let path = config_path()?;
    atomic_write_json(&path, cfg)
}

pub fn load_queue() -> PersistedQueue {
    queue_path()
        .map(|p| read_json_or_default(&p))
        .unwrap_or_default()
}

pub fn save_queue(queue: &PersistedQueue) -> Result<(), String> {
    let path = queue_path()?;
    atomic_write_json(&path, queue)
}
