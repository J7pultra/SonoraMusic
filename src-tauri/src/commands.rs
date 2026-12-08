use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::RwLock;

use crate::audio::proxy::{prefetch_next_track, AudioProxyState};
use crate::audio::StreamResolver;
use crate::auth::login_window::open_login_window;
use crate::auth::{clear_session_file, AuthSession, SharedAuth};
use crate::config::{load_queue, save_config, save_queue};
use crate::discord_rpc::{DiscordTrackState, RpcCommand, RpcSender, SharedDiscordStatus};
use crate::innertube::InnerTubeClient;
use crate::models::{
    Album, AppConfig, ArtistProfile, AuthStatus, CacheStats, HomeFeed, HomeSection, LibraryData,
    LyricsData, PersistedQueue, Playlist, SearchResults, SearchSuggestion, Track,
};
use crate::offline::{
    DownloadQueueState, OfflineDownloader, OfflineLibraryResponse, OfflinePlaylistInput,
    OfflineStore,
};
use crate::providers::apple::{start_apple_login as run_apple_login, AppleMusicProvider};
use crate::providers::soundcloud::{start_soundcloud_login as run_soundcloud_login, SoundCloudProvider};
use crate::providers::spotify::{start_spotify_login as run_spotify_login, SpotifyProvider};
use crate::providers::{MusicProvider, ProviderKind};
use crate::system::hardware::HardwareProfile;
use crate::system::island::{IslandController, IslandUiSnapshot};
use crate::system::shortcuts::{hide_overlay_window, register_global_shortcut};
use crate::system::smtc::SharedSmtc;
use crate::system::tray::{update_tray_track, SharedTray};
use crate::taste::engine::now_unix_secs;
use crate::taste::{
    should_send_ytm_playback_tracking, PersonalizedHomePayload, TasteDiscovery, TasteEngine,
    TasteSignalInput,
};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleTokensPayload {
    pub developer_token: String,
    pub media_user_token: String,
    pub storefront: String,
    pub is_premium: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllProviderStatuses {
    pub active_provider: ProviderKind,
    pub youtube: AuthStatus,
    pub spotify: AuthStatus,
    pub apple: AuthStatus,
    pub soundcloud: AuthStatus,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeContinuationPayload {
    pub sections: Vec<HomeSection>,
    pub continuation: Option<String>,
}

pub struct AppState {
    pub auth: SharedAuth,
    pub innertube: InnerTubeClient,
    pub spotify: SpotifyProvider,
    pub apple: AppleMusicProvider,
    pub soundcloud: SoundCloudProvider,
    pub proxy: AudioProxyState,
    pub resolver: StreamResolver,
    pub config: Arc<RwLock<AppConfig>>,
    pub smtc: SharedSmtc,
    pub tray: SharedTray,
    pub discord_tx: RpcSender,
    pub discord_status: SharedDiscordStatus,
    pub offline_store: OfflineStore,
    pub offline_downloader: OfflineDownloader,
    pub island: IslandController,
    pub hardware_profile: HardwareProfile,
    pub taste_engine: TasteEngine,
    pub taste_discovery: TasteDiscovery,
}

pub fn resolve_effective_perf(mode: &str, profile: &HardwareProfile) -> String {
    match mode {
        "normal" => "normal".to_string(),
        "light" => "light".to_string(),
        _ => profile.recommended_mode.clone(),
    }
}

async fn active_provider_kind(state: &AppState) -> ProviderKind {
    let key = state.config.read().await.active_provider.clone();
    ProviderKind::from_key(&key)
}

fn spawn_cold_start(app: &AppHandle, state: &AppState, provider: ProviderKind) {
    let app_c = app.clone();
    let taste_c = state.taste_engine.clone();
    let yt_c = state.innertube.clone();
    let sp_c = state.spotify.clone();
    let ap_c = state.apple.clone();
    let sc_c = state.soundcloud.clone();
    tokio::spawn(async move {
        crate::taste::run_smart_cold_start(provider, taste_c, yt_c, sp_c, ap_c, sc_c, app_c).await;
    });
}

#[tauri::command]
pub async fn get_auth_status(state: State<'_, AppState>) -> Result<AuthStatus, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => {
            let cur = state.spotify.session_state().read().await.clone();
            Ok(AuthStatus {
                authenticated: cur.is_authenticated(),
                account: cur.account,
            })
        }
        ProviderKind::AppleMusic => {
            let cur = state.apple.session_state().read().await.clone();
            Ok(AuthStatus {
                authenticated: cur.is_authenticated(),
                account: cur.account,
            })
        }
        ProviderKind::SoundCloud => Ok(state.soundcloud.auth_status().await),
        ProviderKind::YouTubeMusic => Ok(state.auth.read().await.to_status()),
    }
}

#[tauri::command]
pub async fn refresh_account(app: AppHandle, state: State<'_, AppState>) -> Result<AuthStatus, String> {
    let provider = active_provider_kind(&state).await;
    let res = match provider {
        ProviderKind::Spotify => {
            let _ = state.spotify.fetch_account().await;
            get_auth_status(state.clone()).await
        }
        ProviderKind::AppleMusic => {
            let _ = state.apple.fetch_account().await;
            get_auth_status(state.clone()).await
        }
        ProviderKind::SoundCloud => {
            let _ = state.soundcloud.check_account().await;
            Ok(state.soundcloud.auth_status().await)
        }
        ProviderKind::YouTubeMusic => {
            let _ = state.innertube.fetch_account_info().await;
            Ok(state.auth.read().await.to_status())
        }
    };
    if let Ok(ref status) = res {
        if status.authenticated {
            spawn_cold_start(&app, &state, provider);
        }
    }
    res
}

#[tauri::command]
pub async fn get_all_provider_statuses(
    state: State<'_, AppState>,
) -> Result<AllProviderStatuses, String> {
    let active_provider = active_provider_kind(&state).await;
    let youtube = state.auth.read().await.to_status();
    let spot = state.spotify.session_state().read().await.clone();
    let spotify = AuthStatus {
        authenticated: spot.is_authenticated(),
        account: spot.account,
    };
    let app_s = state.apple.session_state().read().await.clone();
    let apple = AuthStatus {
        authenticated: app_s.is_authenticated(),
        account: app_s.account,
    };
    let soundcloud = state.soundcloud.auth_status().await;
    Ok(AllProviderStatuses {
        active_provider,
        youtube,
        spotify,
        apple,
        soundcloud,
    })
}

#[tauri::command]
pub async fn start_google_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    {
        let mut cfg = state.config.write().await;
        cfg.active_provider = "youtube".to_string();
        let _ = save_config(&cfg);
        let _ = app.emit("config:updated", cfg.clone());
    }
    open_login_window(app, Arc::clone(&state.auth)).await
}

#[tauri::command]
pub async fn start_spotify_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    {
        let mut cfg = state.config.write().await;
        cfg.active_provider = "spotify".to_string();
        let _ = save_config(&cfg);
        let _ = app.emit("config:updated", cfg.clone());
    }
    run_spotify_login(app, state.spotify.clone()).await
}

#[tauri::command]
pub async fn start_apple_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    {
        let mut cfg = state.config.write().await;
        cfg.active_provider = "apple".to_string();
        let _ = save_config(&cfg);
        let _ = app.emit("config:updated", cfg.clone());
    }
    run_apple_login(app, state.apple.clone()).await
}

#[tauri::command]
pub async fn start_soundcloud_login(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    run_soundcloud_login(app, state.soundcloud.clone(), Arc::clone(&state.config)).await
}

#[tauri::command]
pub async fn switch_active_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: ProviderKind,
) -> Result<AuthStatus, String> {
    let updated_cfg = {
        let mut cfg = state.config.write().await;
        cfg.active_provider = provider.as_theme_key().to_string();
        save_config(&cfg)?;
        cfg.clone()
    };
    let _ = app.emit("config:updated", updated_cfg);
    let _ = app.emit("provider:changed", provider);
    let status = get_auth_status(state).await?;
    let _ = app.emit("auth:changed", status.clone());
    Ok(status)
}

#[tauri::command]
pub async fn get_apple_tokens(state: State<'_, AppState>) -> Result<AppleTokensPayload, String> {
    let s = state.apple.session_state().read().await.clone();
    if !s.is_authenticated() {
        return Err("Apple Music no conectado".to_string());
    }
    Ok(AppleTokensPayload {
        developer_token: s.developer_token,
        media_user_token: s.media_user_token,
        storefront: if s.storefront.is_empty() {
            "us".to_string()
        } else {
            s.storefront
        },
        is_premium: s.account.is_some_and(|a| a.is_premium),
    })
}

#[tauri::command]
pub async fn logout(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: Option<ProviderKind>,
) -> Result<(), String> {
    let target = match provider {
        Some(p) => p,
        None => active_provider_kind(&state).await,
    };
    match target {
        ProviderKind::Spotify => {
            state.spotify.clear_session().await?;
        }
        ProviderKind::AppleMusic => {
            state.apple.clear_session().await?;
        }
        ProviderKind::SoundCloud => {
            state.soundcloud.logout().await;
        }
        ProviderKind::YouTubeMusic => {
            clear_session_file()?;
            {
                let mut guard = state.auth.write().await;
                *guard = AuthSession::default();
            }
            state.proxy.resolver.clear_memory_cache().await;
        }
    }
    let _ = state.discord_tx.send(RpcCommand::Clear);
    if target == active_provider_kind(&state).await {
        let empty = AuthStatus {
            authenticated: false,
            account: None,
        };
        let _ = app.emit("auth:changed", empty);
    } else {
        let _ = app.emit("provider:auth_changed", ());
    }
    Ok(())
}

#[tauri::command]
pub async fn get_home(
    state: State<'_, AppState>,
    continuation: Option<String>,
    params: Option<String>,
) -> Result<HomeFeed, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => {
            let sections = state.spotify.get_home().await?;
            Ok(HomeFeed {
                sections,
                continuation: None,
                chips: Vec::new(),
            })
        }
        ProviderKind::AppleMusic => {
            let sections = state.apple.get_home().await?;
            Ok(HomeFeed {
                sections,
                continuation: None,
                chips: Vec::new(),
            })
        }
        ProviderKind::SoundCloud => {
            let sections = state.soundcloud.get_home().await?;
            Ok(HomeFeed {
                sections,
                continuation: None,
                chips: Vec::new(),
            })
        }
        ProviderKind::YouTubeMusic => state.innertube.get_home(continuation, params).await,
    }
}

#[tauri::command]
pub async fn taste_record_signal(
    state: State<'_, AppState>,
    signal: TasteSignalInput,
) -> Result<(), String> {
    let provider = match signal.provider {
        Some(p) => p,
        None => active_provider_kind(&state).await,
    };
    state.taste_engine.record_signal(provider, signal).await;
    Ok(())
}

#[tauri::command]
pub async fn report_playback_event(
    state: State<'_, AppState>,
    video_id: String,
    elapsed_sec: f64,
    duration_sec: f64,
) -> Result<(), String> {
    let provider = active_provider_kind(&state).await;
    let is_premium = state
        .auth
        .read()
        .await
        .account
        .as_ref()
        .map(|a| a.is_premium)
        .unwrap_or(false);
    let sync_enabled = state.config.read().await.sync_playback_history;

    if !should_send_ytm_playback_tracking(provider, is_premium, sync_enabled) {
        return Ok(());
    }

    let passed_threshold = elapsed_sec >= 30.0
        || (duration_sec > 0.0 && duration_sec < 60.0 && elapsed_sec >= duration_sec * 0.5);
    if !passed_threshold {
        return Ok(());
    }

    if let Some((playback_url, watchtime_url)) =
        state.resolver.get_cached_tracking_urls(&video_id).await
    {
        let innertube = state.innertube.clone();
        tokio::spawn(async move {
            if let Some(url) = playback_url {
                let _ = innertube.send_playback_tracking(&url, elapsed_sec).await;
            }
            if let Some(url) = watchtime_url {
                let _ = innertube.send_playback_tracking(&url, elapsed_sec).await;
            }
        });
    }

    Ok(())
}

#[tauri::command]
pub async fn taste_get_personalized_home(
    state: State<'_, AppState>,
    mood_params: Option<String>,
    mood_label: Option<String>,
) -> Result<PersonalizedHomePayload, String> {
    let provider = active_provider_kind(&state).await;
    state
        .taste_discovery
        .generate_personalized_home(
            provider,
            &state.innertube,
            &state.spotify,
            &state.apple,
            &state.soundcloud,
            mood_params,
            mood_label,
        )
        .await
}

#[tauri::command]
pub async fn get_home_continuation(
    state: State<'_, AppState>,
    token: String,
) -> Result<HomeContinuationPayload, String> {
    let provider = active_provider_kind(&state).await;
    if provider != ProviderKind::YouTubeMusic || token.trim().is_empty() {
        return Ok(HomeContinuationPayload {
            sections: Vec::new(),
            continuation: None,
        });
    }
    let mut feed = state.innertube.get_home(Some(token), None).await?;
    let profile = state.taste_engine.snapshot_provider(provider).await;
    let now = now_unix_secs();
    for sec in &mut feed.sections {
        sec.items.retain(|item| {
            let tid = item.video_id.as_deref().unwrap_or(&item.id);
            !profile.is_blocked_at(tid, now)
        });
    }
    feed.sections.retain(|s| !s.items.is_empty());
    Ok(HomeContinuationPayload {
        sections: feed.sections,
        continuation: feed.continuation,
    })
}

#[tauri::command]
pub async fn get_search_suggestions(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<SearchSuggestion>, String> {
    match active_provider_kind(&state).await {
        ProviderKind::YouTubeMusic => state.innertube.get_search_suggestions(&query).await,
        _ => Ok(Vec::new()),
    }
}

#[tauri::command]
pub async fn search_music(
    state: State<'_, AppState>,
    query: String,
    filter: Option<String>,
    continuation: Option<String>,
) -> Result<SearchResults, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => state.spotify.search(&query).await,
        ProviderKind::AppleMusic => state.apple.search(&query).await,
        ProviderKind::SoundCloud => state.soundcloud.search(&query).await,
        ProviderKind::YouTubeMusic => state.innertube.search(&query, filter, continuation).await,
    }
}

#[tauri::command]
pub async fn get_library(state: State<'_, AppState>) -> Result<LibraryData, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => state.spotify.get_library_data().await,
        ProviderKind::AppleMusic => state.apple.get_library_data().await,
        ProviderKind::SoundCloud => state.soundcloud.get_library_data().await,
        ProviderKind::YouTubeMusic => state.innertube.get_library().await,
    }
}

#[tauri::command]
pub async fn get_playlist(
    state: State<'_, AppState>,
    browse_id: String,
    continuation: Option<String>,
) -> Result<Playlist, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => state.spotify.get_playlist(&browse_id).await,
        ProviderKind::AppleMusic => state.apple.get_playlist(&browse_id).await,
        ProviderKind::SoundCloud => state.soundcloud.get_playlist(&browse_id).await,
        ProviderKind::YouTubeMusic => state.innertube.get_playlist(&browse_id, continuation).await,
    }
}

#[tauri::command]
pub async fn get_album(state: State<'_, AppState>, browse_id: String) -> Result<Album, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => state.spotify.get_album(&browse_id).await,
        ProviderKind::AppleMusic => state.apple.get_album(&browse_id).await,
        ProviderKind::SoundCloud => state.soundcloud.get_album(&browse_id).await,
        ProviderKind::YouTubeMusic => state.innertube.get_album(&browse_id).await,
    }
}

#[tauri::command]
pub async fn get_artist(
    state: State<'_, AppState>,
    browse_id: String,
) -> Result<ArtistProfile, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => state.spotify.get_artist(&browse_id).await,
        ProviderKind::AppleMusic => state.apple.get_artist(&browse_id).await,
        ProviderKind::SoundCloud => state.soundcloud.get_artist(&browse_id).await,
        ProviderKind::YouTubeMusic => state.innertube.get_artist(&browse_id).await,
    }
}

#[tauri::command]
pub async fn get_next_queue(
    state: State<'_, AppState>,
    video_id: String,
    playlist_id: Option<String>,
) -> Result<Vec<Track>, String> {
    let kind = active_provider_kind(&state).await;
    match kind {
        ProviderKind::YouTubeMusic => {
            if !state.auth.read().await.is_authenticated() {
                return Ok(Vec::new());
            }
            let (tracks, _) = state
                .innertube
                .get_next_queue(&video_id, playlist_id)
                .await
                .unwrap_or((Vec::new(), None));
            Ok(tracks)
        }
        ProviderKind::Spotify => {
            let Ok(meta) = state.spotify.get_track_info(&video_id).await else {
                return Ok(Vec::new());
            };
            let artist = meta.artists.first().map(|a| a.name.as_str()).unwrap_or("");
            let q = if artist.is_empty() {
                meta.title.clone()
            } else {
                artist.to_string()
            };
            let tracks = state
                .spotify
                .search(&q)
                .await
                .map(|r| r.tracks)
                .unwrap_or_default();
            Ok(tracks
                .into_iter()
                .filter(|t| t.id != video_id)
                .take(15)
                .collect())
        }
        ProviderKind::AppleMusic => {
            let Ok(meta) = state.apple.get_track_info(&video_id).await else {
                return Ok(Vec::new());
            };
            let artist = meta.artists.first().map(|a| a.name.as_str()).unwrap_or("");
            let q = if artist.is_empty() {
                meta.title.clone()
            } else {
                artist.to_string()
            };
            let tracks = state
                .apple
                .search(&q)
                .await
                .map(|r| r.tracks)
                .unwrap_or_default();
            Ok(tracks
                .into_iter()
                .filter(|t| t.id != video_id)
                .take(15)
                .collect())
        }
        ProviderKind::SoundCloud => {
            let Ok(meta) = state.soundcloud.get_track_info(&video_id).await else {
                return Ok(Vec::new());
            };
            let artist = meta.artists.first().map(|a| a.name.as_str()).unwrap_or("");
            let q = if artist.is_empty() {
                meta.title.clone()
            } else {
                artist.to_string()
            };
            let tracks = state
                .soundcloud
                .search(&q)
                .await
                .map(|r| r.tracks)
                .unwrap_or_default();
            Ok(tracks
                .into_iter()
                .filter(|t| t.id != video_id)
                .take(15)
                .collect())
        }
    }
}

#[tauri::command]
pub async fn get_lyrics(
    state: State<'_, AppState>,
    video_id: String,
    title: String,
    artist: String,
    duration_seconds: Option<u64>,
) -> Result<LyricsData, String> {
    if let Some(offline_lyrics) = state.offline_store.get_offline_lyrics(&video_id).await {
        return Ok(offline_lyrics);
    }
    let kind = active_provider_kind(&state).await;
    let lookup_id = if kind == ProviderKind::YouTubeMusic && state.auth.read().await.is_authenticated() {
        video_id
    } else {
        String::new()
    };
    state
        .innertube
        .get_lyrics(&lookup_id, &title, &artist, duration_seconds)
        .await
}

#[tauri::command]
pub async fn set_like_status(
    state: State<'_, AppState>,
    video_id: String,
    status: String,
) -> Result<(), String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => state.spotify.set_like_track(&video_id, status == "LIKE").await,
        ProviderKind::AppleMusic => Ok(()),
        ProviderKind::SoundCloud => {
            state
                .soundcloud
                .set_like_track(&video_id, status == "LIKE")
                .await
        }
        ProviderKind::YouTubeMusic => state.innertube.set_like_status(&video_id, &status).await,
    }
}

#[tauri::command]
pub async fn create_playlist(
    state: State<'_, AppState>,
    name: String,
    description: Option<String>,
    is_public: Option<bool>,
) -> Result<Playlist, String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => {
            state
                .spotify
                .create_playlist(&name, description.as_deref(), is_public.unwrap_or(false))
                .await
        }
        _ => Err("La creación de playlists solo está disponible en Spotify por ahora".to_string()),
    }
}

#[tauri::command]
pub async fn add_tracks_to_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    track_ids: Vec<String>,
) -> Result<(), String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => {
            state
                .spotify
                .add_tracks_to_playlist(&playlist_id, &track_ids)
                .await
        }
        _ => Err("La edición de playlists solo está disponible en Spotify por ahora".to_string()),
    }
}

#[tauri::command]
pub async fn remove_tracks_from_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
    track_ids: Vec<String>,
) -> Result<(), String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => {
            state
                .spotify
                .remove_tracks_from_playlist(&playlist_id, &track_ids)
                .await
        }
        _ => Err("La edición de playlists solo está disponible en Spotify por ahora".to_string()),
    }
}

#[tauri::command]
pub async fn update_playlist_details(
    state: State<'_, AppState>,
    playlist_id: String,
    name: String,
    description: Option<String>,
) -> Result<(), String> {
    match active_provider_kind(&state).await {
        ProviderKind::Spotify => {
            state
                .spotify
                .update_playlist_details(&playlist_id, &name, description.as_deref())
                .await
        }
        _ => Err("La edición de playlists solo está disponible en Spotify por ahora".to_string()),
    }
}

#[tauri::command]
pub async fn get_stream_base_url(state: State<'_, AppState>) -> Result<String, String> {
    Ok(format!("http://127.0.0.1:{}/stream", state.proxy.port))
}

#[tauri::command]
pub async fn get_track_duration(
    state: State<'_, AppState>,
    video_id: String,
) -> Result<Option<f64>, String> {
    Ok(state
        .proxy
        .resolver
        .resolve(&video_id)
        .await
        .ok()
        .and_then(|r| r.approx_duration_seconds))
}

#[tauri::command]
pub async fn get_track_quality_badge(
    state: State<'_, AppState>,
    video_id: String,
    provider: Option<ProviderKind>,
) -> Result<Option<String>, String> {
    let lib = state.offline_store.get_library().await;
    if lib.tracks.iter().any(|t| t.id == video_id) {
        return Ok(Some("OFFLINE".to_string()));
    }

    let kind = match provider {
        Some(p) => p,
        None => active_provider_kind(&state).await,
    };

    if let Some(actual_badge) = state.proxy.get_recorded_quality(kind, &video_id).await {
        return Ok(Some(actual_badge));
    }

    match kind {
        ProviderKind::Spotify => {
            return Ok(Some("160K OPUS".to_string()));
        }
        ProviderKind::AppleMusic => {
            let s = state.apple.session_state().read().await.clone();
            if s.is_authenticated() && s.account.as_ref().is_some_and(|a| a.is_premium) {
                return Ok(Some("256K AAC".to_string()));
            }
            return Ok(Some("160K OPUS".to_string()));
        }
        ProviderKind::SoundCloud => {
            if let Ok(info) = state.soundcloud.resolve_stream_info(&video_id).await {
                let badge = match info {
                    crate::providers::soundcloud::SoundCloudStreamInfo::SnipFallback { .. } => {
                        "160K OPUS".to_string()
                    }
                    crate::providers::soundcloud::SoundCloudStreamInfo::DirectProgressive {
                        quality_badge,
                        ..
                    }
                    | crate::providers::soundcloud::SoundCloudStreamInfo::Hls {
                        quality_badge,
                        ..
                    } => quality_badge,
                };
                return Ok(Some(badge));
            }
            return Ok(Some("128K MP3".to_string()));
        }
        ProviderKind::YouTubeMusic => {
            if state.auth.read().await.is_authenticated() {
                if let Ok(r) = state.proxy.resolver.resolve(&video_id).await {
                    return Ok(Some(r.quality_badge.to_ascii_uppercase()));
                }
            }
            return Ok(Some("160K OPUS".to_string()));
        }
    }
}

#[tauri::command]
pub async fn prefetch_track(state: State<'_, AppState>, video_id: String) -> Result<(), String> {
    let kind = active_provider_kind(&state).await;
    let proxy = state.proxy.clone();
    let spotify = state.spotify.clone();
    let apple = state.apple.clone();
    let soundcloud = state.soundcloud.clone();
    tokio::spawn(async move {
        match kind {
            ProviderKind::YouTubeMusic => prefetch_next_track(proxy, video_id).await,
            ProviderKind::Spotify => {
                if let Ok(meta) = spotify.get_track_info(&video_id).await {
                    let q = crate::audio::BridgeTrackQuery::from_track(&meta);
                    crate::audio::proxy::prefetch_bridge_track(proxy, q).await;
                }
            }
            ProviderKind::AppleMusic => {
                if let Ok(meta) = apple.get_track_info(&video_id).await {
                    let q = crate::audio::BridgeTrackQuery::from_track(&meta);
                    crate::audio::proxy::prefetch_bridge_track(proxy, q).await;
                }
            }
            ProviderKind::SoundCloud => {
                if let Ok(meta) = soundcloud.get_track_info(&video_id).await {
                    let q = crate::audio::BridgeTrackQuery::from_track(&meta);
                    crate::audio::proxy::prefetch_bridge_track(proxy, q).await;
                }
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn prefetch_upcoming_tracks(
    state: State<'_, AppState>,
    tracks: Vec<Track>,
) -> Result<(), String> {
    if tracks.is_empty() {
        return Ok(());
    }
    let kind = active_provider_kind(&state).await;
    let proxy = state.proxy.clone();
    let limited: Vec<Track> = tracks.into_iter().take(3).collect();

    tokio::spawn(async move {
        if kind == ProviderKind::YouTubeMusic {
            if let Some(first) = limited.first() {
                prefetch_next_track(proxy.clone(), first.id.clone()).await;
            }
            if proxy.bridge.is_level1_circuit_open() && !proxy.innertube.auth().read().await.is_authenticated() {
                let ids: Vec<String> = limited.iter().map(|t| t.id.clone()).collect();
                let _ = proxy.bridge.resolve_ytdlp_batch_urls(&ids).await;
            }
            return;
        }

        let queries: Vec<crate::audio::BridgeTrackQuery> = limited
            .iter()
            .map(crate::audio::BridgeTrackQuery::from_track)
            .collect();
        crate::audio::proxy::prefetch_upcoming_bridge_tracks(proxy, queries).await;
    });
    Ok(())
}

#[tauri::command]
pub async fn get_audio_candidates(
    state: State<'_, AppState>,
    provider: Option<ProviderKind>,
    track_id: String,
) -> Result<Vec<crate::audio::AudioVersionCandidate>, String> {
    let kind = match provider {
        Some(p) => p,
        None => active_provider_kind(&state).await,
    };
    let track = match kind {
        ProviderKind::Spotify => state.spotify.get_track_info(&track_id).await?,
        ProviderKind::AppleMusic => state.apple.get_track_info(&track_id).await?,
        ProviderKind::SoundCloud => state.soundcloud.get_track_info(&track_id).await?,
        ProviderKind::YouTubeMusic => Track {
            id: track_id.clone(),
            provider: ProviderKind::YouTubeMusic,
            ..Default::default()
        },
    };
    let q = crate::audio::BridgeTrackQuery::from_track(&track);
    Ok(state.proxy.bridge.get_audio_candidates(&q).await)
}

#[tauri::command]
pub async fn set_audio_match_override(
    state: State<'_, AppState>,
    provider: Option<ProviderKind>,
    track_id: String,
    candidate: crate::audio::AudioVersionCandidate,
) -> Result<(), String> {
    let kind = match provider {
        Some(p) => p,
        None => active_provider_kind(&state).await,
    };
    let q = crate::audio::BridgeTrackQuery {
        provider: kind,
        track_id,
        title: candidate.title.clone(),
        artist: candidate.artist.clone(),
        album: None,
        duration_secs: candidate.duration_secs,
        isrc: None,
    };
    state
        .proxy
        .bridge
        .set_audio_match_override(&q, &candidate)
        .await
}

#[tauri::command]
pub async fn sync_playback_state(
    state: State<'_, AppState>,
    track: Option<Track>,
    is_playing: bool,
    position_seconds: f64,
) -> Result<(), String> {
    match track {
        Some(t) => {
            let artist_str = t
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let album_str = t
                .album
                .as_ref()
                .map(|a| a.name.as_str())
                .unwrap_or("");
            let duration_secs = t.duration_seconds.map(|d| d as f64);

            if let Ok(mut smtc) = state.smtc.lock() {
                smtc.update_metadata(
                    &t.title,
                    &artist_str,
                    album_str,
                    &t.thumbnail_url,
                    duration_secs,
                );
                smtc.update_playback(is_playing, position_seconds);
            }

            update_tray_track(&state.tray, &t.title, &artist_str, is_playing);

            let _ = state.discord_tx.send(RpcCommand::UpdateTrack(DiscordTrackState {
                video_id: t.id.clone(),
                title: t.title.clone(),
                artist: if artist_str.is_empty() {
                    t.provider.display_name().to_string()
                } else {
                    artist_str
                },
                album: album_str.to_string(),
                cover_url: t.thumbnail_url.clone(),
                duration_seconds: duration_secs,
                position_seconds,
                is_playing,
                provider: t.provider,
                provider_uri: t.provider_uri.clone(),
            }));
        }
        None => {
            if let Ok(mut smtc) = state.smtc.lock() {
                smtc.set_stopped();
            }
            update_tray_track(&state.tray, "", "", false);
            let _ = state.discord_tx.send(RpcCommand::Clear);
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> Result<AppConfig, String> {
    Ok(state.config.read().await.clone())
}

#[tauri::command]
pub async fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: AppConfig,
) -> Result<AppConfig, String> {
    let prev = state.config.read().await.clone();
    save_config(&config)?;
    {
        let mut guard = state.config.write().await;
        *guard = config.clone();
    }

    if prev.audio_quality != config.audio_quality {
        state.proxy.resolver.clear_memory_cache().await;
    }
    if prev.cache_max_mb != config.cache_max_mb {
        state.proxy.cache.enforce_lru().await;
    }
    if prev.discord_enabled != config.discord_enabled {
        let _ = state
            .discord_tx
            .send(RpcCommand::SetEnabled(config.discord_enabled));
    }
    if prev.discord_client_id != config.discord_client_id {
        let _ = state
            .discord_tx
            .send(RpcCommand::SetClientId(config.discord_client_id.clone()));
    }
    if prev.global_shortcut != config.global_shortcut {
        register_global_shortcut(&app, &config.global_shortcut)?;
    }
    if prev.dynamic_island_mode != config.dynamic_island_mode
        || prev.dynamic_island_pinned != config.dynamic_island_pinned
    {
        state.island.update_config_mode(
            &app,
            config.dynamic_island_mode.clone(),
            config.dynamic_island_pinned,
        );
    }
    if prev.performance_mode != config.performance_mode {
        let eff = resolve_effective_perf(&config.performance_mode, &state.hardware_profile);
        state
            .island
            .update_perf_mode(&app, &eff, state.hardware_profile.total_ram_gb);
        let _ = app.emit("perf:changed", eff);
    }
    let _ = app.emit("config:updated", config.clone());

    Ok(config)
}

#[tauri::command]
pub async fn get_hardware_profile(state: State<'_, AppState>) -> Result<HardwareProfile, String> {
    Ok(state.hardware_profile.clone())
}

#[tauri::command]
pub async fn set_performance_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    mode: String,
) -> Result<AppConfig, String> {
    let normalized = match mode.trim().to_ascii_lowercase().as_str() {
        "normal" => "normal".to_string(),
        "light" => "light".to_string(),
        _ => "auto".to_string(),
    };

    let updated = {
        let mut guard = state.config.write().await;
        guard.performance_mode = normalized.clone();
        save_config(&guard)?;
        guard.clone()
    };

    let eff = resolve_effective_perf(&updated.performance_mode, &state.hardware_profile);
    state
        .island
        .update_perf_mode(&app, &eff, state.hardware_profile.total_ram_gb);
    let _ = app.emit("perf:changed", eff);
    let _ = app.emit("config:updated", updated.clone());
    Ok(updated)
}

#[tauri::command]
pub async fn get_cache_stats(state: State<'_, AppState>) -> Result<CacheStats, String> {
    Ok(state.proxy.cache.stats().await)
}

#[tauri::command]
pub async fn clear_audio_cache(state: State<'_, AppState>) -> Result<CacheStats, String> {
    state.proxy.cache.clear().await?;
    state.proxy.bridge.clear_caches().await;
    Ok(state.proxy.cache.stats().await)
}

#[tauri::command]
pub async fn get_persisted_queue() -> Result<PersistedQueue, String> {
    Ok(load_queue())
}

#[tauri::command]
pub async fn save_persisted_queue(queue: PersistedQueue) -> Result<(), String> {
    save_queue(&queue)
}

#[tauri::command]
pub async fn hide_overlay(app: AppHandle) -> Result<(), String> {
    hide_overlay_window(&app);
    Ok(())
}

#[tauri::command]
pub async fn show_main_window(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    state.island.sync_for_main_window(&app);
    Ok(())
}

#[tauri::command]
pub async fn set_island_interacting(
    state: State<'_, AppState>,
    interacting: bool,
) -> Result<(), String> {
    state.island.set_interacting(interacting);
    Ok(())
}

#[tauri::command]
pub async fn set_island_pinned(
    app: AppHandle,
    state: State<'_, AppState>,
    pinned: bool,
) -> Result<AppConfig, String> {
    let updated = {
        let mut guard = state.config.write().await;
        guard.dynamic_island_pinned = pinned;
        guard.clone()
    };
    save_config(&updated)?;
    state.island.set_pinned(&app, pinned);
    let _ = app.emit("config:updated", updated.clone());
    Ok(updated)
}

#[tauri::command]
pub async fn notify_island_toast(
    state: State<'_, AppState>,
    duration_ms: Option<u64>,
) -> Result<(), String> {
    state
        .island
        .trigger_toast(duration_ms.unwrap_or(2800).clamp(500, 6000));
    Ok(())
}

#[tauri::command]
pub async fn get_island_state(state: State<'_, AppState>) -> Result<IslandUiSnapshot, String> {
    Ok(state.island.snapshot())
}

#[tauri::command]
pub async fn overlay_play_track(app: AppHandle, track: Track) -> Result<(), String> {
    let _ = app.emit_to("main", "overlay:play-track", track);
    hide_overlay_window(&app);
    Ok(())
}

#[tauri::command]
pub async fn overlay_queue_track(app: AppHandle, track: Track) -> Result<(), String> {
    let _ = app.emit_to("main", "overlay:queue-track", track);
    hide_overlay_window(&app);
    Ok(())
}

#[tauri::command]
pub async fn get_discord_status(state: State<'_, AppState>) -> Result<String, String> {
    Ok(state.discord_status.read().await.clone())
}

#[tauri::command]
pub async fn offline_download_track(
    app: AppHandle,
    state: State<'_, AppState>,
    track: Track,
) -> Result<DownloadQueueState, String> {
    Ok(state.offline_downloader.enqueue_track(&app, track).await)
}

#[tauri::command]
pub async fn offline_download_playlist(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist: OfflinePlaylistInput,
    tracks: Vec<Track>,
) -> Result<DownloadQueueState, String> {
    state
        .offline_downloader
        .enqueue_playlist(&app, playlist, tracks)
        .await
}

#[tauri::command]
pub async fn offline_pause_queue(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DownloadQueueState, String> {
    Ok(state.offline_downloader.pause(&app).await)
}

#[tauri::command]
pub async fn offline_resume_queue(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DownloadQueueState, String> {
    Ok(state.offline_downloader.resume(&app).await)
}

#[tauri::command]
pub async fn offline_cancel_track(
    app: AppHandle,
    state: State<'_, AppState>,
    video_id: String,
) -> Result<DownloadQueueState, String> {
    Ok(state
        .offline_downloader
        .cancel_track(&app, &video_id)
        .await)
}

#[tauri::command]
pub async fn offline_clear_queue(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DownloadQueueState, String> {
    Ok(state.offline_downloader.clear_queue(&app).await)
}

#[tauri::command]
pub async fn offline_delete_track(
    app: AppHandle,
    state: State<'_, AppState>,
    video_id: String,
) -> Result<OfflineLibraryResponse, String> {
    state.offline_store.delete_track(&video_id).await?;
    let lib = state.offline_store.get_library().await;
    let _ = app.emit("offline:library_updated", lib.clone());
    Ok(lib)
}

#[tauri::command]
pub async fn offline_delete_playlist(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist_id: String,
    delete_tracks: bool,
) -> Result<OfflineLibraryResponse, String> {
    state
        .offline_store
        .delete_playlist(&playlist_id, delete_tracks)
        .await?;
    let lib = state.offline_store.get_library().await;
    let _ = app.emit("offline:library_updated", lib.clone());
    Ok(lib)
}

#[tauri::command]
pub async fn offline_clear_all(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<OfflineLibraryResponse, String> {
    let _ = state.offline_downloader.clear_queue(&app).await;
    state.offline_store.clear_all().await?;
    let lib = state.offline_store.get_library().await;
    let _ = app.emit("offline:library_updated", lib.clone());
    Ok(lib)
}

#[tauri::command]
pub async fn offline_get_library(
    state: State<'_, AppState>,
) -> Result<OfflineLibraryResponse, String> {
    Ok(state.offline_store.get_library().await)
}

#[tauri::command]
pub async fn offline_get_queue_state(
    state: State<'_, AppState>,
) -> Result<DownloadQueueState, String> {
    Ok(state.offline_downloader.get_queue_state().await)
}

#[tauri::command]
pub fn get_app_version() -> String {
    crate::updater::CURRENT_VERSION.to_string()
}

#[tauri::command]
pub async fn check_for_updates() -> Result<crate::updater::UpdateInfo, String> {
    crate::updater::check_for_updates().await
}

#[tauri::command]
pub async fn download_and_install_update(
    app: AppHandle,
    info: crate::updater::UpdateInfo,
) -> Result<(), String> {
    let path = crate::updater::download_and_verify(&app, &info).await?;
    let _ = app.emit(
        "update:progress",
        crate::updater::UpdateProgressPayload {
            stage: "installing".to_string(),
            downloaded_bytes: info.asset_size,
            total_bytes: info.asset_size,
            percent: 100.0,
        },
    );
    crate::updater::launch_silent_installer(&path)?;
    let app_exit = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        crate::shutdown_app(&app_exit);
    });
    Ok(())
}
