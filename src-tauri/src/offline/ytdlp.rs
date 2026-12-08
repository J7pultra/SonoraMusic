use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};

use futures_util::StreamExt;
use regex::Regex;
use reqwest::Client;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch, Mutex};

use crate::audio::matcher::{
    pick_best_candidate, CandidateInput, MatchSourceKind, QueryProfile, MIN_ACCEPTABLE_SCORE,
};
use crate::config::{bin_dir, ytdlp_cache_dir};
use crate::models::Track;
use crate::providers::ProviderKind;

const YTDLP_RELEASE_URL: &str =
    "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe";

static BINARY_INSTALL_LOCK: OnceLock<Arc<Mutex<()>>> = OnceLock::new();

fn install_lock() -> &'static Arc<Mutex<()>> {
    BINARY_INSTALL_LOCK.get_or_init(|| Arc::new(Mutex::new(())))
}

#[derive(Debug, Clone, Deserialize)]
pub struct YtCandidate {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct YtdlpDownloadResult {
    pub audio_filename: String,
    pub mime_type: String,
    pub file_size_bytes: u64,
    pub bitrate_kbps: u64,
    pub quality_badge: String,
}

#[cfg(target_os = "windows")]
const BINARY_NAME: &str = "yt-dlp.exe";
#[cfg(not(target_os = "windows"))]
const BINARY_NAME: &str = "yt-dlp";

pub fn ytdlp_binary_path() -> Result<PathBuf, String> {
    Ok(bin_dir()?.join(BINARY_NAME))
}

#[cfg(target_os = "windows")]
fn configure_hidden_command(cmd: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_hidden_command(_cmd: &mut Command) {}

pub async fn ensure_ytdlp_binary(http: &Client) -> Result<PathBuf, String> {
    let path = ytdlp_binary_path()?;
    if path.exists() && fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        return Ok(path);
    }

    let _guard = install_lock().lock().await;
    if path.exists() && fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        return Ok(path);
    }

    let tmp_path = path.with_extension("exe.tmp");
    let resp = http
        .get(YTDLP_RELEASE_URL)
        .send()
        .await
        .map_err(|e| format!("No se pudo descargar yt-dlp: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub devolvió HTTP {} al bajar yt-dlp", resp.status()));
    }

    let mut file = tokio::fs::File::create(&tmp_path)
        .await
        .map_err(|e| format!("No se pudo crear archivo temporal de yt-dlp: {e}"))?;

    let mut stream = resp.bytes_stream();
    let mut written: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("Error descargando yt-dlp: {e}"))?;
        file.write_all(&bytes)
            .await
            .map_err(|e| format!("Error guardando yt-dlp: {e}"))?;
        written = written.saturating_add(bytes.len() as u64);
    }
    if written < 1_000_000 {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err("Binario de yt-dlp descargado es inválido o incompleto".to_string());
    }
    file.sync_all()
        .await
        .map_err(|e| format!("Error sincronizando yt-dlp: {e}"))?;
    drop(file);

    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp_path, &path)
        .map_err(|e| format!("Error moviendo yt-dlp a {}: {e}", path.display()))?;

    Ok(path)
}

async fn search_candidates(bin: &Path, query: &str) -> Vec<YtCandidate> {
    let mut cmd = Command::new(bin);
    configure_hidden_command(&mut cmd);
    cmd.kill_on_drop(true);
    let mut args = vec![
        "--dump-json".to_string(),
        "--flat-playlist".to_string(),
        "--no-warnings".to_string(),
        "--no-check-certificates".to_string(),
        "--socket-timeout".to_string(),
        "6".to_string(),
        "--extractor-retries".to_string(),
        "1".to_string(),
        "--retries".to_string(),
        "1".to_string(),
        "--ignore-errors".to_string(),
    ];
    if let Ok(cache_p) = ytdlp_cache_dir() {
        args.push("--cache-dir".to_string());
        args.push(cache_p.to_string_lossy().to_string());
    }
    args.push(query.to_string());
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let Ok(out) = cmd.output().await else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .filter_map(|line| serde_json::from_str::<YtCandidate>(line).ok())
        .filter(|c| !c.id.is_empty())
        .collect()
}

pub fn select_best_candidate(
    candidates: &[YtCandidate],
    title: &str,
    artist: &str,
    album: &str,
    target_duration_sec: Option<u64>,
) -> Option<YtCandidate> {
    if candidates.is_empty() {
        return None;
    }

    let profile = QueryProfile::new(
        title,
        artist,
        (!album.trim().is_empty()).then_some(album),
        target_duration_sec,
    );
    let mapped: Vec<CandidateInput> = candidates
        .iter()
        .map(|cand| CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: cand.id.clone(),
            title: cand.title.clone(),
            artist_or_channel: cand
                .channel
                .clone()
                .or_else(|| cand.uploader.clone())
                .unwrap_or_default(),
            duration_secs: cand.duration.map(|d| d.round() as u64),
            thumbnail_url: String::new(),
            isrc_matched: false,
        })
        .collect();

    let (best, score) = pick_best_candidate(&profile, &mapped)?;
    if score < MIN_ACCEPTABLE_SCORE {
        return None;
    }
    candidates
        .iter()
        .find(|c| c.id == best.resolved_id)
        .cloned()
}

#[allow(clippy::too_many_arguments)]
pub async fn download_track_with_ytdlp<F>(
    http: &Client,
    track: &Track,
    artist_str: &str,
    safe_id: &str,
    dest_dir: &Path,
    matched_url_override: Option<String>,
    mut on_progress: F,
    mut cancel_rx: mpsc::Receiver<()>,
    pause_rx: &mut watch::Receiver<bool>,
) -> Result<YtdlpDownloadResult, String>
where
    F: FnMut(u64, u64, f64),
{
    let bin = ensure_ytdlp_binary(http).await?;
    let album_str = track
        .album
        .as_ref()
        .map(|a| a.name.as_str())
        .unwrap_or("");

    let mut chosen: Option<YtCandidate> = None;

    let video_url = if let Some(override_url) = matched_url_override.filter(|u| !u.trim().is_empty()) {
        override_url
    } else if track.provider == ProviderKind::SoundCloud
        && track.provider_uri.starts_with("https://soundcloud.com/")
        && track.quality_badge.as_deref() != Some("160K OPUS")
    {
        track.provider_uri.clone()
    } else {
        if let Some(ref isrc) = track.isrc {
            if !isrc.trim().is_empty() {
                let isrc_query = format!("ytsearch3:\"{}\"", isrc.trim());
                let cands = search_candidates(&bin, &isrc_query).await;
                chosen = select_best_candidate(
                    &cands,
                    &track.title,
                    artist_str,
                    album_str,
                    track.duration_seconds,
                );
            }
        }

        if chosen.is_none() {
            let q = format!("ytsearch5:{} - {} official audio", artist_str, track.title);
            let cands = search_candidates(&bin, &q).await;
            chosen = select_best_candidate(
                &cands,
                &track.title,
                artist_str,
                album_str,
                track.duration_seconds,
            );
        }

        match chosen {
            Some(c) => format!("https://www.youtube.com/watch?v={}", c.id),
            None => {
                if track.id.len() == 11
                    && track
                        .id
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
                {
                    format!("https://www.youtube.com/watch?v={}", track.id)
                } else {
                    return Err("No se encontró coincidencia de audio para la canción".to_string());
                }
            }
        }
    };

    let part_prefix = format!("{safe_id}.ytdlp_part");
    let out_template = dest_dir.join(format!("{part_prefix}.%(ext)s"));

    // Clean leftover partials for this track first
    if let Ok(entries) = fs::read_dir(dest_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&part_prefix) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    let mut cmd = Command::new(&bin);
    configure_hidden_command(&mut cmd);
    cmd.kill_on_drop(true);
    let mut args = vec![
        "-f".to_string(),
        "bestaudio[ext=m4a]/bestaudio[ext=webm]/bestaudio".to_string(),
        "--newline".to_string(),
        "--progress".to_string(),
        "--no-playlist".to_string(),
        "--no-warnings".to_string(),
        "--no-check-certificates".to_string(),
        "--socket-timeout".to_string(),
        "6".to_string(),
        "--extractor-retries".to_string(),
        "1".to_string(),
        "--retries".to_string(),
        "1".to_string(),
    ];
    if let Ok(cache_p) = ytdlp_cache_dir() {
        args.push("--cache-dir".to_string());
        args.push(cache_p.to_string_lossy().to_string());
    }
    args.extend([
        "-o".to_string(),
        out_template.to_string_lossy().to_string(),
        video_url.clone(),
    ]);
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Error ejecutando yt-dlp: {e}"))?;

    let stderr_handle = child.stderr.take().map(|err_pipe| {
        tokio::spawn(async move {
            let mut text = String::new();
            let mut r = BufReader::new(err_pipe).lines();
            while let Ok(Some(l)) = r.next_line().await {
                if text.len() < 1024 {
                    text.push_str(&l);
                    text.push('\n');
                }
            }
            text
        })
    });

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "No se pudo capturar salida de yt-dlp".to_string())?;
    let mut lines = BufReader::new(stdout).lines();
    let pct_re = Regex::new(r"\[download\]\s+(\d+(?:\.\d+)?)%\s+of\s+~?\s*([0-9.]+)([KMG]i?B)?")
        .map_err(|e| e.to_string())?;

    loop {
        if *pause_rx.borrow() {
            let _ = child.kill().await;
            cleanup_ytdlp_parts(dest_dir, &part_prefix);
            return Err("CANCELLED".to_string());
        }

        tokio::select! {
            _ = cancel_rx.recv() => {
                let _ = child.kill().await;
                cleanup_ytdlp_parts(dest_dir, &part_prefix);
                return Err("CANCELLED".to_string());
            }
            line_res = lines.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        if let Some(caps) = pct_re.captures(&line) {
                            let pct = caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
                            let total_num = caps.get(2).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
                            let unit = caps.get(3).map(|m| m.as_str()).unwrap_or("MiB");
                            let mult = match unit {
                                "GiB" | "GB" => 1024.0 * 1024.0 * 1024.0,
                                "MiB" | "MB" => 1024.0 * 1024.0,
                                "KiB" | "KB" => 1024.0,
                                _ => 1.0,
                            };
                            let total_bytes = (total_num * mult) as u64;
                            let dl_bytes = ((total_bytes as f64) * (pct / 100.0)) as u64;
                            on_progress(dl_bytes, total_bytes, pct);
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("Error esperando a yt-dlp: {e}"))?;

    let stderr_text = if let Some(h) = stderr_handle {
        h.await.unwrap_or_default()
    } else {
        String::new()
    };

    if !status.success() {
        cleanup_ytdlp_parts(dest_dir, &part_prefix);
        if stderr_text.contains("429") || stderr_text.contains("HTTP Error 403") {
            return Err(format!(
                "RATE_LIMIT: yt-dlp devolvió error de límite ({})",
                stderr_text.lines().next().unwrap_or("429/403")
            ));
        }
        return Err(format!("yt-dlp terminó con código {:?}", status.code()));
    }

    // Locate downloaded file
    let downloaded_file = fs::read_dir(dest_dir)
        .ok()
        .and_then(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(&part_prefix) && !n.ends_with(".part"))
                })
        })
        .ok_or_else(|| "yt-dlp no generó el archivo de audio esperado".to_string())?;

    let ext = downloaded_file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a")
        .to_lowercase();
    let final_ext = match ext.as_str() {
        "m4a" | "mp4" => "m4a",
        "webm" => "webm",
        "opus" => "opus",
        _ => "m4a",
    };
    let mime_type = match final_ext {
        "webm" => "audio/webm".to_string(),
        "opus" => "audio/opus".to_string(),
        _ => "audio/mp4".to_string(),
    };

    let final_filename = format!("{safe_id}.{final_ext}");
    let final_path = dest_dir.join(&final_filename);
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&downloaded_file, &final_path)
        .map_err(|e| format!("Error moviendo archivo descargado: {e}"))?;
    cleanup_ytdlp_parts(dest_dir, &part_prefix);

    let file_size_bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
    let dur = track.duration_seconds.unwrap_or(180).max(1);
    let est_kbps = ((file_size_bytes * 8) / dur / 1000).clamp(96, 256);
    let quality_badge = match final_ext {
        "webm" | "opus" => format!("{est_kbps}k OPUS"),
        _ => format!("{est_kbps}k M4A"),
    };

    on_progress(file_size_bytes, file_size_bytes, 100.0);

    Ok(YtdlpDownloadResult {
        audio_filename: final_filename,
        mime_type,
        file_size_bytes,
        bitrate_kbps: est_kbps,
        quality_badge,
    })
}

fn cleanup_ytdlp_parts(dest_dir: &Path, prefix: &str) {
    if let Ok(entries) = fs::read_dir(dest_dir) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(prefix))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_official_audio_matching_duration_over_live_remix() {
        let candidates = vec![
            YtCandidate {
                id: "live1".to_string(),
                title: "Gata Only (En Vivo Concert)".to_string(),
                channel: Some("RandomFan".to_string()),
                uploader: None,
                duration: Some(222.0),
            },
            YtCandidate {
                id: "orig1".to_string(),
                title: "Gata Only".to_string(),
                channel: Some("FloyyMenor - Topic".to_string()),
                uploader: None,
                duration: Some(222.0),
            },
            YtCandidate {
                id: "slow1".to_string(),
                title: "Gata Only Slowed + Reverb".to_string(),
                channel: Some("Editz".to_string()),
                uploader: None,
                duration: Some(255.0),
            },
        ];

        let picked = select_best_candidate(&candidates, "Gata Only", "FloyyMenor", "Gata Only", Some(222));
        assert_eq!(picked.map(|c| c.id), Some("orig1".to_string()));
    }
}
