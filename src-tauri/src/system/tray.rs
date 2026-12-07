use std::sync::{Arc, Mutex};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::system::shortcuts::toggle_overlay_window;

pub struct TrayState {
    pub now_playing_item: MenuItem<tauri::Wry>,
    pub play_pause_item: MenuItem<tauri::Wry>,
}

pub type SharedTray = Arc<Mutex<Option<TrayState>>>;

pub fn setup_tray(app: &AppHandle, shared_tray: SharedTray) -> Result<(), String> {
    let now_playing = MenuItem::with_id(
        app,
        "now_playing",
        "Sonora — Sin reproducción",
        false,
        None::<&str>,
    )
    .map_err(|e| format!("Tray menu item error: {e}"))?;

    let play_pause = MenuItem::with_id(app, "play_pause", "Reproducir / Pausar", true, None::<&str>)
        .map_err(|e| format!("Tray menu item error: {e}"))?;
    let next = MenuItem::with_id(app, "next", "Siguiente", true, None::<&str>)
        .map_err(|e| format!("Tray menu item error: {e}"))?;
    let previous = MenuItem::with_id(app, "previous", "Anterior", true, None::<&str>)
        .map_err(|e| format!("Tray menu item error: {e}"))?;
    let sep1 = PredefinedMenuItem::separator(app)
        .map_err(|e| format!("Tray separator error: {e}"))?;
    let quick_search =
        MenuItem::with_id(app, "quick_search", "Abrir Búsqueda Rápida", true, None::<&str>)
            .map_err(|e| format!("Tray menu item error: {e}"))?;
    let sep2 = PredefinedMenuItem::separator(app)
        .map_err(|e| format!("Tray separator error: {e}"))?;
    let quit = MenuItem::with_id(app, "quit", "Salir completamente", true, None::<&str>)
        .map_err(|e| format!("Tray menu item error: {e}"))?;

    let menu = Menu::with_items(
        app,
        &[
            &now_playing,
            &play_pause,
            &next,
            &previous,
            &sep1,
            &quick_search,
            &sep2,
            &quit,
        ],
    )
    .map_err(|e| format!("Failed creating tray menu: {e}"))?;

    {
        let mut guard = shared_tray.lock().unwrap();
        *guard = Some(TrayState {
            now_playing_item: now_playing,
            play_pause_item: play_pause,
        });
    }

    let mut builder = TrayIconBuilder::with_id("sonora-tray")
        .menu(&menu)
        .tooltip("Sonora — YouTube Music")
        .show_menu_on_left_click(false);

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder
        .on_menu_event(|app, event| match event.id().as_ref() {
            "play_pause" => {
                let _ = app.emit("media:command", "toggle");
            }
            "next" => {
                let _ = app.emit("media:command", "next");
            }
            "previous" => {
                let _ = app.emit("media:command", "previous");
            }
            "quick_search" => {
                toggle_overlay_window(app);
            }
            "quit" => {
                crate::shutdown_app(app);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        })
        .build(app)
        .map_err(|e| format!("Failed building tray icon: {e}"))?;

    Ok(())
}

pub fn toggle_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let visible = win.is_visible().unwrap_or(false);
        let minimized = win.is_minimized().unwrap_or(false);
        if visible && !minimized {
            let _ = win.hide();
        } else {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
        if let Some(st) = app.try_state::<crate::commands::AppState>() {
            st.island.sync_for_main_window(app);
        }
    }
}

pub fn update_tray_track(shared_tray: &SharedTray, title: &str, artist: &str, is_playing: bool) {
    if let Ok(guard) = shared_tray.lock() {
        if let Some(ref state) = *guard {
            let label = if title.is_empty() {
                "Sonora — Sin reproducción".to_string()
            } else if artist.is_empty() {
                title.to_string()
            } else {
                format!("{title} — {artist}")
            };
            let _ = state.now_playing_item.set_text(label);
            let _ = state
                .play_pause_item
                .set_text(if is_playing { "Pausar" } else { "Reproducir" });
        }
    }
}
