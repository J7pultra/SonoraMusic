use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use discord_rich_presence::activity::{
    Activity, ActivityType, Assets, Button, StatusDisplayType, Timestamps,
};
use discord_rich_presence::{DiscordIpc, DiscordIpcClient};
use serde_json::json;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, RwLock};

use crate::models::{
    DEFAULT_DISCORD_CLIENT_ID, FALLBACK_DISCORD_CLIENT_ID, LEGACY_DISCORD_CLIENT_IDS,
    SECONDARY_FALLBACK_DISCORD_CLIENT_ID,
};
use crate::providers::ProviderKind;

#[derive(Debug, Clone)]
pub struct DiscordTrackState {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: String,
    pub duration_seconds: Option<f64>,
    pub position_seconds: f64,
    pub is_playing: bool,
    pub provider: ProviderKind,
    pub provider_uri: String,
}

#[derive(Debug, Clone)]
pub enum RpcCommand {
    UpdateTrack(DiscordTrackState),
    Clear,
    SetEnabled(bool),
    SetClientId(String),
    Shutdown,
}

pub type RpcSender = mpsc::UnboundedSender<RpcCommand>;
pub type SharedDiscordStatus = Arc<RwLock<String>>;

fn normalize_client_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || LEGACY_DISCORD_CLIENT_IDS.contains(&trimmed) {
        DEFAULT_DISCORD_CLIENT_ID.to_string()
    } else {
        trimmed.to_string()
    }
}

fn candidate_client_ids(primary: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let norm = normalize_client_id(primary);
    ids.push(norm.clone());
    for fallback in [
        DEFAULT_DISCORD_CLIENT_ID,
        FALLBACK_DISCORD_CLIENT_ID,
        SECONDARY_FALLBACK_DISCORD_CLIENT_ID,
    ] {
        if !ids.iter().any(|existing| existing == fallback) {
            ids.push(fallback.to_string());
        }
    }
    ids
}

async fn update_status(app: &AppHandle, shared: &SharedDiscordStatus, next: &str) {
    let changed = {
        let mut guard = shared.write().await;
        if *guard != next {
            *guard = next.to_string();
            true
        } else {
            false
        }
    };
    if changed {
        let _ = app.emit("discord:status", next.to_string());
    }
}

pub fn spawn_discord_worker(
    app: AppHandle,
    initial_enabled: bool,
    initial_client_id: String,
) -> (RpcSender, SharedDiscordStatus) {
    let (tx, mut rx) = mpsc::unbounded_channel::<RpcCommand>();
    let initial_status = if initial_enabled {
        "waiting".to_string()
    } else {
        "disabled".to_string()
    };
    let shared_status: SharedDiscordStatus = Arc::new(RwLock::new(initial_status));
    let status_for_worker = Arc::clone(&shared_status);

    tokio::spawn(async move {
        let mut enabled = initial_enabled;
        let mut client_id = normalize_client_id(&initial_client_id);
        let mut last_state: Option<DiscordTrackState> = None;
        let mut ipc: Option<DiscordIpcClient> = None;
        let mut needs_send = false;

        loop {
            let wait_duration = if enabled && ipc.is_none() {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(60)
            };

            tokio::select! {
                maybe_cmd = rx.recv() => {
                    let Some(cmd) = maybe_cmd else { break; };
                    match cmd {
                        RpcCommand::UpdateTrack(track) => {
                            last_state = Some(track);
                            needs_send = true;
                        }
                        RpcCommand::Clear => {
                            last_state = None;
                            needs_send = false;
                            if let Some(mut client) = ipc.take() {
                                let res = tokio::task::spawn_blocking(move || {
                                    let r = client.clear_activity();
                                    if r.is_ok() {
                                        let _ = client.recv();
                                    }
                                    (client, r)
                                }).await;
                                if let Ok((c, Ok(()))) = res {
                                    ipc = Some(c);
                                } else {
                                    update_status(&app, &status_for_worker, "waiting").await;
                                }
                            }
                            continue;
                        }
                        RpcCommand::SetEnabled(new_enabled) => {
                            enabled = new_enabled;
                            if !enabled {
                                if let Some(mut client) = ipc.take() {
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = client.clear_activity();
                                        let _ = client.close();
                                    }).await;
                                }
                                update_status(&app, &status_for_worker, "disabled").await;
                                continue;
                            }
                            needs_send = last_state.is_some();
                            update_status(&app, &status_for_worker, if ipc.is_some() { "connected" } else { "waiting" }).await;
                        }
                        RpcCommand::SetClientId(new_id) => {
                            let resolved = normalize_client_id(&new_id);
                            if resolved != client_id {
                                client_id = resolved;
                                if let Some(mut client) = ipc.take() {
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = client.clear_activity();
                                        let _ = client.close();
                                    }).await;
                                }
                                needs_send = last_state.is_some();
                                update_status(&app, &status_for_worker, "waiting").await;
                            }
                        }
                        RpcCommand::Shutdown => {
                            if let Some(mut client) = ipc.take() {
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _ = client.clear_activity();
                                    let _ = client.close();
                                })
                                .await;
                            }
                            break;
                        }
                    }
                }
                _ = tokio::time::sleep(wait_duration) => {}
            }

            if !enabled {
                update_status(&app, &status_for_worker, "disabled").await;
                continue;
            }

            if ipc.is_none() {
                let candidates = candidate_client_ids(&client_id);
                let connect_res = tokio::task::spawn_blocking(move || {
                    for cid in candidates {
                        let mut c = DiscordIpcClient::new(&cid);
                        if c.connect_ipc().is_err() {
                            return Err(format!("Discord IPC pipe unavailable ({cid})"));
                        }
                        let handshake = json!({ "v": 1, "client_id": cid });
                        if let Err(e) = c.send(handshake, 0) {
                            eprintln!("Discord handshake send error for {cid}: {e}");
                            let _ = c.close();
                            continue;
                        }
                        match c.recv() {
                            Ok((op, payload)) => {
                                let is_err = op == 2
                                    || payload.get("evt").and_then(|v| v.as_str()) == Some("ERROR")
                                    || payload.get("code").is_some();
                                if is_err {
                                    eprintln!("Discord handshake rejected for {cid}: {payload}");
                                    let _ = c.close();
                                    continue;
                                }
                                return Ok(c);
                            }
                            Err(e) => {
                                eprintln!("Discord handshake recv error for {cid}: {e}");
                                let _ = c.close();
                                continue;
                            }
                        }
                    }
                    Err("All Discord client IDs failed handshake".to_string())
                })
                .await;

                match connect_res {
                    Ok(Ok(c)) => {
                        ipc = Some(c);
                        update_status(&app, &status_for_worker, "connected").await;
                        if last_state.is_some() {
                            needs_send = true;
                        }
                    }
                    Ok(Err(_e)) => {
                        update_status(&app, &status_for_worker, "waiting").await;
                        continue;
                    }
                    Err(_) => {
                        update_status(&app, &status_for_worker, "waiting").await;
                        continue;
                    }
                }
            }

            if needs_send {
                if let (Some(mut client), Some(ref track)) = (ipc.take(), &last_state) {
                    let t = track.clone();
                    let send_res = tokio::task::spawn_blocking(move || {
                        let res = send_validated_activity(&mut client, &t);
                        (client, res)
                    })
                    .await;

                    match send_res {
                        Ok((c, Ok(()))) => {
                            ipc = Some(c);
                            needs_send = false;
                            update_status(&app, &status_for_worker, "connected").await;
                        }
                        Ok((mut c, Err(e))) => {
                            eprintln!("Discord SET_ACTIVITY failed: {e}");
                            let _ = c.close();
                            ipc = None;
                            update_status(&app, &status_for_worker, "waiting").await;
                        }
                        Err(e) => {
                            eprintln!("Discord worker join error: {e}");
                            ipc = None;
                            update_status(&app, &status_for_worker, "waiting").await;
                        }
                    }
                } else {
                    needs_send = false;
                }
            }
        }
    });

    (tx, shared_status)
}

fn send_validated_activity(
    client: &mut DiscordIpcClient,
    t: &DiscordTrackState,
) -> Result<(), String> {
    let details_text = clamp_discord_text(&t.title, 120);
    let raw_state = if t.album.is_empty() {
        format!("by {}", t.artist)
    } else {
        format!("by {} • {}", t.artist, t.album)
    };
    let state_text = clamp_discord_text(&raw_state, 120);
    let trimmed_album = t.album.trim();
    let platform_label = t.provider.display_name();
    let album_text = if trimmed_album.is_empty() || trimmed_album.eq_ignore_ascii_case(t.title.trim()) {
        platform_label.to_string()
    } else {
        clamp_discord_text(trimmed_album, 120)
    };

    let (button_label, watch_url) = match t.provider {
        ProviderKind::SoundCloud => (
            "Escuchar en SoundCloud",
            if t.provider_uri.starts_with("http") {
                t.provider_uri.clone()
            } else {
                "https://soundcloud.com".to_string()
            },
        ),
        ProviderKind::Spotify => (
            "Escuchar en Spotify",
            if t.provider_uri.starts_with("http") {
                t.provider_uri.clone()
            } else {
                format!("https://open.spotify.com/track/{}", t.video_id)
            },
        ),
        ProviderKind::AppleMusic => (
            "Escuchar en Apple Music",
            if t.provider_uri.starts_with("http") {
                t.provider_uri.clone()
            } else {
                "https://music.apple.com".to_string()
            },
        ),
        ProviderKind::YouTubeMusic => (
            "Escuchar en YT Music",
            format!("https://music.youtube.com/watch?v={}", t.video_id),
        ),
    };
    let large_img = select_discord_cover_url(&t.cover_url, &t.video_id);
    let small_img = if t.is_playing { "play" } else { "pause" };
    let small_txt = if t.is_playing { "Reproduciendo" } else { "En pausa" };

    let mut activity = Activity::new()
        .activity_type(ActivityType::Listening)
        .status_display_type(StatusDisplayType::Details)
        .details(&details_text)
        .state(&state_text)
        .assets(
            Assets::new()
                .large_image(&large_img)
                .large_text(&album_text)
                .small_image(small_img)
                .small_text(small_txt),
        )
        .buttons(vec![Button::new(button_label, &watch_url)]);

    if t.is_playing {
        if let Some(dur) = t.duration_seconds.filter(|d| *d > 0.0) {
            let pos = t.position_seconds.max(0.0);
            if dur > pos {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let elapsed_ms = (pos * 1000.0) as i64;
                let total_ms = (dur * 1000.0) as i64;
                let start_ms = now_ms - elapsed_ms;
                let end_ms = start_ms + total_ms;
                if end_ms > start_ms {
                    activity = activity.timestamps(Timestamps::new().start(start_ms).end(end_ms));
                }
            }
        }
    }

    client
        .set_activity(activity)
        .map_err(|e| format!("set_activity write error: {e}"))?;

    // Drain Discord response to keep IPC pipe healthy and catch payload rejections
    match client.recv() {
        Ok((_op, resp)) => {
            if resp.get("evt").and_then(|v| v.as_str()) == Some("ERROR") {
                return Err(format!("Discord rejected activity: {resp}"));
            }
        }
        Err(e) => {
            return Err(format!("Discord IPC recv failed: {e}"));
        }
    }

    Ok(())
}

pub fn select_discord_cover_url(cover_url: &str, video_id: &str) -> String {
    let trimmed = cover_url.trim();
    if trimmed.starts_with("https://") && trimmed.len() < 250 {
        trimmed.to_string()
    } else {
        format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg")
    }
}

pub fn clamp_discord_text(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    let count = trimmed.chars().count();
    if count == 0 {
        return "YouTube Music".to_string();
    }
    if count == 1 {
        return format!("{trimmed}\u{200B}");
    }
    if count <= max_chars {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_discord_cover_and_text_limits() {
        assert_eq!(
            select_discord_cover_url("http://127.0.0.1:51234/offline-cover/abc", "abc"),
            "https://i.ytimg.com/vi/abc/hqdefault.jpg"
        );
        let long_url = format!("https://lh3.googleusercontent.com/{}", "a".repeat(260));
        assert_eq!(
            select_discord_cover_url(&long_url, "xyz"),
            "https://i.ytimg.com/vi/xyz/hqdefault.jpg"
        );
        assert_eq!(clamp_discord_text("A", 120).chars().count(), 2);
        assert!(clamp_discord_text(&"é".repeat(150), 120).chars().count() <= 120);
        assert_eq!(
            normalize_client_id("886578863147192350"),
            DEFAULT_DISCORD_CLIENT_ID
        );
    }
}
