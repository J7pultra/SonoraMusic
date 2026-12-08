use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::app_data_dir;

const MAX_LOG_BYTES: u64 = 1_048_576; // 1 MB max total active log size

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock() -> &'static Mutex<()> {
    LOG_LOCK.get_or_init(|| Mutex::new(()))
}

/// Writes an internal, user-invisible trace entry into `%LOCALAPPDATA%\sonora\Sonora\logs\sonora.log`.
/// Automatically rotates once the file reaches 1 MB so disk footprint never grows unbounded.
pub fn log_internal(component: &str, message: &str) {
    #[cfg(debug_assertions)]
    eprintln!("[{component}] {message}");

    let Ok(base) = app_data_dir() else {
        return;
    };
    let logs_dir = base.join("logs");
    let log_path = logs_dir.join("sonora.log");
    let backup_path = logs_dir.join("sonora.log.1");

    let Ok(_guard) = lock().lock() else {
        return;
    };

    if fs::create_dir_all(&logs_dir).is_err() {
        return;
    }

    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() >= MAX_LOG_BYTES {
            let _ = fs::remove_file(&backup_path);
            let _ = fs::rename(&log_path, &backup_path);
        }
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(file, "{ts} [{component}] {message}");
    }
}
