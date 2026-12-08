use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use tokio::sync::Notify;

pub const ISLAND_WIN_W: f64 = 760.0;
pub const ISLAND_WIN_H: f64 = 120.0;

const COLLAPSED_W: f64 = 230.0;
const COLLAPSED_H: f64 = 42.0;
const TOAST_W: f64 = 336.0;
const TOAST_H: f64 = 48.0;
const EXPANDED_W: f64 = 720.0;
const EXPANDED_H: f64 = 84.0;

const SHOW_DEBOUNCE_MS: u64 = 120;
const HIDE_ANIM_MS: u64 = 220;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IslandMode {
    Collapsed,
    Toast,
    Expanded,
    Pinned,
    Interacting,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IslandUiSnapshot {
    pub visible: bool,
    pub hovered: bool,
    pub pinned: bool,
    pub mode: IslandMode,
}

#[derive(Debug)]
struct InnerState {
    config_mode: String,
    window_shown: bool,
    visual_visible: bool,
    pinned: bool,
    interacting: bool,
    hover_active: bool,
    toast_until: Option<Instant>,
    leave_started_at: Option<Instant>,
    ignore_release_at: Option<Instant>,
    last_ignore_cursor: bool,
    eval_gen: u64,
    hide_gen: u64,
    pending_eval_active: bool,
    destroy_on_hide: bool,
    shutting_down: bool,
}

impl InnerState {
    fn new(config_mode: String, pinned: bool) -> Self {
        Self {
            config_mode,
            window_shown: false,
            visual_visible: false,
            pinned,
            interacting: false,
            hover_active: false,
            toast_until: None,
            leave_started_at: None,
            ignore_release_at: None,
            last_ignore_cursor: true,
            eval_gen: 0,
            hide_gen: 0,
            pending_eval_active: false,
            destroy_on_hide: false,
            shutting_down: false,
        }
    }

    fn effective_mode(&self) -> IslandMode {
        if self.interacting {
            IslandMode::Interacting
        } else if self.pinned {
            IslandMode::Pinned
        } else if self.hover_active {
            IslandMode::Expanded
        } else if self.toast_until.is_some_and(|t| Instant::now() < t) {
            IslandMode::Toast
        } else {
            IslandMode::Collapsed
        }
    }
}

#[derive(Clone)]
pub struct IslandController {
    inner: Arc<Mutex<InnerState>>,
    wake: Arc<Notify>,
    rt_handle: tokio::runtime::Handle,
}

impl IslandController {
    pub fn spawn(
        app: AppHandle,
        runtime_handle: &tokio::runtime::Handle,
        config_mode: String,
        pinned: bool,
    ) -> Self {
        let ctrl = Self {
            inner: Arc::new(Mutex::new(InnerState::new(config_mode, pinned))),
            wake: Arc::new(Notify::new()),
            rt_handle: runtime_handle.clone(),
        };

        if let Some(win) = app.get_webview_window("island") {
            let _ = win.set_shadow(false);
            let _ = win.set_always_on_top(true);
            let _ = win.set_skip_taskbar(true);
            let _ = win.set_resizable(false);
            let _ = win.set_ignore_cursor_events(true);
            position_island_window(&app, &win);
        }

        let watcher_ctrl = ctrl.clone();
        let watcher_app = app.clone();
        runtime_handle.spawn(async move {
            run_island_watcher(watcher_app, watcher_ctrl).await;
        });

        ctrl
    }

    pub fn snapshot(&self) -> IslandUiSnapshot {
        let st = self.inner.lock().unwrap();
        IslandUiSnapshot {
            visible: st.visual_visible,
            hovered: st.hover_active,
            pinned: st.pinned,
            mode: st.effective_mode(),
        }
    }

    pub fn set_interacting(&self, interacting: bool) {
        let mut st = self.inner.lock().unwrap();
        st.interacting = interacting;
        if interacting {
            st.leave_started_at = None;
            st.ignore_release_at = None;
        }
        self.wake.notify_one();
    }

    pub fn set_pinned(&self, app: &AppHandle, pinned: bool) {
        {
            let mut st = self.inner.lock().unwrap();
            st.pinned = pinned;
            st.leave_started_at = None;
            st.ignore_release_at = None;
            if !pinned && !st.hover_active {
                st.ignore_release_at = Some(Instant::now() + Duration::from_millis(220));
            }
        }
        let _ = app.emit_to("island", "island:pinned", pinned);
        self.wake.notify_one();
    }

    pub fn trigger_toast(&self, duration_ms: u64) {
        let mut st = self.inner.lock().unwrap();
        st.toast_until = Some(Instant::now() + Duration::from_millis(duration_ms));
        self.wake.notify_one();
    }

    pub fn update_config_mode(&self, app: &AppHandle, mode: String, pinned: bool) {
        {
            let mut st = self.inner.lock().unwrap();
            st.config_mode = mode;
            st.pinned = pinned;
        }
        let _ = app.emit_to("island", "island:pinned", pinned);
        self.wake.notify_one();
        self.sync_for_main_window(app);
    }

    pub fn update_perf_mode(&self, app: &AppHandle, effective_perf: &str, total_ram_gb: f32) {
        let should_destroy_on_hide = effective_perf == "light" && total_ram_gb <= 6.5;
        let was_hidden = {
            let mut st = self.inner.lock().unwrap();
            st.destroy_on_hide = should_destroy_on_hide;
            !st.window_shown && !st.visual_visible
        };
        if should_destroy_on_hide && was_hidden {
            if let Some(win) = app.get_webview_window("island") {
                let _ = win.hide();
                let _ = win.destroy();
            }
        }
    }

    pub fn shutdown(&self, app: &AppHandle) {
        {
            let mut st = self.inner.lock().unwrap();
            st.shutting_down = true;
            st.window_shown = false;
            st.visual_visible = false;
            st.eval_gen = st.eval_gen.wrapping_add(1);
            st.hide_gen = st.hide_gen.wrapping_add(1);
            st.pending_eval_active = false;
        }
        if let Some(win) = app.get_webview_window("island") {
            let _ = win.set_ignore_cursor_events(true);
            let _ = win.hide();
            let _ = win.destroy();
        }
        self.wake.notify_waiters();
    }

    /// Evaluates whether the Dynamic Island should show or hide based on main window focus/minimize/config.
    pub fn sync_for_main_window(&self, app: &AppHandle) {
        let mode = {
            let st = self.inner.lock().unwrap();
            if st.shutting_down {
                return;
            }
            st.config_mode.clone()
        };
        match mode.as_str() {
            "off" => {
                self.hide_island_animated(app, true);
            }
            "always" => {
                self.show_island(app);
            }
            "on_minimize" => {
                if is_main_minimized_or_hidden(app) {
                    self.show_island(app);
                } else {
                    self.hide_island_animated(app, false);
                }
            }
            _ => {
                // "on_background": show when minimized, hidden, or external window took focus
                if is_main_minimized_or_hidden(app) {
                    self.show_island(app);
                } else if is_main_actively_focused(app) {
                    self.hide_island_animated(app, false);
                } else if !is_overlay_active(app) && !is_island_foreground(app) {
                    self.schedule_background_show(app);
                }
            }
        }
    }

    pub fn schedule_background_show(&self, app: &AppHandle) {
        let gen = {
            let mut st = self.inner.lock().unwrap();
            if st.config_mode != "on_background" {
                return;
            }
            if st.visual_visible && st.window_shown {
                // Cancel any pending hide if returning to background during exit transition
                st.hide_gen = st.hide_gen.wrapping_add(1);
                return;
            }
            if st.pending_eval_active {
                return;
            }
            st.eval_gen = st.eval_gen.wrapping_add(1);
            st.pending_eval_active = true;
            st.eval_gen
        };

        let ctrl = self.clone();
        let app_clone = app.clone();
        self.rt_handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(SHOW_DEBOUNCE_MS)).await;

            let still_valid = {
                let mut st = ctrl.inner.lock().unwrap();
                st.pending_eval_active = false;
                st.eval_gen == gen && st.config_mode == "on_background"
            };
            if !still_valid {
                return;
            }

            if is_overlay_active(&app_clone) {
                return;
            }
            if is_main_actively_focused(&app_clone) && !is_main_minimized_or_hidden(&app_clone) {
                return;
            }
            ctrl.show_island(&app_clone);
        });
    }

    pub fn show_island(&self, app: &AppHandle) {
        let Some(win) = ensure_island_window(app) else {
            return;
        };

        let (needs_show, was_visual_hidden, pinned) = {
            let mut st = self.inner.lock().unwrap();
            st.eval_gen = st.eval_gen.wrapping_add(1);
            st.hide_gen = st.hide_gen.wrapping_add(1);
            st.pending_eval_active = false;

            let needs_os_show = !st.window_shown;
            let was_hidden = !st.visual_visible;
            st.window_shown = true;
            st.visual_visible = true;
            if needs_os_show {
                st.hover_active = false;
                st.leave_started_at = None;
                st.ignore_release_at = None;
                st.last_ignore_cursor = true;
            }
            (needs_os_show, was_hidden, st.pinned)
        };

        if needs_show {
            position_island_window(app, &win);
            let _ = win.set_shadow(false);
            let _ = win.set_always_on_top(true);
            let _ = win.set_skip_taskbar(true);
            let _ = win.set_ignore_cursor_events(true);
            // Never call set_focus() on island so active games/apps never lose focus
            let _ = win.show();
            let _ = app.emit_to("island", "island:pinned", pinned);
            let _ = app.emit_to("island", "island:hover", false);
        }

        if needs_show || was_visual_hidden {
            let _ = app.emit_to("island", "island:animate_enter", true);
            let _ = app.emit("island:visibility", true);
            let _ = app.emit_to("main", "player:request_sync", ());
        }
        self.wake.notify_one();
    }

    pub fn hide_island_animated(&self, app: &AppHandle, force_immediate: bool) {
        let hide_gen_opt = {
            let mut st = self.inner.lock().unwrap();
            st.eval_gen = st.eval_gen.wrapping_add(1);
            st.pending_eval_active = false;

            if !st.window_shown && !st.visual_visible {
                return;
            }

            if force_immediate {
                st.hide_gen = st.hide_gen.wrapping_add(1);
                st.window_shown = false;
                st.visual_visible = false;
                st.hover_active = false;
                st.interacting = false;
                st.leave_started_at = None;
                st.ignore_release_at = None;
                st.last_ignore_cursor = true;
                None
            } else {
                if !st.visual_visible {
                    return;
                }
                st.visual_visible = false;
                st.hover_active = false;
                st.interacting = false;
                st.leave_started_at = None;
                st.ignore_release_at = None;
                st.hide_gen = st.hide_gen.wrapping_add(1);
                Some(st.hide_gen)
            }
        };

        let _ = app.emit_to("island", "island:hover", false);
        let _ = app.emit("island:visibility", false);

        if let Some(gen) = hide_gen_opt {
            let ctrl = self.clone();
            let app_clone = app.clone();
            self.rt_handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(HIDE_ANIM_MS)).await;

                let (should_finalize, destroy_now) = {
                    let mut st = ctrl.inner.lock().unwrap();
                    if st.hide_gen != gen || st.visual_visible || st.config_mode == "always" {
                        (false, false)
                    } else {
                        st.window_shown = false;
                        st.last_ignore_cursor = true;
                        (true, st.destroy_on_hide)
                    }
                };

                if should_finalize {
                    if let Some(win) = app_clone.get_webview_window("island") {
                        let _ = win.set_ignore_cursor_events(true);
                        let _ = win.hide();
                        if destroy_now {
                            let _ = win.destroy();
                        }
                    }
                    ctrl.wake.notify_one();
                }
            });
        } else {
            let destroy_now = self.inner.lock().unwrap().destroy_on_hide;
            if let Some(win) = app.get_webview_window("island") {
                let _ = win.set_ignore_cursor_events(true);
                let _ = win.hide();
                if destroy_now {
                    let _ = win.destroy();
                }
            }
            self.wake.notify_one();
        }
    }
}

pub fn position_island_window(app: &AppHandle, island_win: &WebviewWindow) {
    let monitor = app
        .get_webview_window("main")
        .and_then(|m| m.current_monitor().ok().flatten())
        .or_else(|| island_win.primary_monitor().ok().flatten());
    let Some(mon) = monitor else {
        return;
    };

    let mon_pos = mon.position();
    let mon_size = mon.size();
    let scale = mon.scale_factor().max(1.0);

    let _ = island_win.set_size(LogicalSize::new(ISLAND_WIN_W, ISLAND_WIN_H));
    let phys_w = (ISLAND_WIN_W * scale).round() as i32;
    let x = mon_pos.x + (mon_size.width as i32 - phys_w) / 2;
    let y = mon_pos.y + (6.0 * scale).round() as i32;
    let _ = island_win.set_position(PhysicalPosition::new(x, y));
}

async fn run_island_watcher(app: AppHandle, ctrl: IslandController) {
    loop {
        let (window_shown, config_mode, shutting_down) = {
            let st = ctrl.inner.lock().unwrap();
            (st.window_shown, st.config_mode.clone(), st.shutting_down)
        };
        if shutting_down {
            break;
        }

        if !window_shown {
            if config_mode == "on_background" {
                // Lightweight foreground fallback poll in case OS Alt+Tab misses a Focus event
                tokio::select! {
                    _ = ctrl.wake.notified() => continue,
                    _ = tokio::time::sleep(Duration::from_millis(180)) => {}
                }
                let still_hidden = {
                    let st = ctrl.inner.lock().unwrap();
                    !st.window_shown && st.config_mode == "on_background" && !st.pending_eval_active
                };
                if still_hidden
                    && !is_overlay_active(&app)
                    && !is_island_foreground(&app)
                    && (is_main_minimized_or_hidden(&app) || !is_main_actively_focused(&app))
                {
                    ctrl.schedule_background_show(&app);
                }
            } else {
                ctrl.wake.notified().await;
            }
            continue;
        }

        tokio::time::sleep(Duration::from_millis(16)).await;

        // Safety fallback: if main regained OS focus (Alt+Tab back), hide cleanly unless mode == always
        if config_mode == "on_background"
            && !is_main_minimized_or_hidden(&app)
            && is_main_foreground_hwnd(&app)
        {
            ctrl.hide_island_animated(&app, false);
            continue;
        }
        if config_mode == "on_minimize" && !is_main_minimized_or_hidden(&app) {
            ctrl.hide_island_animated(&app, false);
            continue;
        }

        let Some(win) = app.get_webview_window("island") else {
            continue;
        };

        let cursor_logical = read_cursor_in_window_logical(&win);

        let mut emit_hover: Option<bool> = None;
        let mut set_ignore: Option<bool> = None;

        {
            let mut st = ctrl.inner.lock().unwrap();
            if !st.window_shown || !st.visual_visible {
                continue;
            }
            let now = Instant::now();
            if st.toast_until.is_some_and(|t| now >= t) {
                st.toast_until = None;
            }

            let in_collapsed = cursor_logical.is_some_and(|(lx, ly)| {
                if st.toast_until.is_some() {
                    in_centered_rect(lx, ly, TOAST_W, TOAST_H)
                } else {
                    in_centered_rect(lx, ly, COLLAPSED_W, COLLAPSED_H)
                }
            });
            let in_expanded = cursor_logical
                .is_some_and(|(lx, ly)| in_centered_rect(lx, ly, EXPANDED_W, EXPANDED_H));

            let desired_ignore = if st.pinned {
                !(in_expanded || st.interacting)
            } else if !st.hover_active {
                if in_collapsed || st.interacting {
                    st.hover_active = true;
                    st.leave_started_at = None;
                    st.ignore_release_at = None;
                    emit_hover = Some(true);
                    false
                } else if let Some(release_at) = st.ignore_release_at {
                    if now >= release_at {
                        st.ignore_release_at = None;
                        true
                    } else {
                        false
                    }
                } else {
                    true
                }
            } else if in_expanded || st.interacting {
                st.leave_started_at = None;
                st.ignore_release_at = None;
                false
            } else {
                match st.leave_started_at {
                    None => {
                        st.leave_started_at = Some(now);
                    }
                    Some(started) if now.duration_since(started) >= Duration::from_millis(180) => {
                        st.hover_active = false;
                        st.leave_started_at = None;
                        st.ignore_release_at = Some(now + Duration::from_millis(220));
                        emit_hover = Some(false);
                    }
                    Some(_) => {}
                }
                false
            };

            if desired_ignore != st.last_ignore_cursor {
                st.last_ignore_cursor = desired_ignore;
                set_ignore = Some(desired_ignore);
            }
        }

        // Disable click-through BEFORE emitting hover=true so pointer events immediately work
        if let Some(ignore) = set_ignore {
            let _ = win.set_ignore_cursor_events(ignore);
        }
        if let Some(hovered) = emit_hover {
            let _ = app.emit_to("island", "island:hover", hovered);
        }
    }
}

fn ensure_island_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(existing) = app.get_webview_window("island") {
        return Some(existing);
    }

    let url = WebviewUrl::App("island.html".into());
    let mut builder = WebviewWindowBuilder::new(app, "island", url)
        .title("Sonora Dynamic Island")
        .inner_size(ISLAND_WIN_W, ISLAND_WIN_H)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false);

    #[cfg(target_os = "windows")]
    {
        builder = builder.additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disk-cache-size=33554432",
        );
    }

    let win = builder.build().ok()?;

    crate::configure_webview2_lockdown(&win);
    Some(win)
}

fn is_main_minimized_or_hidden(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_minimized().unwrap_or(false) || !w.is_visible().unwrap_or(true))
        .unwrap_or(false)
}

fn is_main_actively_focused(app: &AppHandle) -> bool {
    if is_main_minimized_or_hidden(app) {
        return false;
    }
    // Check OS foreground HWND first so Alt+Tab away from Sonora is detected instantaneously
    #[cfg(target_os = "windows")]
    if foreground_hwnd_val().is_some() {
        if is_main_foreground_hwnd(app) {
            return true;
        }
        // Keep island hidden while user is interacting with Sonora's own login sub-windows
        for label in ["google-login", "spotify-login", "apple-login"] {
            if window_matches_foreground(app, label) {
                return true;
            }
        }
        return false;
    }
    app.get_webview_window("main")
        .and_then(|w| w.is_focused().ok())
        .unwrap_or(false)
}

fn is_overlay_active(app: &AppHandle) -> bool {
    app.get_webview_window("overlay")
        .map(|w| w.is_visible().unwrap_or(false) || w.is_focused().unwrap_or(false))
        .unwrap_or(false)
}

fn is_main_foreground_hwnd(app: &AppHandle) -> bool {
    window_matches_foreground(app, "main")
}

fn is_island_foreground(app: &AppHandle) -> bool {
    window_matches_foreground(app, "island")
}

#[cfg(target_os = "windows")]
fn window_matches_foreground(app: &AppHandle, label: &str) -> bool {
    let Some(fg) = foreground_hwnd_val() else {
        return false;
    };
    app.get_webview_window(label)
        .and_then(|w| w.hwnd().ok())
        .is_some_and(|h| h.0 as isize == fg)
}

#[cfg(not(target_os = "windows"))]
fn window_matches_foreground(_app: &AppHandle, _label: &str) -> bool {
    false
}

#[cfg(target_os = "windows")]
fn foreground_hwnd_val() -> Option<isize> {
    let h = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    let v = h as isize;
    if v == 0 {
        None
    } else {
        Some(v)
    }
}

fn in_centered_rect(lx: f64, ly: f64, rect_w: f64, rect_h: f64) -> bool {
    let left = (ISLAND_WIN_W - rect_w) * 0.5;
    let right = left + rect_w;
    lx >= left && lx <= right && ly >= 0.0 && ly <= rect_h
}

fn read_cursor_in_window_logical(win: &WebviewWindow) -> Option<(f64, f64)> {
    let (gx, gy) = global_cursor_pos()?;
    let pos = win.outer_position().ok()?;
    let scale = win.scale_factor().unwrap_or(1.0).max(1.0);
    Some(((gx - pos.x as f64) / scale, (gy - pos.y as f64) / scale))
}

#[cfg(target_os = "windows")]
fn global_cursor_pos() -> Option<(f64, f64)> {
    let mut pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    let ok = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) };
    if ok != 0 {
        Some((pt.x as f64, pt.y as f64))
    } else {
        None
    }
}

#[cfg(not(target_os = "windows"))]
fn global_cursor_pos() -> Option<(f64, f64)> {
    None
}
