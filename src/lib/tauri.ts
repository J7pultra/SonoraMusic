import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Album,
  AllProviderStatuses,
  AppConfig,
  AppleTokensPayload,
  ArtistProfile,
  AudioVersionCandidate,
  AuthStatus,
  CacheStats,
  DownloadProgressEvent,
  DownloadQueueState,
  EffectivePerfMode,
  HardwareProfile,
  HomeContinuationPayload,
  HomeFeed,
  IslandRemoteAction,
  IslandSyncState,
  IslandUiSnapshot,
  LibraryData,
  LyricsData,
  OfflineErrorEvent,
  OfflineLibraryResponse,
  OfflinePlaylistInput,
  PerformanceMode,
  PersistedQueue,
  PersonalizedHomePayload,
  Playlist,
  ProviderKind,
  RawProviderKind,
  SearchResults,
  SearchSuggestion,
  SmtcEventPayload,
  TasteSignalInput,
  ThemeKind,
  Track,
  UpdateInfo,
  UpdateProgress,
} from "../types/music";

export const api = {
  getAuthStatus: () => invoke<AuthStatus>("get_auth_status"),
  getAllProviderStatuses: () =>
    invoke<AllProviderStatuses>("get_all_provider_statuses"),
  refreshAccount: () => invoke<AuthStatus>("refresh_account"),
  startGoogleLogin: () => invoke<void>("start_google_login"),
  startSpotifyLogin: () => invoke<void>("start_spotify_login"),
  startAppleLogin: () => invoke<void>("start_apple_login"),
  startSoundcloudLogin: () => invoke<void>("start_soundcloud_login"),
  switchActiveProvider: (provider: ProviderKind) =>
    invoke<AuthStatus>("switch_active_provider", { provider }),
  getAppleTokens: () => invoke<AppleTokensPayload>("get_apple_tokens"),
  logout: (provider?: ProviderKind) =>
    invoke<void>("logout", { provider: provider ?? null }),

  getAppVersion: () => invoke<string>("get_app_version"),
  checkForUpdates: () => invoke<UpdateInfo>("check_for_updates"),
  downloadAndInstallUpdate: (info: UpdateInfo) =>
    invoke<void>("download_and_install_update", { info }),

  getHome: (continuation?: string | null, params?: string | null) =>
    invoke<HomeFeed>("get_home", {
      continuation: continuation ?? null,
      params: params ?? null,
    }),

  tasteGetPersonalizedHome: (
    moodParams?: string | null,
    moodLabel?: string | null,
  ) =>
    invoke<PersonalizedHomePayload>("taste_get_personalized_home", {
      moodParams: moodParams ?? null,
      moodLabel: moodLabel ?? null,
    }),

  getHomeContinuation: (token: string) =>
    invoke<HomeContinuationPayload>("get_home_continuation", { token }),

  tasteRecordSignal: (signal: TasteSignalInput) =>
    invoke<void>("taste_record_signal", { signal }),

  reportPlaybackEvent: (
    videoId: string,
    elapsedSec: number,
    durationSec: number,
  ) =>
    invoke<void>("report_playback_event", {
      videoId,
      elapsedSec,
      durationSec,
    }),

  getSearchSuggestions: (query: string) =>
    invoke<SearchSuggestion[]>("get_search_suggestions", { query }),

  searchMusic: (query: string, filter?: string | null, continuation?: string | null) =>
    invoke<SearchResults>("search_music", {
      query,
      filter: filter ?? null,
      continuation: continuation ?? null,
    }),

  getLibrary: () => invoke<LibraryData>("get_library"),

  getPlaylist: (browseId: string, continuation?: string | null) =>
    invoke<Playlist>("get_playlist", {
      browseId,
      continuation: continuation ?? null,
    }),

  getAlbum: (browseId: string) => invoke<Album>("get_album", { browseId }),
  getArtist: (browseId: string) => invoke<ArtistProfile>("get_artist", { browseId }),

  getNextQueue: (videoId: string, playlistId?: string | null) =>
    invoke<Track[]>("get_next_queue", {
      videoId,
      playlistId: playlistId ?? null,
    }),

  getLyrics: (
    videoId: string,
    title: string,
    artist: string,
    durationSeconds?: number | null,
  ) =>
    invoke<LyricsData>("get_lyrics", {
      videoId,
      title,
      artist,
      durationSeconds: durationSeconds ?? null,
    }),

  setLikeStatus: (videoId: string, status: "LIKE" | "INDIFFERENT" | "DISLIKE") =>
    invoke<void>("set_like_status", { videoId, status }),

  createPlaylist: (name: string, description?: string | null, isPublic = false) =>
    invoke<Playlist>("create_playlist", {
      name,
      description: description ?? null,
      isPublic,
    }),

  addTracksToPlaylist: (playlistId: string, trackIds: string[]) =>
    invoke<void>("add_tracks_to_playlist", { playlistId, trackIds }),

  removeTracksFromPlaylist: (playlistId: string, trackIds: string[]) =>
    invoke<void>("remove_tracks_from_playlist", { playlistId, trackIds }),

  updatePlaylistDetails: (
    playlistId: string,
    name: string,
    description?: string | null,
  ) =>
    invoke<void>("update_playlist_details", {
      playlistId,
      name,
      description: description ?? null,
    }),

  getStreamBaseUrl: () => invoke<string>("get_stream_base_url"),
  getTrackDuration: (videoId: string) =>
    invoke<number | null>("get_track_duration", { videoId }),
  getTrackQualityBadge: (videoId: string, provider?: ProviderKind) =>
    invoke<string | null>("get_track_quality_badge", {
      videoId,
      provider: provider ?? null,
    }),
  prefetchTrack: (videoId: string) => invoke<void>("prefetch_track", { videoId }),
  prefetchUpcomingTracks: (tracks: Track[]) =>
    invoke<void>("prefetch_upcoming_tracks", { tracks }),
  getAudioCandidates: (trackId: string, provider?: ProviderKind) =>
    invoke<AudioVersionCandidate[]>("get_audio_candidates", {
      trackId,
      provider: provider ?? null,
    }),
  setAudioMatchOverride: (
    trackId: string,
    candidate: AudioVersionCandidate,
    provider?: ProviderKind,
  ) =>
    invoke<void>("set_audio_match_override", {
      trackId,
      candidate,
      provider: provider ?? null,
    }),

  syncPlaybackState: (
    track: Track | null,
    isPlaying: boolean,
    positionSeconds: number,
  ) =>
    invoke<void>("sync_playback_state", {
      track,
      isPlaying,
      positionSeconds,
    }),

  getConfig: () => invoke<AppConfig>("get_config"),
  updateConfig: (config: AppConfig) => invoke<AppConfig>("update_config", { config }),
  getHardwareProfile: () => invoke<HardwareProfile>("get_hardware_profile"),
  setPerformanceMode: (mode: PerformanceMode) =>
    invoke<AppConfig>("set_performance_mode", { mode }),
  getCacheStats: () => invoke<CacheStats>("get_cache_stats"),
  clearAudioCache: () => invoke<CacheStats>("clear_audio_cache"),

  getPersistedQueue: () => invoke<PersistedQueue>("get_persisted_queue"),
  savePersistedQueue: (queue: PersistedQueue) =>
    invoke<void>("save_persisted_queue", { queue }),

  hideOverlay: () => invoke<void>("hide_overlay"),
  showMainWindow: () => invoke<void>("show_main_window"),
  overlayPlayTrack: (track: Track) => invoke<void>("overlay_play_track", { track }),
  overlayQueueTrack: (track: Track) => invoke<void>("overlay_queue_track", { track }),

  offlineDownloadTrack: (track: Track) =>
    invoke<DownloadQueueState>("offline_download_track", { track }),
  offlineDownloadPlaylist: (playlist: OfflinePlaylistInput, tracks: Track[]) =>
    invoke<DownloadQueueState>("offline_download_playlist", { playlist, tracks }),
  offlinePauseQueue: () => invoke<DownloadQueueState>("offline_pause_queue"),
  offlineResumeQueue: () => invoke<DownloadQueueState>("offline_resume_queue"),
  offlineCancelTrack: (videoId: string) =>
    invoke<DownloadQueueState>("offline_cancel_track", { videoId }),
  offlineClearQueue: () => invoke<DownloadQueueState>("offline_clear_queue"),
  offlineDeleteTrack: (videoId: string) =>
    invoke<OfflineLibraryResponse>("offline_delete_track", { videoId }),
  offlineDeletePlaylist: (playlistId: string, deleteTracks: boolean) =>
    invoke<OfflineLibraryResponse>("offline_delete_playlist", {
      playlistId,
      deleteTracks,
    }),
  offlineClearAll: () => invoke<OfflineLibraryResponse>("offline_clear_all"),
  offlineGetLibrary: () => invoke<OfflineLibraryResponse>("offline_get_library"),
  offlineGetQueueState: () => invoke<DownloadQueueState>("offline_get_queue_state"),
  getDiscordStatus: () => invoke<"connected" | "waiting" | "disabled">("get_discord_status"),
  setIslandInteracting: (interacting: boolean) =>
    invoke<void>("set_island_interacting", { interacting }),
  setIslandPinned: (pinned: boolean) =>
    invoke<AppConfig>("set_island_pinned", { pinned }),
  notifyIslandToast: (durationMs = 2800) =>
    invoke<void>("notify_island_toast", { durationMs }),
  getIslandState: () => invoke<IslandUiSnapshot>("get_island_state"),
};

export const events = {
  emitToIsland: <T>(event: string, payload: T) => emitTo("island", event, payload),
  emitToMain: <T>(event: string, payload: T) => emitTo("main", event, payload),
  onAuthChanged: (cb: (status: AuthStatus) => void): Promise<UnlistenFn> =>
    listen<AuthStatus>("auth:changed", (e) => cb(e.payload)),
  onAuthLoginCancelled: (cb: () => void): Promise<UnlistenFn> =>
    listen("auth:login-cancelled", () => cb()),
  onSmtcEvent: (cb: (payload: SmtcEventPayload) => void): Promise<UnlistenFn> =>
    listen<SmtcEventPayload>("smtc:event", (e) => cb(e.payload)),
  onMediaCommand: (cb: (cmd: string) => void): Promise<UnlistenFn> =>
    listen<string>("media:command", (e) => cb(e.payload)),
  onOverlayOpened: (cb: () => void): Promise<UnlistenFn> =>
    listen("overlay:opened", () => cb()),
  onOverlayPlayTrack: (cb: (track: Track) => void): Promise<UnlistenFn> =>
    listen<Track>("overlay:play-track", (e) => cb(e.payload)),
  onOverlayQueueTrack: (cb: (track: Track) => void): Promise<UnlistenFn> =>
    listen<Track>("overlay:queue-track", (e) => cb(e.payload)),
  onOfflineProgress: (cb: (ev: DownloadProgressEvent) => void): Promise<UnlistenFn> =>
    listen<DownloadProgressEvent>("offline:progress", (e) => cb(e.payload)),
  onOfflineCompleted: (cb: (videoId: string) => void): Promise<UnlistenFn> =>
    listen<string>("offline:completed", (e) => cb(e.payload)),
  onOfflineError: (cb: (ev: OfflineErrorEvent) => void): Promise<UnlistenFn> =>
    listen<OfflineErrorEvent>("offline:error", (e) => cb(e.payload)),
  onOfflineLibraryUpdated: (cb: (lib: OfflineLibraryResponse) => void): Promise<UnlistenFn> =>
    listen<OfflineLibraryResponse>("offline:library_updated", (e) => cb(e.payload)),
  onOfflineQueueUpdated: (cb: (q: DownloadQueueState) => void): Promise<UnlistenFn> =>
    listen<DownloadQueueState>("offline:queue_updated", (e) => cb(e.payload)),
  onDiscordStatus: (
    cb: (status: "connected" | "waiting" | "disabled") => void,
  ): Promise<UnlistenFn> =>
    listen<"connected" | "waiting" | "disabled">("discord:status", (e) => cb(e.payload)),
  onConfigUpdated: (cb: (cfg: AppConfig) => void): Promise<UnlistenFn> =>
    listen<AppConfig>("config:updated", (e) => cb(e.payload)),
  onIslandHover: (cb: (hovered: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("island:hover", (e) => cb(e.payload)),
  onIslandPinned: (cb: (pinned: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("island:pinned", (e) => cb(e.payload)),
  onIslandVisibility: (cb: (visible: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("island:visibility", (e) => cb(e.payload)),
  onIslandAnimateEnter: (cb: () => void): Promise<UnlistenFn> =>
    listen("island:animate_enter", () => cb()),
  onPlayerStateSync: (cb: (state: IslandSyncState) => void): Promise<UnlistenFn> =>
    listen<IslandSyncState>("player:state_sync", (e) => cb(e.payload)),
  onPlayerRequestSync: (cb: () => void): Promise<UnlistenFn> =>
    listen("player:request_sync", () => cb()),
  onPlayerRemoteControl: (
    cb: (action: IslandRemoteAction) => void,
  ): Promise<UnlistenFn> =>
    listen<IslandRemoteAction>("player:remote_control", (e) => cb(e.payload)),
  onThemeChanged: (cb: (theme: ThemeKind) => void): Promise<UnlistenFn> =>
    listen<ThemeKind>("theme:changed", (e) => cb(e.payload)),
  onPerfChanged: (cb: (perf: EffectivePerfMode) => void): Promise<UnlistenFn> =>
    listen<EffectivePerfMode>("perf:changed", (e) => cb(e.payload)),
  onAppShutdown: (cb: () => void): Promise<UnlistenFn> =>
    listen("app:shutdown", () => cb()),
  onProviderChanged: (cb: (provider: RawProviderKind) => void): Promise<UnlistenFn> =>
    listen<RawProviderKind>("provider:changed", (e) => cb(e.payload)),
  onProviderAuthChanged: (cb: () => void): Promise<UnlistenFn> =>
    listen("provider:auth_changed", () => cb()),
  onTasteColdStartReady: (
    cb: (payload: {
      provider: RawProviderKind;
      seededTracks: number;
      seededArtists: number;
    }) => void,
  ): Promise<UnlistenFn> =>
    listen("taste:cold_start_ready", (e) =>
      cb(
        e.payload as {
          provider: RawProviderKind;
          seededTracks: number;
          seededArtists: number;
        },
      ),
    ),
  onUpdateAvailable: (cb: (info: UpdateInfo) => void): Promise<UnlistenFn> =>
    listen<UpdateInfo>("update:available", (e) => cb(e.payload)),
  onUpdateProgress: (cb: (progress: UpdateProgress) => void): Promise<UnlistenFn> =>
    listen<UpdateProgress>("update:progress", (e) => cb(e.payload)),
};
