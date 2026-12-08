import { create } from "zustand";
import type { MediaItem, Track } from "../types/music";

export type AppRoute =
  | { name: "home" }
  | { name: "search"; initialQuery?: string }
  | { name: "library" }
  | { name: "downloads" }
  | { name: "playlist"; id: string; title?: string }
  | { name: "album"; id: string; title?: string }
  | { name: "artist"; id: string; label?: string }
  | { name: "lyrics" }
  | { name: "settings" };

export type RightPanelMode = "none" | "queue" | "lyrics";

export type ContextMenuTarget =
  | {
      kind: "track";
      x: number;
      y: number;
      track: Track;
      list?: Track[];
      index?: number;
      playlistId?: string | null;
    }
  | {
      kind: "media";
      x: number;
      y: number;
      item: MediaItem;
    };

interface UiState {
  history: AppRoute[];
  historyIndex: number;
  sidebarCollapsed: boolean;
  rightPanel: RightPanelMode;
  accentColor: string;
  toast: string | null;
  contextMenu: ContextMenuTarget | null;
  createPlaylistModal: { pendingTrack: Track | null } | null;
  editPlaylistModal: { playlistId: string; name: string; description: string } | null;
  audioVersionModal: Track | null;

  currentRoute: () => AppRoute;
  canGoBack: () => boolean;
  canGoForward: () => boolean;
  navigate: (route: AppRoute) => void;
  goBack: () => void;
  goForward: () => void;
  toggleSidebar: () => void;
  setRightPanel: (mode: RightPanelMode) => void;
  toggleRightPanel: (mode: Exclude<RightPanelMode, "none">) => void;
  setAccentColor: (color: string) => void;
  showToast: (msg: string) => void;
  openTrackContextMenu: (
    x: number,
    y: number,
    track: Track,
    list?: Track[],
    index?: number,
    playlistId?: string | null,
  ) => void;
  openMediaContextMenu: (x: number, y: number, item: MediaItem) => void;
  closeContextMenu: () => void;
  openCreatePlaylistModal: (pendingTrack?: Track | null) => void;
  closeCreatePlaylistModal: () => void;
  openEditPlaylistModal: (playlistId: string, name: string, description: string) => void;
  closeEditPlaylistModal: () => void;
  openAudioVersionModal: (track: Track) => void;
  closeAudioVersionModal: () => void;
}

let toastTimer: number | null = null;

export const useUiStore = create<UiState>((set, get) => ({
  history: [{ name: "home" }],
  historyIndex: 0,
  sidebarCollapsed: false,
  rightPanel: "none",
  accentColor: "var(--accent)",
  toast: null,
  contextMenu: null,
  createPlaylistModal: null,
  editPlaylistModal: null,
  audioVersionModal: null,

  currentRoute: () => {
    const { history, historyIndex } = get();
    return history[historyIndex] ?? { name: "home" };
  },

  canGoBack: () => get().historyIndex > 0,
  canGoForward: () => get().historyIndex < get().history.length - 1,

  navigate: (route) => {
    const { history, historyIndex } = get();
    const cur = history[historyIndex];
    if (cur && JSON.stringify(cur) === JSON.stringify(route)) {
      return;
    }
    const nextHistory = history.slice(0, historyIndex + 1);
    nextHistory.push(route);
    set({
      history: nextHistory.slice(-40),
      historyIndex: Math.min(nextHistory.length - 1, 39),
    });
  },

  goBack: () => {
    const { historyIndex } = get();
    if (historyIndex > 0) {
      set({ historyIndex: historyIndex - 1 });
    }
  },

  goForward: () => {
    const { history, historyIndex } = get();
    if (historyIndex < history.length - 1) {
      set({ historyIndex: historyIndex + 1 });
    }
  },

  toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),

  setRightPanel: (mode) => set({ rightPanel: mode }),

  toggleRightPanel: (mode) =>
    set((s) => ({
      rightPanel: s.rightPanel === mode ? "none" : mode,
    })),

  setAccentColor: (color) => set({ accentColor: color }),

  showToast: (msg) => {
    if (toastTimer !== null) {
      window.clearTimeout(toastTimer);
    }
    set({ toast: msg });
    toastTimer = window.setTimeout(() => {
      set({ toast: null });
      toastTimer = null;
    }, 2800);
  },

  openTrackContextMenu: (x, y, track, list, index, playlistId) =>
    set({
      contextMenu: { kind: "track", x, y, track, list, index, playlistId },
    }),

  openMediaContextMenu: (x, y, item) =>
    set({
      contextMenu: { kind: "media", x, y, item },
    }),

  closeContextMenu: () => set({ contextMenu: null }),

  openCreatePlaylistModal: (pendingTrack = null) =>
    set({ createPlaylistModal: { pendingTrack }, contextMenu: null }),

  closeCreatePlaylistModal: () => set({ createPlaylistModal: null }),

  openEditPlaylistModal: (playlistId, name, description) =>
    set({ editPlaylistModal: { playlistId, name, description }, contextMenu: null }),

  closeEditPlaylistModal: () => set({ editPlaylistModal: null }),

  openAudioVersionModal: (track) =>
    set({ audioVersionModal: track, contextMenu: null }),

  closeAudioVersionModal: () => set({ audioVersionModal: null }),
}));
