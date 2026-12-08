use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use url::Url;

use crate::auth::sapisid::unix_timestamp_secs;
use crate::auth::{save_session, AuthSession, SharedAuth, CRITICAL_COOKIE_NAMES};
use crate::config::google_webview_dir;

const GOOGLE_LOGIN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https://music.youtube.com/";
const LOGIN_WINDOW_LABEL: &str = "google-login";

pub async fn open_login_window(
    app: AppHandle,
    shared_auth: SharedAuth,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(LOGIN_WINDOW_LABEL) {
        let _ = existing.set_focus();
        return Ok(());
    }

    let login_url = Url::parse(GOOGLE_LOGIN_URL)
        .map_err(|e| format!("Invalid login URL: {e}"))?;

    let completed = Arc::new(AtomicBool::new(false));
    let seen_ytm = Arc::new(AtomicBool::new(false));

    let nav_flag = Arc::clone(&seen_ytm);
    let done_for_close = Arc::clone(&completed);

    let data_dir = google_webview_dir()?;
    let _ = std::fs::remove_dir_all(&data_dir);
    let _ = std::fs::create_dir_all(&data_dir);

    let builder = WebviewWindowBuilder::new(
        &app,
        LOGIN_WINDOW_LABEL,
        WebviewUrl::External(login_url),
    )
    .title("Conectar cuenta de Google — Sonora")
    .inner_size(520.0, 700.0)
    .center()
    .resizable(true)
    .data_directory(data_dir)
    .on_navigation(move |url| {
        if let Some(host) = url.host_str() {
            if host == "music.youtube.com" {
                nav_flag.store(true, Ordering::SeqCst);
            }
        }
        true
    });

    let win = builder
        .build()
        .map_err(|e| format!("Failed to open login window: {e}"))?;

    let _ = win.clear_all_browsing_data();

    let app_for_close = app.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Destroyed = event {
            if !done_for_close.swap(true, Ordering::SeqCst) {
                let _ = app_for_close.emit("auth:login-cancelled", ());
            }
        }
    });

    // Poll cookies cleanly from outside WebView2's synchronous navigation/page-load COM callbacks
    let app_handle = app.clone();
    let auth_state = Arc::clone(&shared_auth);
    let done_flag = Arc::clone(&completed);
    let ytm_flag = Arc::clone(&seen_ytm);

    tauri::async_runtime::spawn(async move {
        // Wait briefly for clear_all_browsing_data to settle before polling cookies
        tokio::time::sleep(Duration::from_millis(750)).await;
        let mut ytm_landed_at: Option<tokio::time::Instant> = None;

        while !done_flag.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(450)).await;

            if done_flag.load(Ordering::SeqCst) {
                break;
            }

            let Some(login_win) = app_handle.get_webview_window(LOGIN_WINDOW_LABEL) else {
                break;
            };

            let current_is_ytm = login_win
                .url()
                .ok()
                .and_then(|u| u.host_str().map(|h| h == "music.youtube.com"))
                .unwrap_or(false);

            if !current_is_ytm && !ytm_flag.load(Ordering::SeqCst) {
                continue;
            }

            if current_is_ytm && ytm_landed_at.is_none() {
                ytm_landed_at = Some(tokio::time::Instant::now());
            }

            let win_for_thread = login_win.clone();
            let (tx, rx) = tokio::sync::oneshot::channel::<Option<AuthSession>>();

            let dispatch_res = app_handle.run_on_main_thread(move || {
                let session = extract_ytm_session(&win_for_thread);
                let _ = tx.send(session);
            });

            if dispatch_res.is_err() {
                break;
            }

            if let Ok(Some(session)) = rx.await {
                let has_session_cc = session.cookies.contains_key("SIDCC")
                    || session.cookies.contains_key("__Secure-1PSIDCC")
                    || session.cookies.contains_key("__Secure-3PSIDCC")
                    || session.cookies.contains_key("LOGIN_INFO");
                let settled = ytm_landed_at
                    .map(|t| t.elapsed() >= Duration::from_millis(1200))
                    .unwrap_or(false);
                let fallback_elapsed = ytm_landed_at
                    .map(|t| t.elapsed() >= Duration::from_millis(5500))
                    .unwrap_or(false);

                if !((has_session_cc && settled) || fallback_elapsed) {
                    continue;
                }

                if done_flag
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    let _ = save_session(&session);
                    {
                        let mut guard = auth_state.write().await;
                        *guard = session.clone();
                    }
                    let _ = app_handle.emit("auth:changed", session.to_status());
                    let _ = login_win.destroy();
                    break;
                }
            }
        }
    });

    Ok(())
}

/// Refreshes YouTube Music cookies silently using the persisted `google_webview` profile
/// when `SIDCC` / `LOGIN_INFO` / `PSIDTS` were missed or rotated.
pub async fn refresh_ytm_cookies_hidden(
    app: AppHandle,
    shared_auth: SharedAuth,
) -> Result<bool, String> {
    const REFRESH_LABEL: &str = "google-refresh";
    if let Some(old) = app.get_webview_window(REFRESH_LABEL) {
        let _ = old.destroy();
    }

    let data_dir = google_webview_dir()?;
    let target_url = Url::parse("https://music.youtube.com/")
        .map_err(|e| format!("Invalid YTM refresh URL: {e}"))?;

    let win = WebviewWindowBuilder::new(&app, REFRESH_LABEL, WebviewUrl::External(target_url))
        .title("Sonora YTM Refresh")
        .inner_size(800.0, 600.0)
        .visible(false)
        .skip_taskbar(true)
        .focused(false)
        .data_directory(data_dir)
        .build()
        .map_err(|e| format!("Failed creating hidden YTM refresh window: {e}"))?;

    let mut refreshed: Option<AuthSession> = None;
    for step in 0..10 {
        tokio::time::sleep(Duration::from_millis(450)).await;
        let Some(cur_win) = app.get_webview_window(REFRESH_LABEL) else {
            break;
        };
        let is_ytm = cur_win
            .url()
            .ok()
            .and_then(|u| u.host_str().map(|h| h == "music.youtube.com"))
            .unwrap_or(false);
        if !is_ytm {
            continue;
        }
        let win_clone = cur_win.clone();
        let (tx, rx) = tokio::sync::oneshot::channel::<Option<AuthSession>>();
        if app
            .run_on_main_thread(move || {
                let _ = tx.send(extract_ytm_session(&win_clone));
            })
            .is_err()
        {
            break;
        }
        if let Ok(Some(sess)) = rx.await {
            let has_cc = sess.cookies.contains_key("SIDCC")
                || sess.cookies.contains_key("__Secure-1PSIDCC")
                || sess.cookies.contains_key("__Secure-3PSIDCC")
                || sess.cookies.contains_key("LOGIN_INFO");
            refreshed = Some(sess);
            if has_cc && step >= 3 {
                break;
            }
        }
    }

    let _ = win.destroy();

    let Some(mut fresh) = refreshed else {
        return Ok(false);
    };

    let mut guard = shared_auth.write().await;
    for (k, v) in guard.cookies.iter() {
        fresh.cookies.entry(k.clone()).or_insert_with(|| v.clone());
    }
    fresh.account = guard.account.clone();
    *guard = fresh;
    let _ = save_session(&guard);
    Ok(true)
}

fn extract_ytm_session(window: &WebviewWindow) -> Option<AuthSession> {
    let mut collected: HashMap<String, String> = HashMap::new();

    for target in ["https://music.youtube.com/", "https://www.youtube.com/"] {
        if let Ok(url) = Url::parse(target) {
            if let Ok(cookies) = window.cookies_for_url(url) {
                for cookie in cookies {
                    let name = cookie.name().to_string();
                    let value = cookie.value().to_string();
                    if CRITICAL_COOKIE_NAMES.contains(&name.as_str())
                        || name.starts_with("__Secure-")
                    {
                        collected.insert(name, value);
                    }
                }
            }
        }
    }

    if let Ok(all_cookies) = window.cookies() {
        for cookie in all_cookies {
            let domain = cookie.domain().unwrap_or("");
            if domain.contains("youtube.com") {
                let name = cookie.name().to_string();
                let value = cookie.value().to_string();
                if CRITICAL_COOKIE_NAMES.contains(&name.as_str()) || name.starts_with("__Secure-") {
                    collected.entry(name).or_insert(value);
                }
            }
        }
    }

    let session = AuthSession {
        cookies: collected,
        account: None,
        updated_at: unix_timestamp_secs(),
    };

    if session.is_authenticated() {
        Some(session)
    } else {
        None
    }
}
