export interface ArtistRef {
  id: string | null;
  name: string;
}

export interface AlbumRef {
  id: string | null;
  name: string;
}

export interface Track {
  id: string;
  title: string;
  artists: ArtistRef[];
  album: AlbumRef | null;
  durationSeconds: number | null;
  durationText: string | null;
  thumbnailUrl: string;
  likeStatus: string | null;
  setVideoId: string | null;
  playlistId: string | null;
  isExplicit: boolean;
  provider?: RawProviderKind;
  providerUri?: string | null;
  isrc?: string | null;
  qualityBadge?: string | null;
}

export type MediaItemType = "track" | "album" | "playlist" | "artist";

export interface MediaItem {
  id: string;
  title: string;
  subtitle: string;
  thumbnailUrl: string;
  itemType: MediaItemType;
  videoId: string | null;
  browseId: string | null;
  playlistId: string | null;
  artists: ArtistRef[];
  album: AlbumRef | null;
  durationSeconds: number | null;
  durationText: string | null;
}

export interface Album {
  id: string;
  title: string;
  artists: ArtistRef[];
  year: string | null;
  thumbnailUrl: string;
  trackCount: number | null;
  durationText: string | null;
  description: string | null;
  audioPlaylistId: string | null;
  tracks: Track[];
}

export interface Playlist {
  id: string;
  title: string;
  author: string | null;
  description: string | null;
  thumbnailUrl: string;
  trackCount: number | null;
  durationText: string | null;
  tracks: Track[];
  continuation: string | null;
}

export interface ArtistProfile {
  id: string;
  name: string;
  description: string | null;
  thumbnailUrl: string;
  subscribers: string | null;
  shufflePlaylistId: string | null;
  radioPlaylistId: string | null;
  topSongs: Track[];
  songsBrowseId: string | null;
  albums: MediaItem[];
  singles: MediaItem[];
  relatedArtists: MediaItem[];
}

export interface Chip {
  title: string;
  params: string;
}

export interface HomeSection {
  title: string;
  strapline: string | null;
  items: MediaItem[];
  isQuickPicks: boolean;
}

export interface HomeFeed {
  sections: HomeSection[];
  continuation: string | null;
  chips: Chip[];
}

export interface SearchResults {
  topResult: MediaItem | null;
  tracks: Track[];
  albums: MediaItem[];
  artists: MediaItem[];
  playlists: MediaItem[];
  continuation: string | null;
}

export interface SearchSuggestion {
  text: string;
  isQuery: boolean;
}

export interface LyricLine {
  timeMs: number | null;
  text: string;
}

export interface LyricsData {
  lines: LyricLine[];
  synced: boolean;
  source: string;
  plainText: string | null;
}

export interface UserAccount {
  name: string;
  handle: string | null;
  avatarUrl: string | null;
  isPremium: boolean;
  planLabel?: string;
}

export interface AuthStatus {
  authenticated: boolean;
  account: UserAccount | null;
}

export interface AllProviderStatuses {
  activeProvider: RawProviderKind;
  youtube: AuthStatus;
  spotify: AuthStatus;
  apple: AuthStatus;
  soundcloud: AuthStatus;
}

export interface AppleTokensPayload {
  developerToken: string;
  mediaUserToken: string;
  storefront: string;
  isPremium: boolean;
}

export interface LibraryData {
  playlists: MediaItem[];
  likedAlbums: MediaItem[];
  artists: MediaItem[];
  history: Track[];
  editablePlaylistIds?: string[];
}

export interface AudioVersionCandidate {
  source: "youtube" | "soundcloud";
  resolvedId: string;
  title: string;
  artist: string;
  durationSecs: number | null;
  thumbnailUrl: string;
}

export type AudioQuality = "high" | "medium" | "low";
export type MixMode = "normal" | "smooth" | "dj";
export type DynamicIslandMode = "on_background" | "on_minimize" | "always" | "off";
export type ProviderKind = "youtube" | "spotify" | "apple" | "soundcloud";
export type RawProviderKind =
  | ProviderKind
  | "youTubeMusic"
  | "youtube_music"
  | "appleMusic"
  | "apple_music"
  | "soundCloud"
  | "sound_cloud";
export type ThemeKind = ProviderKind;
export type ThemePreference = "auto" | ThemeKind;
export type PerformanceMode = "auto" | "normal" | "light";
export type EffectivePerfMode = "normal" | "light";

export interface HardwareProfile {
  recommendedMode: EffectivePerfMode;
  score: number;
  cpuName: string;
  physicalCores: number;
  logicalThreads: number;
  cpuGeneration: number | null;
  cpuTier: "high" | "mid" | "low" | "legacy";
  hasAvx2: boolean;
  gpuName: string;
  gpuVramMb: number;
  gpuTier: "dedicated" | "modern_igpu" | "legacy_igpu" | "software";
  totalRamGb: number;
  isSoftwareRenderer: boolean;
  triggerReasons: string[];
}

export function normalizeProviderKind(raw?: string | null): ProviderKind {
  const k = (raw ?? "").trim().toLowerCase();
  if (k === "spotify") return "spotify";
  if (k === "apple" || k === "applemusic" || k === "apple_music") return "apple";
  if (k === "soundcloud" || k === "sound_cloud") return "soundcloud";
  return "youtube";
}

export interface AppConfig {
  audioQuality: AudioQuality;
  cacheMaxMb: number;
  discordEnabled: boolean;
  discordClientId: string;
  startMinimized: boolean;
  minimizeToTray: boolean;
  closeToTray: boolean;
  globalShortcut: string;
  volume: number;
  equalizerEnabled: boolean;
  equalizerGains: number[];
  normalizationEnabled: boolean;
  mixMode: MixMode;
  mixDurationSeconds: number;
  offlineModeEnabled: boolean;
  dynamicIslandMode: DynamicIslandMode;
  dynamicIslandPinned: boolean;
  activeProvider: ProviderKind;
  themePreference: ThemePreference;
  spotifyClientId?: string;
  performanceMode?: PerformanceMode;
  syncPlaybackHistory?: boolean;
  schemaVersion?: number;
}

export type TasteSignalKind =
  | "completed"
  | "manual_play"
  | "like"
  | "early_skip"
  | "not_interested";

export interface TasteSignalInput {
  kind: TasteSignalKind;
  trackId: string;
  title: string;
  artistId?: string | null;
  artistName: string;
  thumbnailUrl?: string | null;
  durationSeconds?: number | null;
  provider?: RawProviderKind | null;
}

export interface DynamicMix {
  id: string;
  title: string;
  subtitle: string;
  kind: string;
  autoDjMode: boolean;
  tracks: Track[];
}

export interface PersonalizedShelf {
  title: string;
  strapline: string | null;
  tracks: Track[];
}

export interface PersonalizedHomePayload {
  provider: RawProviderKind;
  timeSlot: "morning" | "afternoon" | "evening" | "late_night";
  greeting: string;
  mixes: DynamicMix[];
  contextualShelves: PersonalizedShelf[];
  quickPicks: Track[];
  sections: HomeSection[];
  continuation: string | null;
  chips: Chip[];
}

export interface HomeContinuationPayload {
  sections: HomeSection[];
  continuation: string | null;
}

export interface UpdateInfo {
  available: boolean;
  currentVersion: string;
  latestVersion: string;
  tagName: string;
  releaseNotes: string;
  downloadUrl: string;
  assetName: string;
  sha256Url: string;
  expectedSha256: string;
  assetSize: number;
  releaseUrl: string;
  publishedAt: string;
}

export interface UpdateProgress {
  stage: "downloading" | "verifying" | "installing";
  downloadedBytes: number;
  totalBytes: number;
  percent: number;
}

export interface IslandUiSnapshot {
  visible: boolean;
  hovered: boolean;
  pinned: boolean;
  mode: "collapsed" | "toast" | "expanded" | "pinned" | "interacting";
}

export interface IslandSyncState {
  track: Track | null;
  isPlaying: boolean;
  currentTime: number;
  duration: number;
  volume: number;
  muted: boolean;
  isLiked: boolean;
  mixMode: MixMode;
  isMixing: boolean;
}

export type IslandRemoteAction =
  | { type: "togglePlay" }
  | { type: "next" }
  | { type: "previous" }
  | { type: "seek"; seconds: number }
  | { type: "setVolume"; volume: number }
  | { type: "toggleMute" }
  | { type: "toggleLike" }
  | { type: "cycleMixMode" };

export interface OfflineTrack {
  id: string;
  title: string;
  artist: string;
  album: string;
  durationSec: number | null;
  audioFilename: string;
  mimeType: string;
  fileSizeBytes: number;
  bitrateKbps: number;
  hasCover: boolean;
  hasLyrics: boolean;
  downloadedAt: number;
  playlistIds: string[];
  savedIndividually: boolean;
  qualityBadge?: string;
}

export interface OfflinePlaylist {
  id: string;
  title: string;
  subtitle: string;
  coverFilename: string | null;
  trackIds: string[];
  downloadedAt: number;
}

export interface OfflinePlaylistInput {
  id: string;
  title: string;
  subtitle: string;
  thumbnailUrl: string | null;
}

export interface OfflineLibraryResponse {
  tracks: OfflineTrack[];
  playlists: OfflinePlaylist[];
  totalSizeBytes: number;
}

export type DownloadStatus =
  | "queued"
  | "downloading"
  | "paused"
  | "completed"
  | "error"
  | "cancelled";

export interface DownloadProgressEvent {
  videoId: string;
  title: string;
  artist: string;
  percent: number;
  bytesDownloaded: number;
  totalBytes: number;
  status: DownloadStatus;
}

export interface DownloadQueueState {
  isPaused: boolean;
  activeVideoId: string | null;
  queuedVideoIds: string[];
  queueCount: number;
  progress: Record<string, DownloadProgressEvent>;
}

export interface OfflineErrorEvent {
  videoId: string;
  message: string;
  rateLimited: boolean;
}

export function offlineTrackToTrack(t: OfflineTrack): Track {
  return {
    id: t.id,
    title: t.title,
    artists: t.artist
      .split(",")
      .map((name) => ({ id: null, name: name.trim() }))
      .filter((a) => a.name.length > 0),
    album: t.album ? { id: null, name: t.album } : null,
    durationSeconds: t.durationSec,
    durationText: t.durationSec !== null ? formatTime(t.durationSec) : null,
    thumbnailUrl: "",
    likeStatus: null,
    setVideoId: null,
    playlistId: t.playlistIds[0] ?? null,
    isExplicit: false,
    qualityBadge:
      t.qualityBadge ||
      (t.bitrateKbps > 0
        ? `${t.bitrateKbps}k ${t.mimeType.includes("mp4") ? "M4A" : "OPUS"}`
        : null),
  };
}

export type RepeatMode = "off" | "all" | "one";

export interface PersistedQueue {
  tracks: Track[];
  currentIndex: number | null;
  positionSeconds: number;
  shuffle: boolean;
  repeat: RepeatMode;
}

export interface CacheStats {
  totalBytes: number;
  fileCount: number;
  maxBytes: number;
}

export interface SmtcEventPayload {
  action: "play" | "pause" | "toggle" | "next" | "previous" | "stop" | "seek" | "seek_relative";
  positionSeconds: number | null;
}

export function mediaItemToTrack(item: MediaItem): Track | null {
  if (!item.videoId) return null;
  return {
    id: item.videoId,
    title: item.title,
    artists:
      item.artists.length > 0
        ? item.artists
        : item.subtitle
            .split("•")
            .slice(0, 1)
            .map((name) => ({ id: null, name: name.trim() }))
            .filter((a) => a.name.length > 0),
    album: item.album,
    durationSeconds: item.durationSeconds,
    durationText: item.durationText,
    thumbnailUrl: item.thumbnailUrl,
    likeStatus: null,
    setVideoId: null,
    playlistId: item.playlistId,
    isExplicit: false,
  };
}

export function formatTime(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds) || seconds < 0) {
    return "0:00";
  }
  const total = Math.floor(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${m}:${String(s).padStart(2, "0")}`;
}
