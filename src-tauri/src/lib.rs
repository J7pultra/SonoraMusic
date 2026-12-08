pub mod audio;
pub mod auth;
pub mod commands;
pub mod config;
pub mod discord_rpc;
pub mod innertube;
pub mod logger;
pub mod models;
pub mod offline;
pub mod providers;
pub mod system;
pub mod taste;
pub mod updater;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tokio::sync::RwLock;

use crate::audio::{start_audio_proxy, AnonymousAudioBridge, AudioCache, StreamResolver};
use crate::auth::load_session;
use crate::commands::AppState;
use crate::config::load_config;
use crate::discord_rpc::{spawn_discord_worker, RpcCommand};
use crate::innertube::InnerTubeClient;
use crate::offline::{OfflineDownloader, OfflineStore};
use crate::providers::apple::{load_apple_session, AppleMusicProvider};
use crate::providers::soundcloud::SoundCloudProvider;
use crate::providers::spotify::{load_spotify_session, SpotifyProvider};
use crate::system::hardware::detect_hardware_profile;
use crate::system::island::IslandController;
use crate::system::shortcuts::register_global_shortcut;
use crate::system::smtc::SmtcManager;
use crate::system::tray::{setup_tray, SharedTray};
use crate::taste::{TasteDiscovery, TasteEngine};

static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub fn shutdown_app(app: &AppHandle) {
    if SHUTTING_DOWN.swap(true, Ordering::SeqCst) {
        return;
    }

    let _ = app.emit("app:shutdown", ());

    if let Some(st) = app.try_state::<AppState>() {
        st.island.shutdown(app);
        st.offline_downloader.shutdown();
        st.proxy.bridge.shutdown_potoken(app);
        let _ = st.discord_tx.send(RpcCommand::Shutdown);
        if let Ok(mut smtc) = st.smtc.lock() {
            smtc.set_stopped();
        }
    }

    for label in [
        "island",
        "overlay",
        "potoken-worker",
        "google-login",
        "google-refresh",
        "spotify-login",
        "spotify-refresh",
        "apple-login",
        "soundcloud-login",
    ] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.hide();
            let _ = w.destroy();
        }
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
    }
    let _ = app.remove_tray_by_id("sonora-tray");

    app.exit(0);
}

#[cfg(target_os = "windows")]
pub(crate) fn configure_webview2_lockdown(win: &tauri::WebviewWindow) {
    let _ = win.with_webview(|webview| {
        #[cfg(not(debug_assertions))]
        unsafe {
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(settings) = core.Settings() {
                    let _ = settings.SetAreDefaultContextMenusEnabled(false);
                    let _ = settings.SetAreDevToolsEnabled(false);
                    let _ = settings.SetIsStatusBarEnabled(false);
                }
            }
        }
        #[cfg(debug_assertions)]
        let _ = webview;
    });
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn configure_webview2_lockdown(_win: &tauri::WebviewWindow) {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let initial_config = load_config();
    let _ = crate::config::cleanup_legacy_spotify_cache();
    let initial_session = load_session();

    let shared_config = Arc::new(RwLock::new(initial_config.clone()));
    let shared_auth = Arc::new(RwLock::new(initial_session));
    let innertube = InnerTubeClient::new(Arc::clone(&shared_auth));

    let shared_spotify = Arc::new(RwLock::new(load_spotify_session()));
    let spotify_provider = SpotifyProvider::new(shared_spotify);

    let shared_apple = Arc::new(RwLock::new(load_apple_session()));
    let apple_provider = AppleMusicProvider::new(shared_apple);

    let soundcloud_provider = SoundCloudProvider::new();

    let resolver = StreamResolver::new(innertube.clone(), Arc::clone(&shared_config));
    let cache = AudioCache::new(Arc::clone(&shared_config));
    let bridge = AnonymousAudioBridge::new(cache.clone());
    let offline_store = OfflineStore::new().expect("Failed initializing offline storage");
    let taste_engine = TasteEngine::load_default();
    let taste_discovery = TasteDiscovery::new(taste_engine.clone());

    let rt = tokio::runtime::Runtime::new().expect("Failed creating Tokio runtime");
    let rt_handle = rt.handle().clone();
    let proxy_state = rt
        .block_on(start_audio_proxy(
            resolver.clone(),
            cache,
            offline_store.clone(),
            spotify_provider.clone(),
            apple_provider.clone(),
            soundcloud_provider.clone(),
            innertube.clone(),
            bridge.clone(),
        ))
        .expect("Failed starting local audio proxy");

    // Keep the runtime alive in a background thread for axum + discord worker
    std::thread::spawn(move || {
        rt.block_on(std::future::pending::<()>());
    });

    let shared_tray: SharedTray = Arc::new(Mutex::new(None));

    let config_for_close = Arc::clone(&shared_config);

    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(move |app| {
            let app_handle = app.handle().clone();

            if let Some(main_win) = app.get_webview_window("main") {
                if initial_config.start_minimized {
                    let _ = main_win.hide();
                }

                let smtc = SmtcManager::init(&main_win, app_handle.clone());
                let shared_smtc = Arc::new(Mutex::new(smtc));

                let _ = setup_tray(&app_handle, Arc::clone(&shared_tray));
                let _ = register_global_shortcut(&app_handle, &initial_config.global_shortcut);

                let (discord_tx, discord_status) = {
                    let _guard = rt_handle.enter();
                    spawn_discord_worker(
                        app_handle.clone(),
                        initial_config.discord_enabled,
                        initial_config.discord_client_id.clone(),
                    )
                };

                let offline_downloader = OfflineDownloader::spawn(
                    app_handle.clone(),
                    offline_store.clone(),
                    resolver.clone(),
                    innertube.clone(),
                    spotify_provider.clone(),
                    apple_provider.clone(),
                    soundcloud_provider.clone(),
                    bridge.clone(),
                    rt_handle.clone(),
                );

                let island = IslandController::spawn(
                    app_handle.clone(),
                    &rt_handle,
                    initial_config.dynamic_island_mode.clone(),
                    initial_config.dynamic_island_pinned,
                );

                let hardware_profile = detect_hardware_profile();
                let eff_perf = crate::commands::resolve_effective_perf(
                    &initial_config.performance_mode,
                    &hardware_profile,
                );
                island.update_perf_mode(&app_handle, &eff_perf, hardware_profile.total_ram_gb);

                configure_webview2_lockdown(&main_win);
                innertube.set_app_handle(app_handle.clone());
                spotify_provider.set_app_handle(app_handle.clone());
                bridge.set_app_handle(app_handle.clone());

                app.manage(AppState {
                    auth: Arc::clone(&shared_auth),
                    innertube: innertube.clone(),
                    spotify: spotify_provider.clone(),
                    apple: apple_provider.clone(),
                    soundcloud: soundcloud_provider.clone(),
                    proxy: proxy_state.clone(),
                    resolver: resolver.clone(),
                    config: Arc::clone(&shared_config),
                    smtc: shared_smtc,
                    tray: Arc::clone(&shared_tray),
                    discord_tx: discord_tx.clone(),
                    discord_status,
                    offline_store: offline_store.clone(),
                    offline_downloader,
                    island: island.clone(),
                    hardware_profile,
                    taste_engine: taste_engine.clone(),
                    taste_discovery: taste_discovery.clone(),
                });

                island.sync_for_main_window(&app_handle);

                // Non-blocking Smart Cold-Start on startup for active provider
                {
                    let boot_app = app_handle.clone();
                    let boot_provider = crate::providers::ProviderKind::from_key(&initial_config.active_provider);
                    let boot_taste = taste_engine.clone();
                    let boot_yt = innertube.clone();
                    let boot_sp = spotify_provider.clone();
                    let boot_ap = apple_provider.clone();
                    let boot_sc = soundcloud_provider.clone();
                    rt_handle.spawn(async move {
                        crate::taste::run_smart_cold_start(
                            boot_provider,
                            boot_taste,
                            boot_yt,
                            boot_sp,
                            boot_ap,
                            boot_sc,
                            boot_app,
                        )
                        .await;
                    });
                }

                // Pre-warm yt-dlp binary quietly 500ms after boot (zero UI impact)
                {
                    let warm_http = proxy_state.bridge.http().clone();
                    rt_handle.spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        let _ = crate::offline::ytdlp::ensure_ytdlp_binary(&warm_http).await;
                    });
                }

                // Automatic background GitHub Releases update check on startup
                {
                    let upd_app = app_handle.clone();
                    rt_handle.spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
                        if let Ok(info) = crate::updater::check_for_updates().await {
                            if info.available {
                                let _ = upd_app.emit("update:available", info);
                            }
                        }
                    });
                }

                // Safety fallback: ensure main window never stays invisible if frontend boot is slow
                if !initial_config.start_minimized {
                    let fallback_app = app_handle.clone();
                    rt_handle.spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
                        if let Some(w) = fallback_app.get_webview_window("main") {
                            if !w.is_visible().unwrap_or(true) {
                                let _ = w.show();
                            }
                        }
                    });
                }
            }

            Ok(())
        })
        .on_window_event(move |window, event| {
            if window.label() == "main" {
                match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        let should_hide = config_for_close
                            .try_read()
                            .map(|c| c.close_to_tray)
                            .unwrap_or(false);
                        if should_hide {
                            api.prevent_close();
                            let _ = window.hide();
                            if let Some(st) = window.app_handle().try_state::<AppState>() {
                                st.island.sync_for_main_window(window.app_handle());
                            }
                        } else {
                            api.prevent_close();
                            shutdown_app(window.app_handle());
                        }
                    }
                    WindowEvent::Resized(_) | WindowEvent::Focused(_) => {
                        if let Some(st) = window.app_handle().try_state::<AppState>() {
                            st.island.sync_for_main_window(window.app_handle());
                        }
                    }
                    _ => {}
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_auth_status,
            commands::refresh_account,
            commands::get_all_provider_statuses,
            commands::start_google_login,
            commands::start_spotify_login,
            commands::start_apple_login,
            commands::start_soundcloud_login,
            commands::switch_active_provider,
            commands::get_apple_tokens,
            commands::logout,
            commands::get_home,
            commands::taste_record_signal,
            commands::report_playback_event,
            commands::taste_get_personalized_home,
            commands::get_home_continuation,
            commands::get_search_suggestions,
            commands::search_music,
            commands::get_library,
            commands::get_playlist,
            commands::get_album,
            commands::get_artist,
            commands::get_next_queue,
            commands::get_lyrics,
            commands::set_like_status,
            commands::create_playlist,
            commands::add_tracks_to_playlist,
            commands::remove_tracks_from_playlist,
            commands::update_playlist_details,
            commands::get_stream_base_url,
            commands::get_track_duration,
            commands::get_track_quality_badge,
            commands::prefetch_track,
            commands::prefetch_upcoming_tracks,
            commands::get_audio_candidates,
            commands::set_audio_match_override,
            commands::sync_playback_state,
            commands::get_config,
            commands::update_config,
            commands::get_hardware_profile,
            commands::set_performance_mode,
            commands::get_cache_stats,
            commands::clear_audio_cache,
            commands::get_persisted_queue,
            commands::save_persisted_queue,
            commands::hide_overlay,
            commands::show_main_window,
            commands::set_island_interacting,
            commands::set_island_pinned,
            commands::notify_island_toast,
            commands::get_island_state,
            commands::overlay_play_track,
            commands::overlay_queue_track,
            commands::get_discord_status,
            commands::offline_download_track,
            commands::offline_download_playlist,
            commands::offline_pause_queue,
            commands::offline_resume_queue,
            commands::offline_cancel_track,
            commands::offline_clear_queue,
            commands::offline_delete_track,
            commands::offline_delete_playlist,
            commands::offline_clear_all,
            commands::offline_get_library,
            commands::offline_get_queue_state,
            commands::get_app_version,
            commands::check_for_updates,
            commands::download_and_install_update,
        ])
        .run(tauri::generate_context!())
        .expect("Error running Sonora Tauri application");
}
