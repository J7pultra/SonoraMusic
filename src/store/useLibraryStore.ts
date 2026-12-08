import { create } from "zustand";
import { api, events } from "../lib/tauri";
import {
  normalizeProviderKind,
  type AllProviderStatuses,
  type AuthStatus,
  type HomeFeed,
  type LibraryData,
  type MediaItem,
  type PersonalizedHomePayload,
  type Playlist,
  type ProviderKind,
  type Track,
} from "../types/music";
import { usePlayerStore } from "./usePlayerStore";
import { useThemeStore } from "./useThemeStore";
import { useUiStore } from "./useUiStore";

interface LibraryState {
  activeProvider: ProviderKind;
  authStatus: AuthStatus;
  allStatuses: AllProviderStatuses;
  authChecked: boolean;
  loginInProgress: boolean;
  loginProvider: ProviderKind | null;
  syncingLibrary: boolean;
  guestMode: boolean;
  platformSwitcherOpen: boolean;
  home: HomeFeed | null;
  personalizedHome: PersonalizedHomePayload | null;
  homeLoading: boolean;
  homeMoreLoading: boolean;
  homeError: string | null;
  activeChipParams: string | null;
  activeChipLabel: string | null;
  dirtySignalsCount: number;
  lastHomeSyncAt: number;
  lastTimeSlot: string | null;
  library: LibraryData | null;
  libraryLoading: boolean;
  likedOverrides: Record<string, "LIKE" | "INDIFFERENT">;
  playlistVersions: Record<string, number>;
  optimisticRemovedByPlaylist: Record<string, string[]>;

  initAuth: () => Promise<void>;
  refreshAllStatuses: () => Promise<void>;
  startLogin: (provider?: ProviderKind) => Promise<void>;
  switchProvider: (provider: ProviderKind) => Promise<void>;
  enterGuestMode: () => void;
  exitGuestMode: () => void;
  setPlatformSwitcherOpen: (open: boolean) => void;
  logout: (provider?: ProviderKind) => Promise<void>;
  fetchHome: (params?: string | null, label?: string | null) => Promise<void>;
  refreshHomeSilently: () => Promise<void>;
  maybeAutoRefreshHome: () => void;
  markTasteSignal: (forceImmediate?: boolean) => void;
  removeTrackFromHome: (trackId: string) => void;
  fetchMoreHome: () => Promise<void>;
  fetchLibrary: () => Promise<void>;
  isPlaylistEditable: (playlistId: string | null | undefined) => boolean;
  getEditablePlaylists: () => MediaItem[];
  createPlaylist: (
    name: string,
    description?: string,
    isPublic?: boolean,
  ) => Promise<Playlist>;
  addTracksToPlaylist: (
    playlistId: string,
    tracks: Track[],
    playlistTitle?: string,
  ) => Promise<void>;
  removeTracksFromPlaylist: (playlistId: string, trackIds: string[]) => Promise<void>;
  updatePlaylistDetails: (
    playlistId: string,
    name: string,
    description?: string,
  ) => Promise<void>;
  isTrackLiked: (track: Track | null | undefined) => boolean;
  toggleLike: (track: Track) => Promise<void>;
}

let authListenerRegistered = false;

const emptyAuthStatus = (): AuthStatus => ({ authenticated: false, account: null });

function currentLocalTimeSlot(): "morning" | "afternoon" | "evening" | "late_night" {
  const h = new Date().getHours();
  if (h >= 6 && h < 12) return "morning";
  if (h >= 12 && h < 19) return "afternoon";
  if (h >= 19) return "evening";
  return "late_night";
}

let silentRefreshInFlight = false;

export const useLibraryStore = create<LibraryState>((set, get) => ({
  activeProvider: "youtube",
  authStatus: emptyAuthStatus(),
  allStatuses: {
    activeProvider: "youtube",
    youtube: emptyAuthStatus(),
    spotify: emptyAuthStatus(),
    apple: emptyAuthStatus(),
    soundcloud: emptyAuthStatus(),
  },
  authChecked: false,
  loginInProgress: false,
  loginProvider: null,
  syncingLibrary: false,
  guestMode: false,
  platformSwitcherOpen: false,
  home: null,
  personalizedHome: null,
  homeLoading: false,
  homeMoreLoading: false,
  homeError: null,
  activeChipParams: null,
  activeChipLabel: null,
  dirtySignalsCount: 0,
  lastHomeSyncAt: 0,
  lastTimeSlot: null,
  library: null,
  libraryLoading: false,
  likedOverrides: {},
  playlistVersions: {},
  optimisticRemovedByPlaylist: {},

  refreshAllStatuses: async () => {
    try {
      const [status, all] = await Promise.all([
        api.getAuthStatus(),
        api.getAllProviderStatuses(),
      ]);
      const normalized = normalizeProviderKind(all.activeProvider);
      set({
        activeProvider: normalized,
        authStatus: status,
        allStatuses: {
          ...all,
          activeProvider: normalized,
        },
        authChecked: true,
      });
    } catch {
      set({ authChecked: true });
    }
  },

  initAuth: async () => {
    if (!authListenerRegistered) {
      authListenerRegistered = true;

      const handleProviderConnected = async () => {
        const wasLoggingIn = get().loginInProgress;
        set({
          loginInProgress: false,
          loginProvider: null,
          guestMode: false,
          platformSwitcherOpen: false,
          syncingLibrary: true,
        });
        await get().refreshAllStatuses();
        const active = get().activeProvider;
        const curTrack = usePlayerStore.getState().currentTrack();
        if (curTrack) {
          const trackProv = curTrack.provider
            ? normalizeProviderKind(curTrack.provider)
            : "youtube";
          if (trackProv !== active) {
            usePlayerStore.getState().stopAndResetPlayback();
          }
        }
        const status = get().authStatus;
        if (status.authenticated) {
          if (wasLoggingIn) {
            useThemeStore.getState().openAppearancePrompt();
          }
          await Promise.allSettled([get().fetchHome(), get().fetchLibrary()]);
          void api
            .refreshAccount()
            .then((acc) => {
              set({ authStatus: acc });
              void get().refreshAllStatuses();
            })
            .catch(() => {});
        }
        set({ syncingLibrary: false });
      };

      void events.onAuthLoginCancelled(() => {
        set({ loginInProgress: false, loginProvider: null });
      });

      void events.onTasteColdStartReady((payload) => {
        if (payload.seededTracks > 0 || payload.seededArtists > 0) {
          if (useUiStore.getState().currentRoute().name === "home") {
            void get().refreshHomeSilently();
          } else {
            set({ dirtySignalsCount: 2 });
          }
        }
      });

      void events.onAuthChanged((status) => {
        const wasLoggingIn = get().loginInProgress;
        set({
          authStatus: status,
          authChecked: true,
          loginInProgress: false,
          loginProvider: null,
        });
        if (status.authenticated) {
          if (wasLoggingIn) {
            useThemeStore.getState().openAppearancePrompt();
          }
          set({
            guestMode: false,
            platformSwitcherOpen: false,
            syncingLibrary: true,
          });
          void Promise.allSettled([
            get().refreshAllStatuses(),
            get().fetchHome(),
            get().fetchLibrary(),
          ]).finally(() => set({ syncingLibrary: false }));
          void api
            .refreshAccount()
            .then((acc) => {
              set({ authStatus: acc });
              void get().refreshAllStatuses();
            })
            .catch(() => {});
        } else {
          set({ home: null, library: null, syncingLibrary: false });
          void get().refreshAllStatuses();
        }
      });

      void events.onProviderAuthChanged(() => {
        void handleProviderConnected();
      });

      void events.onProviderChanged((raw) => {
        const nextProv = normalizeProviderKind(raw);
        set({ activeProvider: nextProv, likedOverrides: {} });
        void get().refreshAllStatuses();
      });
    }

    try {
      await get().refreshAllStatuses();
      if (get().authStatus.authenticated) {
        void get().fetchHome();
        void get().fetchLibrary();
      }
    } catch {
      set({ authChecked: true });
    }
  },

  startLogin: async (provider) => {
    const target = provider ?? get().activeProvider;
    set({ loginInProgress: true, loginProvider: target });
    try {
      if (target === "spotify") {
        await api.startSpotifyLogin();
      } else if (target === "apple") {
        await api.startAppleLogin();
      } else if (target === "soundcloud") {
        await api.startSoundcloudLogin();
      } else {
        await api.startGoogleLogin();
      }
    } catch {
      set({ loginInProgress: false, loginProvider: null });
    }
  },

  switchProvider: async (provider) => {
    const target = normalizeProviderKind(provider);
    const curTrack = usePlayerStore.getState().currentTrack();
    if (curTrack) {
      const trackProv = curTrack.provider
        ? normalizeProviderKind(curTrack.provider)
        : "youtube";
      if (trackProv !== target) {
        usePlayerStore.getState().stopAndResetPlayback();
      }
    }
    set({
      activeProvider: target,
      syncingLibrary: true,
      home: null,
      personalizedHome: null,
      library: null,
      homeError: null,
      activeChipParams: null,
      activeChipLabel: null,
      dirtySignalsCount: 0,
      lastHomeSyncAt: 0,
      likedOverrides: {},
      guestMode: false,
    });
    try {
      const status = await api.switchActiveProvider(target);
      await get().refreshAllStatuses();
      set({ authStatus: status, activeProvider: target });
      if (status.authenticated) {
        await Promise.allSettled([get().fetchHome(), get().fetchLibrary()]);
      }
    } finally {
      set({ syncingLibrary: false });
    }
  },

  enterGuestMode: () => {
    set({ guestMode: true, platformSwitcherOpen: false });
  },

  exitGuestMode: () => {
    set({ guestMode: false });
  },

  setPlatformSwitcherOpen: (open) => {
    set({ platformSwitcherOpen: open });
  },

  logout: async (provider) => {
    const target = provider ?? get().activeProvider;
    await api.logout(target);
    const active = get().activeProvider;
    if (target === active) {
      usePlayerStore.getState().stopAndResetPlayback();
      useUiStore.getState().navigate({ name: "home" });
      set({
        authStatus: emptyAuthStatus(),
        home: null,
        personalizedHome: null,
        library: null,
        likedOverrides: {},
        platformSwitcherOpen: false,
      });
    }
    await get().refreshAllStatuses();
  },

  fetchHome: async (params = null, label = null) => {
    set({
      homeLoading: true,
      homeError: null,
      activeChipParams: params ?? null,
      activeChipLabel: label ?? null,
    });
    try {
      const payload = await api.tasteGetPersonalizedHome(params, label);
      set({
        personalizedHome: payload,
        home: {
          sections: payload.sections,
          continuation: payload.continuation,
          chips: payload.chips,
        },
        homeLoading: false,
        dirtySignalsCount: 0,
        lastHomeSyncAt: Date.now(),
        lastTimeSlot: payload.timeSlot,
      });
    } catch (e) {
      set({
        homeLoading: false,
        homeError: e instanceof Error ? e.message : String(e),
      });
    }
  },

  refreshHomeSilently: async () => {
    if (silentRefreshInFlight) return;
    silentRefreshInFlight = true;
    try {
      const { activeChipParams, activeChipLabel } = get();
      const payload = await api.tasteGetPersonalizedHome(activeChipParams, activeChipLabel);
      set({
        personalizedHome: payload,
        home: {
          sections: payload.sections,
          continuation: payload.continuation,
          chips: payload.chips,
        },
        dirtySignalsCount: 0,
        lastHomeSyncAt: Date.now(),
        lastTimeSlot: payload.timeSlot,
        homeError: null,
      });
    } catch {
      // Stale-while-revalidate: keep existing view intact on background error
    } finally {
      silentRefreshInFlight = false;
    }
  },

  maybeAutoRefreshHome: () => {
    const { personalizedHome, homeLoading, dirtySignalsCount, lastHomeSyncAt, lastTimeSlot } =
      get();
    if (!personalizedHome || homeLoading) return;
    const slotChanged = lastTimeSlot !== null && lastTimeSlot !== currentLocalTimeSlot();
    const stale = lastHomeSyncAt > 0 && Date.now() - lastHomeSyncAt >= 15 * 60 * 1000;
    if (dirtySignalsCount >= 2 || slotChanged || stale) {
      void get().refreshHomeSilently();
    }
  },

  markTasteSignal: (forceImmediate = false) => {
    const nextCount = get().dirtySignalsCount + 1;
    set({ dirtySignalsCount: nextCount });
    if (forceImmediate || nextCount >= 2) {
      if (useUiStore.getState().currentRoute().name === "home") {
        void get().refreshHomeSilently();
      }
    }
  },

  removeTrackFromHome: (trackId: string) => {
    set((state) => {
      const ph = state.personalizedHome;
      if (!ph) return state;
      const nextMixes = ph.mixes.map((m) => ({
        ...m,
        tracks: m.tracks.filter((t) => t.id !== trackId),
      }));
      const nextContextual = ph.contextualShelves
        .map((s) => ({
          ...s,
          tracks: s.tracks.filter((t) => t.id !== trackId),
        }))
        .filter((s) => s.tracks.length > 0);
      const nextQuickPicks = ph.quickPicks.filter((t) => t.id !== trackId);
      const nextSections = ph.sections
        .map((sec) => ({
          ...sec,
          items: sec.items.filter((item) => (item.videoId ?? item.id) !== trackId),
        }))
        .filter((sec) => sec.items.length > 0);
      const nextPh: PersonalizedHomePayload = {
        ...ph,
        mixes: nextMixes,
        contextualShelves: nextContextual,
        quickPicks: nextQuickPicks,
        sections: nextSections,
      };
      return {
        personalizedHome: nextPh,
        home: {
          sections: nextSections,
          continuation: ph.continuation,
          chips: ph.chips,
        },
      };
    });
  },

  fetchMoreHome: async () => {
    const current = get().personalizedHome;
    if (!current?.continuation || get().homeMoreLoading) return;
    set({ homeMoreLoading: true });
    try {
      const nextFeed = await api.getHomeContinuation(current.continuation);
      const mergedSections = [...current.sections, ...nextFeed.sections];
      set({
        personalizedHome: {
          ...current,
          sections: mergedSections,
          continuation: nextFeed.continuation,
        },
        home: {
          sections: mergedSections,
          continuation: nextFeed.continuation,
          chips: current.chips,
        },
        homeMoreLoading: false,
      });
    } catch {
      set({ homeMoreLoading: false });
    }
  },

  fetchLibrary: async () => {
    set({ libraryLoading: true });
    try {
      const lib = await api.getLibrary();
      set({ library: lib, libraryLoading: false });
    } catch {
      set({ libraryLoading: false });
    }
  },

  isPlaylistEditable: (playlistId) => {
    if (!playlistId || get().activeProvider !== "spotify") return false;
    const clean = playlistId.replace(/^spotify:playlist:/, "");
    const ids = get().library?.editablePlaylistIds ?? [];
    return ids.includes(clean) || ids.includes(playlistId);
  },

  getEditablePlaylists: () => {
    if (get().activeProvider !== "spotify") return [];
    const lib = get().library;
    if (!lib) return [];
    const editable = new Set(lib.editablePlaylistIds ?? []);
    return lib.playlists.filter((p) => {
      const pid = p.playlistId ?? p.browseId ?? p.id;
      return editable.has(pid) || editable.has(p.id);
    });
  },

  createPlaylist: async (name, description = "", isPublic = false) => {
    const created = await api.createPlaylist(name, description, isPublic);
    const authorName = get().authStatus.account?.name ?? "Tú";
    const newItem: MediaItem = {
      id: created.id,
      title: created.title,
      subtitle: `Playlist • ${created.author ?? authorName}`,
      thumbnailUrl: created.thumbnailUrl,
      itemType: "playlist",
      videoId: null,
      browseId: created.id,
      playlistId: created.id,
      artists: [],
      album: null,
      durationSeconds: null,
      durationText: null,
    };
    set((s) => {
      const cur = s.library ?? {
        playlists: [],
        likedAlbums: [],
        artists: [],
        history: [],
        editablePlaylistIds: [],
      };
      const nextEditable = Array.from(
        new Set([...(cur.editablePlaylistIds ?? []), created.id]),
      );
      return {
        library: {
          ...cur,
          playlists: [
            newItem,
            ...cur.playlists.filter((p) => (p.playlistId ?? p.id) !== created.id),
          ],
          editablePlaylistIds: nextEditable,
        },
        playlistVersions: {
          ...s.playlistVersions,
          [created.id]: (s.playlistVersions[created.id] ?? 0) + 1,
        },
      };
    });
    useUiStore.getState().showToast("Playlist creada en tu cuenta");
    return created;
  },

  addTracksToPlaylist: async (playlistId, tracks, playlistTitle) => {
    const cleanPid = playlistId.replace(/^spotify:playlist:/, "");
    const ids = tracks
      .filter((t) => !t.provider || normalizeProviderKind(t.provider) === "spotify")
      .map((t) => t.id.replace(/^spotify:track:/, ""))
      .filter(Boolean);
    if (ids.length === 0) {
      throw new Error("Canción incompatible con playlist de Spotify");
    }
    await api.addTracksToPlaylist(cleanPid, ids);
    set((s) => ({
      playlistVersions: {
        ...s.playlistVersions,
        [cleanPid]: (s.playlistVersions[cleanPid] ?? 0) + 1,
        [playlistId]: (s.playlistVersions[playlistId] ?? 0) + 1,
      },
    }));
    const targetName =
      playlistTitle ??
      get().library?.playlists.find(
        (p) => (p.playlistId ?? p.browseId ?? p.id) === cleanPid,
      )?.title ??
      "la playlist";
    useUiStore.getState().showToast(`Agregada a ${targetName}`);
    void get().fetchLibrary();
  },

  removeTracksFromPlaylist: async (playlistId, trackIds) => {
    const cleanPid = playlistId.replace(/^spotify:playlist:/, "");
    const cleanIds = trackIds.map((id) => id.replace(/^spotify:track:/, "")).filter(Boolean);
    if (cleanIds.length === 0) return;

    set((s) => ({
      optimisticRemovedByPlaylist: {
        ...s.optimisticRemovedByPlaylist,
        [cleanPid]: Array.from(
          new Set([...(s.optimisticRemovedByPlaylist[cleanPid] ?? []), ...cleanIds]),
        ),
      },
    }));

    try {
      await api.removeTracksFromPlaylist(cleanPid, cleanIds);
      set((s) => ({
        playlistVersions: {
          ...s.playlistVersions,
          [cleanPid]: (s.playlistVersions[cleanPid] ?? 0) + 1,
          [playlistId]: (s.playlistVersions[playlistId] ?? 0) + 1,
        },
      }));
      useUiStore.getState().showToast("Eliminada de la playlist");
      void get().fetchLibrary();
    } catch (err) {
      set((s) => ({
        optimisticRemovedByPlaylist: {
          ...s.optimisticRemovedByPlaylist,
          [cleanPid]: (s.optimisticRemovedByPlaylist[cleanPid] ?? []).filter(
            (id) => !cleanIds.includes(id),
          ),
        },
      }));
      useUiStore.getState().showToast("No se pudo eliminar de la playlist");
      throw err;
    }
  },

  updatePlaylistDetails: async (playlistId, name, description = "") => {
    const cleanPid = playlistId.replace(/^spotify:playlist:/, "");
    await api.updatePlaylistDetails(cleanPid, name, description);
    set((s) => ({
      library: s.library
        ? {
            ...s.library,
            playlists: s.library.playlists.map((p) => {
              const pid = p.playlistId ?? p.browseId ?? p.id;
              return pid === cleanPid || p.id === cleanPid
                ? { ...p, title: name.trim() }
                : p;
            }),
          }
        : null,
      playlistVersions: {
        ...s.playlistVersions,
        [cleanPid]: (s.playlistVersions[cleanPid] ?? 0) + 1,
        [playlistId]: (s.playlistVersions[playlistId] ?? 0) + 1,
      },
    }));
    useUiStore.getState().showToast("Playlist actualizada");
  },

  isTrackLiked: (track) => {
    if (!track) return false;
    const override = get().likedOverrides[track.id];
    if (override) return override === "LIKE";
    return track.likeStatus === "LIKE";
  },

  toggleLike: async (track) => {
    const currentlyLiked = get().isTrackLiked(track);
    const nextStatus = currentlyLiked ? "INDIFFERENT" : "LIKE";
    set((s) => ({
      likedOverrides: { ...s.likedOverrides, [track.id]: nextStatus },
    }));
    try {
      await api.setLikeStatus(track.id, nextStatus);
      set((s) => ({
        playlistVersions: {
          ...s.playlistVersions,
          VLLM: (s.playlistVersions.VLLM ?? 0) + 1,
        },
      }));
      if (nextStatus === "LIKE") {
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
        get().markTasteSignal(false);
      }
    } catch {
      // Revert on failure
      set((s) => ({
        likedOverrides: {
          ...s.likedOverrides,
          [track.id]: currentlyLiked ? "LIKE" : "INDIFFERENT",
        },
      }));
    }
  },
}));
