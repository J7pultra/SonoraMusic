use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub fn register_global_shortcut(app: &AppHandle, shortcut_str: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let key = if shortcut_str.trim().is_empty() {
        "Ctrl+Shift+K"
    } else {
        shortcut_str.trim()
    };

    gs.on_shortcut(key, |app_handle, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            toggle_overlay_window(app_handle);
        }
    })
    .map_err(|e| format!("Failed registering global shortcut '{key}': {e}"))?;

    Ok(())
}

fn ensure_overlay_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(existing) = app.get_webview_window("overlay") {
        return Some(existing);
    }

    let url = WebviewUrl::App("index.html#/overlay".into());
    let mut builder = WebviewWindowBuilder::new(app, "overlay", url)
        .title("Sonora Quick Search")
        .inner_size(660.0, 460.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .center()
        .visible(false);

    #[cfg(target_os = "windows")]
    {
        builder = builder.additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disk-cache-size=33554432",
        );
    }

    let win = builder.build().ok()?;

    crate::configure_webview2_lockdown(&win);
    let win_clone = win.clone();
    win.on_window_event(move |event| {
        if let WindowEvent::Focused(false) = event {
            let _ = win_clone.hide();
        }
    });
    Some(win)
}

pub fn toggle_overlay_window(app: &AppHandle) {
    if let Some(overlay) = ensure_overlay_window(app) {
        let is_visible = overlay.is_visible().unwrap_or(false);
        if is_visible {
            let _ = overlay.hide();
        } else {
            let _ = overlay.center();
            let _ = overlay.show();
            let _ = overlay.set_focus();
            let _ = app.emit_to("overlay", "overlay:opened", ());
        }
    }
}

pub fn hide_overlay_window(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
}
