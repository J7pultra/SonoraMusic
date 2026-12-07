import { create } from "zustand";
import { api, events } from "../lib/tauri";
import type {
  DownloadProgressEvent,
  DownloadQueueState,
  OfflineLibraryResponse,
  OfflinePlaylist,
  OfflinePlaylistInput,
  OfflineTrack,
  Track,
} from "../types/music";
import { useLibraryStore } from "./useLibraryStore";
import { usePlayerStore } from "./usePlayerStore";
import { useUiStore } from "./useUiStore";

interface OfflineState {
  initialized: boolean;
  downloadedIds: Set<string>;
  tracks: OfflineTrack[];
  playlists: OfflinePlaylist[];
  totalSizeBytes: number;
  activeDownloads: Record<string, DownloadProgressEvent>;
  activeVideoId: string | null;
  queuedVideoIds: string[];
  isPaused: boolean;
  queueCount: number;
  isOnline: boolean;
  offlineModeEnabled: boolean;
  proxyOrigin: string;

  isEffectivelyOffline: () => boolean;
  offlineCoverUrl: (videoId: string | null | undefined) => string | null;
  initOffline: () => Promise<void>;
  refreshLibrary: () => Promise<void>;
  setOfflineModeEnabled: (enabled: boolean) => void;

  downloadTrack: (track: Track) => Promise<void>;
  downloadPlaylist: (playlist: OfflinePlaylistInput, tracks: Track[]) => Promise<void>;
  pauseQueue: () => Promise<void>;
  resumeQueue: () => Promise<void>;
  cancelTrack: (videoId: string) => Promise<void>;
  clearQueue: () => Promise<void>;
  deleteTrack: (videoId: string) => Promise<void>;
  deletePlaylist: (playlistId: string, deleteTracks: boolean) => Promise<void>;
  clearAll: () => Promise<void>;
}

let listenersAttached = false;

function applyLibrary(lib: OfflineLibraryResponse) {
  return {
    tracks: lib.tracks,
    playlists: lib.playlists,
    totalSizeBytes: lib.totalSizeBytes,
    downloadedIds: new Set(lib.tracks.map((t) => t.id)),
  };
}

function applyQueue(q: DownloadQueueState) {
  return {
    isPaused: q.isPaused,
    activeVideoId: q.activeVideoId,
    queuedVideoIds: q.queuedVideoIds,
    queueCount: q.queueCount,
    activeDownloads: q.progress,
  };
}

export const useOfflineStore = create<OfflineState>((set, get) => ({
  initialized: false,
  downloadedIds: new Set<string>(),
  tracks: [],
  playlists: [],
  totalSizeBytes: 0,
  activeDownloads: {},
  activeVideoId: null,
  queuedVideoIds: [],
  isPaused: false,
  queueCount: 0,
  isOnline: typeof navigator !== "undefined" ? navigator.onLine : true,
  offlineModeEnabled: false,
  proxyOrigin: "",

  isEffectivelyOffline: () => !get().isOnline || get().offlineModeEnabled,

  offlineCoverUrl: (videoId) => {
    if (!videoId || !get().downloadedIds.has(videoId)) return null;
    const origin = get().proxyOrigin;
    if (!origin) return null;
    return `${origin}/offline-cover/${encodeURIComponent(videoId)}`;
  },

  initOffline: async () => {
    if (!listenersAttached && typeof window !== "undefined") {
      listenersAttached = true;

      window.addEventListener("online", () => set({ isOnline: true }));
      window.addEventListener("offline", () => set({ isOnline: false }));

      void events.onOfflineProgress((ev) => {
        set((s) => {
          const next = { ...s.activeDownloads };
          if (ev.status === "completed" || ev.status === "cancelled" || ev.status === "error") {
            delete next[ev.videoId];
          } else {
            next[ev.videoId] = ev;
          }
          return { activeDownloads: next };
        });
      });

      void events.onOfflineCompleted(() => {
        void get().refreshLibrary();
      });

      void events.onOfflineLibraryUpdated((lib) => {
        set(applyLibrary(lib));
      });

      void events.onOfflineQueueUpdated((q) => {
        set(applyQueue(q));
      });

      void events.onOfflineError((err) => {
        useUiStore.getState().showToast(err.message);
      });
    }

    if (get().initialized) return;

    try {
      const [streamBase, lib, queue, cfg] = await Promise.all([
        api.getStreamBaseUrl(),
        api.offlineGetLibrary(),
        api.offlineGetQueueState(),
        api.getConfig(),
      ]);
      const proxyOrigin = streamBase.replace(/\/stream\/?$/, "");
      set({
        ...applyLibrary(lib),
        ...applyQueue(queue),
        proxyOrigin,
        offlineModeEnabled: Boolean(cfg.offlineModeEnabled),
        initialized: true,
      });
    } catch {
      set({ initialized: true });
    }
  },

  refreshLibrary: async () => {
    try {
      const lib = await api.offlineGetLibrary();
      set(applyLibrary(lib));
    } catch {
      // ignore
    }
  },

  setOfflineModeEnabled: (enabled) => {
    set({ offlineModeEnabled: enabled });
    const pStore = usePlayerStore.getState();
    if (pStore.config) {
      void pStore.updateConfig({ ...pStore.config, offlineModeEnabled: enabled });
    }
  },

  downloadTrack: async (track) => {
    const q = await api.offlineDownloadTrack(track);
    set(applyQueue(q));
    useUiStore.getState().showToast(`Descargando: ${track.title}`);
    void api.tasteRecordSignal({
      kind: "like",
      trackId: track.id,
      title: track.title,
      artistId: track.artists[0]?.id ?? null,
      artistName: track.artists.map((a) => a.name).join(", ") || "Artista",
      thumbnailUrl: track.thumbnailUrl,
      durationSeconds: track.durationSeconds,
      provider: track.provider ?? null,
    });
    useLibraryStore.getState().markTasteSignal(false);
  },

  downloadPlaylist: async (playlist, tracks) => {
    if (tracks.length === 0) return;
    const q = await api.offlineDownloadPlaylist(playlist, tracks);
    set(applyQueue(q));
    useUiStore
      .getState()
      .showToast(`Encoladas ${tracks.length} canciones para descarga offline`);
  },

  pauseQueue: async () => {
    const q = await api.offlinePauseQueue();
    set(applyQueue(q));
  },

  resumeQueue: async () => {
    const q = await api.offlineResumeQueue();
    set(applyQueue(q));
  },

  cancelTrack: async (videoId) => {
    const q = await api.offlineCancelTrack(videoId);
    set(applyQueue(q));
  },

  clearQueue: async () => {
    const q = await api.offlineClearQueue();
    set(applyQueue(q));
    useUiStore.getState().showToast("Cola de descargas cancelada");
  },

  deleteTrack: async (videoId) => {
    const lib = await api.offlineDeleteTrack(videoId);
    set(applyLibrary(lib));
    useUiStore.getState().showToast("Descarga eliminada");
  },

  deletePlaylist: async (playlistId, deleteTracks) => {
    const lib = await api.offlineDeletePlaylist(playlistId, deleteTracks);
    set(applyLibrary(lib));
    useUiStore.getState().showToast("Playlist offline eliminada");
  },

  clearAll: async () => {
    const lib = await api.offlineClearAll();
    set({
      ...applyLibrary(lib),
      activeDownloads: {},
      activeVideoId: null,
      queuedVideoIds: [],
      queueCount: 0,
      isPaused: false,
    });
    useUiStore.getState().showToast("Todas las descargas eliminadas");
  },
}));
