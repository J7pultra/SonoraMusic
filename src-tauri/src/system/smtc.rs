use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::Serialize;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};
use tauri::{AppHandle, Emitter, WebviewWindow};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmtcEventPayload {
    pub action: String,
    pub position_seconds: Option<f64>,
}

pub struct SmtcManager {
    controls: Option<MediaControls>,
}

// Windows MediaControls wraps WinRT handles; access is serialized through our Mutex.
unsafe impl Send for SmtcManager {}

pub type SharedSmtc = Arc<Mutex<SmtcManager>>;

impl SmtcManager {
    pub fn init(window: &WebviewWindow, app: AppHandle) -> Self {
        let hwnd: Option<*mut c_void> = match window.window_handle() {
            Ok(handle) => match handle.as_raw() {
                RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as *mut c_void),
                _ => None,
            },
            Err(_) => None,
        };

        let config = PlatformConfig {
            dbus_name: "com.sonora.ytm",
            display_name: "Sonora",
            hwnd,
        };

        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("SMTC initialization failed: {e}");
                return Self { controls: None };
            }
        };

        let app_handle = app.clone();
        if let Err(e) = controls.attach(move |event: MediaControlEvent| {
            let payload = match event {
                MediaControlEvent::Play => Some(SmtcEventPayload {
                    action: "play".to_string(),
                    position_seconds: None,
                }),
                MediaControlEvent::Pause => Some(SmtcEventPayload {
                    action: "pause".to_string(),
                    position_seconds: None,
                }),
                MediaControlEvent::Toggle => Some(SmtcEventPayload {
                    action: "toggle".to_string(),
                    position_seconds: None,
                }),
                MediaControlEvent::Next => Some(SmtcEventPayload {
                    action: "next".to_string(),
                    position_seconds: None,
                }),
                MediaControlEvent::Previous => Some(SmtcEventPayload {
                    action: "previous".to_string(),
                    position_seconds: None,
                }),
                MediaControlEvent::Stop => Some(SmtcEventPayload {
                    action: "stop".to_string(),
                    position_seconds: None,
                }),
                MediaControlEvent::SetPosition(MediaPosition(pos)) => Some(SmtcEventPayload {
                    action: "seek".to_string(),
                    position_seconds: Some(pos.as_secs_f64()),
                }),
                MediaControlEvent::SeekBy(dir, dur) => {
                    let delta = match dir {
                        SeekDirection::Forward => dur.as_secs_f64(),
                        SeekDirection::Backward => -dur.as_secs_f64(),
                    };
                    Some(SmtcEventPayload {
                        action: "seek_relative".to_string(),
                        position_seconds: Some(delta),
                    })
                }
                _ => None,
            };

            if let Some(ev) = payload {
                let _ = app_handle.emit("smtc:event", ev);
            }
        }) {
            eprintln!("SMTC attach failed: {e}");
        }

        Self {
            controls: Some(controls),
        }
    }

    pub fn update_metadata(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        cover_url: &str,
        duration_seconds: Option<f64>,
    ) {
        let Some(ref mut controls) = self.controls else {
            return;
        };
        let duration = duration_seconds
            .filter(|d| *d > 0.0)
            .map(Duration::from_secs_f64);

        let metadata = MediaMetadata {
            title: if title.is_empty() { None } else { Some(title) },
            artist: if artist.is_empty() {
                None
            } else {
                Some(artist)
            },
            album: if album.is_empty() { None } else { Some(album) },
            cover_url: if cover_url.is_empty() {
                None
            } else {
                Some(cover_url)
            },
            duration,
        };

        let _ = controls.set_metadata(metadata);
    }

    pub fn update_playback(&mut self, is_playing: bool, position_seconds: f64) {
        let Some(ref mut controls) = self.controls else {
            return;
        };
        let pos = Some(MediaPosition(Duration::from_secs_f64(
            position_seconds.max(0.0),
        )));
        let status = if is_playing {
            MediaPlayback::Playing { progress: pos }
        } else {
            MediaPlayback::Paused { progress: pos }
        };
        let _ = controls.set_playback(status);
    }

    pub fn set_stopped(&mut self) {
        if let Some(ref mut controls) = self.controls {
            let _ = controls.set_playback(MediaPlayback::Stopped);
        }
    }
}
