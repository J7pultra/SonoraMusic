import { create } from "zustand";
import { applePlayer } from "../lib/applePlayer";
import { audioEngine } from "../lib/audioEngine";
import { extractAccentColor } from "../lib/colorExtractor";
import { api, events } from "../lib/tauri";
import {
  normalizeProviderKind,
  type AppConfig,
  type LyricsData,
  type MixMode,
  type ProviderKind,
  type RepeatMode,
  type TasteSignalKind,
  type Track,
} from "../types/music";
import { useLibraryStore } from "./useLibraryStore";
import { useOfflineStore } from "./useOfflineStore";
import { useThemeStore } from "./useThemeStore";
import { useUiStore } from "./useUiStore";

let trackHasSeeked = false;
let playbackReportedForTrackId: string | null = null;
let completedRecordedForTrackId: string | null = null;
let prefetchedNextForTrackId: string | null = null;
let consecutiveUnavailableSkips = 0;

function sendTasteSignal(kind: TasteSignalKind, track: Track) {
  void api.tasteRecordSignal({
    kind,
    trackId: track.id,
    title: track.title,
    artistId: track.artists[0]?.id ?? null,
    artistName: track.artists.map((a) => a.name).join(", ") || "Artista",
    thumbnailUrl: track.thumbnailUrl,
    durationSeconds: track.durationSeconds,
    provider: track.provider ?? null,
  });
  useLibraryStore.getState().markTasteSignal(kind === "not_interested");
}

function checkPlaybackMilestones(track: Track, posSec: number, durSec: number) {
  const effectiveDur = durSec > 0 ? durSec : (track.durationSeconds ?? 0);
  if (
    playbackReportedForTrackId !== track.id &&
    (posSec >= 30 || (effectiveDur > 0 && effectiveDur < 60 && posSec >= effectiveDur * 0.5))
  ) {
    playbackReportedForTrackId = track.id;
    void api.reportPlaybackEvent(track.id, posSec, effectiveDur);
  }
  if (
    completedRecordedForTrackId !== track.id &&
    (posSec >= 90 || (effectiveDur > 0 && posSec >= effectiveDur * 0.75))
  ) {
    completedRecordedForTrackId = track.id;
    sendTasteSignal("completed", track);
  }
}

interface PlayerState {
  queue: Track[];
  currentIndex: number | null;
  isPlaying: boolean;
  isMixing: boolean;
  isDrmPlayback: boolean;
  currentQualityBadge: string | null;
  position: number;
  duration: number;
  shuffle: boolean;
  repeat: RepeatMode;
  volume: number;
  muted: boolean;
  loadingTrackId: string | null;
  playbackError: string | null;

  lyrics: LyricsData | null;
  lyricsLoading: boolean;
  lyricsTrackId: string | null;

  config: AppConfig | null;
  initialized: boolean;

  currentTrack: () => Track | null;
  initPlayer: () => Promise<void>;
  playTrack: (
    track: Track,
    list?: Track[],
    indexInList?: number,
    playlistId?: string | null,
  ) => Promise<void>;
  addToQueue: (track: Track) => void;
  playNextInQueue: (track: Track) => void;
  removeFromQueue: (index: number) => void;
  jumpToQueueIndex: (index: number) => Promise<void>;
  togglePlay: () => Promise<void>;
  next: (manual?: boolean) => Promise<void>;
  previous: () => Promise<void>;
  seek: (seconds: number) => void;
  setVolume: (vol: number) => void;
  toggleMute: () => void;
  toggleShuffle: () => void;
  cycleRepeat: () => void;
  cycleMixMode: () => Promise<void>;
  fetchLyricsForCurrent: (force?: boolean) => Promise<void>;
  stopAndResetPlayback: () => void;
  updateConfig: (next: AppConfig) => Promise<void>;
}

let persistTimer: number | null = null;
let lastSyncTime = 0;
let pendingSwapTargetIndex: number | null = null;

function scheduleQueuePersist(state: PlayerState) {
  if (persistTimer !== null) {
    window.clearTimeout(persistTimer);
  }
  persistTimer = window.setTimeout(() => {
    void api.savePersistedQueue({
      tracks: state.queue.slice(0, 200),
      currentIndex: state.currentIndex,
      positionSeconds: state.position,
      shuffle: state.shuffle,
      repeat: state.repeat,
    });
    persistTimer = null;
  }, 600);
}

function syncSystemPlayback(
  track: Track | null,
  isPlaying: boolean,
  position: number,
  fallbackDuration = 0,
  force = false,
) {
  const now = Date.now();
  if (!force && now - lastSyncTime < 4000) return;
  lastSyncTime = now;
  const payloadTrack =
    track && !track.durationSeconds && fallbackDuration > 0
      ? { ...track, durationSeconds: Math.round(fallbackDuration) }
      : track;
  void api.syncPlaybackState(payloadTrack, isPlaying, position);
}

function resolveNextQueueIndex(state: PlayerState): number | null {
  const { queue, currentIndex, repeat, shuffle } = state;
  if (queue.length === 0 || currentIndex === null) return null;
  if (repeat === "one") return currentIndex;
  if (shuffle && queue.length > 1) {
    let idx: number;
    do {
      idx = Math.floor(Math.random() * queue.length);
    } while (idx === currentIndex);
    return idx;
  }
  if (currentIndex + 1 < queue.length) return currentIndex + 1;
  if (repeat === "all") return 0;
  return null;
}

function trackProvider(track: Track, fallbackActive?: ProviderKind): ProviderKind {
  if (track.provider) {
    return normalizeProviderKind(track.provider);
  }
  if (fallbackActive) return fallbackActive;
  return useLibraryStore.getState().activeProvider;
}

function streamKeyForTrack(track: Track): string {
  if (useOfflineStore.getState().downloadedIds.has(track.id)) {
    return track.id;
  }
  const prov = trackProvider(track);
  if (prov === "spotify") return `spotify/${track.id}`;
  if (prov === "apple") return `apple/${track.id}`;
  if (prov === "soundcloud") return `soundcloud/${track.id}`;
  return track.id;
}

function collectUpcomingTracks(state: PlayerState, maxCount = 3): Track[] {
  const { queue, currentIndex, repeat } = state;
  if (queue.length === 0 || currentIndex === null || repeat === "one") return [];
  const nextIdx = resolveNextQueueIndex(state);
  if (nextIdx === null) return [];

  const result: Track[] = [];
  const seen = new Set<string>([queue[currentIndex]?.id ?? ""]);

  const pushTrack = (idx: number) => {
    const tr = queue[idx];
    if (tr && !seen.has(tr.id) && !shouldUseAppleDrm(tr)) {
      seen.add(tr.id);
      result.push(tr);
    }
  };

  pushTrack(nextIdx);
  if (!state.shuffle) {
    for (let offset = 1; result.length < maxCount && offset < queue.length; offset++) {
      const candidateIdx = currentIndex + 1 + offset;
      if (candidateIdx < queue.length) {
        pushTrack(candidateIdx);
      } else if (repeat === "all") {
        pushTrack(candidateIdx % queue.length);
      }
    }
  } else {
    for (let i = 0; i < queue.length && result.length < maxCount; i++) {
      pushTrack(i);
    }
  }
  return result.slice(0, maxCount);
}

function dispatchUpcomingPrefetch(state: PlayerState) {
  const upcoming = collectUpcomingTracks(state, 3);
  if (upcoming.length === 0) return;
  void api.prefetchUpcomingTracks(upcoming);
  audioEngine.preloadStandby(streamKeyForTrack(upcoming[0]));
}

function shouldUseAppleDrm(track: Track): boolean {
  if (useOfflineStore.getState().downloadedIds.has(track.id)) {
    return false;
  }
  if (trackProvider(track) !== "apple") {
    return false;
  }
  const libState = useLibraryStore.getState();
  return Boolean(libState.allStatuses.apple.account?.isPremium);
}

function getActivePlaybackPosition(): number {
  return applePlayer.isActive()
    ? applePlayer.getCurrentTime()
    : audioEngine.getCurrentTime();
}

export const usePlayerStore = create<PlayerState>((set, get) => ({
  queue: [],
  currentIndex: null,
  isPlaying: false,
  isMixing: false,
  isDrmPlayback: false,
  currentQualityBadge: null,
  position: 0,
  duration: 0,
  shuffle: false,
  repeat: "off",
  volume: 0.85,
  muted: false,
  loadingTrackId: null,
  playbackError: null,

  lyrics: null,
  lyricsLoading: false,
  lyricsTrackId: null,

  config: null,
  initialized: false,

  currentTrack: () => {
    const { queue, currentIndex } = get();
    if (currentIndex === null || currentIndex < 0 || currentIndex >= queue.length) {
      return null;
    }
    return queue[currentIndex];
  },

  initPlayer: async () => {
    if (get().initialized) return;

    const [baseUrl, cfg, savedQueue, hwProfile] = await Promise.all([
      api.getStreamBaseUrl(),
      api.getConfig(),
      api.getPersistedQueue(),
      api.getHardwareProfile().catch(() => null),
    ]);
    if (hwProfile) {
      useThemeStore.getState().setHardwareProfile(hwProfile);
    }

    audioEngine.setStreamBaseUrl(baseUrl);
    audioEngine.setVolume(cfg.volume);
    audioEngine.setEqualizer(cfg.equalizerEnabled, cfg.equalizerGains);
    audioEngine.setNormalization(cfg.normalizationEnabled);
    audioEngine.setMixSettings(cfg.mixMode ?? "dj", cfg.mixDurationSeconds ?? 8);
    applePlayer.setVolume(cfg.volume);

    const commitSwappedTrack = (targetIdx: number) => {
      const targetTrack = get().queue[targetIdx];
      if (!targetTrack) return;
      prefetchedNextForTrackId = null;
      playbackReportedForTrackId = null;
      completedRecordedForTrackId = null;
      trackHasSeeked = false;
      set({
        currentIndex: targetIdx,
        position: 0,
        duration: targetTrack.durationSeconds ?? 0,
        loadingTrackId: null,
        playbackError: null,
        lyrics: null,
        lyricsTrackId: null,
      });
      scheduleQueuePersist(get());
      syncSystemPlayback(targetTrack, true, 0, targetTrack.durationSeconds ?? 0, true);
      const coverForAccent =
        useOfflineStore.getState().offlineCoverUrl(targetTrack.id) ??
        targetTrack.thumbnailUrl;
      void extractAccentColor(coverForAccent).then((color) => {
        useUiStore.getState().setAccentColor(color);
      });
      const ui = useUiStore.getState();
      if (ui.rightPanel === "lyrics" || ui.currentRoute().name === "lyrics") {
        void get().fetchLyricsForCurrent();
      }
    };

    const startTransitionToIndex = async (
      nextIdx: number,
      customDurationSec?: number,
    ) => {
      const nextTrack = get().queue[nextIdx];
      if (!nextTrack) return;
      if (applePlayer.isActive() || shouldUseAppleDrm(nextTrack)) {
        await get().playTrack(nextTrack, get().queue, nextIdx);
        return;
      }
      pendingSwapTargetIndex = nextIdx;
      try {
        await audioEngine.startMixTransition(streamKeyForTrack(nextTrack), customDurationSec);
      } catch {
        pendingSwapTargetIndex = null;
        await get().playTrack(nextTrack, get().queue, nextIdx);
      }
    };

    applePlayer.setCallbacks({
      onTimeUpdate: (ct) => {
        if (!applePlayer.isActive()) return;
        set({ position: ct });
        const tr = get().currentTrack();
        if (tr && get().isPlaying) {
          syncSystemPlayback(tr, true, ct, get().duration, false);
          checkPlaybackMilestones(tr, ct, get().duration);
          if (ct >= 2 && prefetchedNextForTrackId !== tr.id) {
            prefetchedNextForTrackId = tr.id;
            dispatchUpcomingPrefetch(get());
          }
        }
      },
      onDurationChange: (dur) => {
        if (!applePlayer.isActive()) return;
        if (Number.isFinite(dur) && dur > 0) {
          set({ duration: dur });
          const tr = get().currentTrack();
          if (tr && get().isPlaying) {
            syncSystemPlayback(tr, true, applePlayer.getCurrentTime(), dur, true);
          }
        }
      },
      onPlayingChange: (playing) => {
        if (!applePlayer.isActive()) return;
        set({ isPlaying: playing, loadingTrackId: null });
        const tr = get().currentTrack();
        syncSystemPlayback(tr, playing, applePlayer.getCurrentTime(), get().duration, true);
      },
      onEnded: () => {
        if (!applePlayer.isActive()) return;
        void get().next(false);
      },
      onError: () => {
        if (!applePlayer.isActive()) return;
        const cur = get().currentTrack();
        const resumePos = get().position;
        applePlayer.stop();
        if (cur) {
          set({ isDrmPlayback: false, currentQualityBadge: "160K OPUS" });
          void audioEngine
            .loadAndPlay(streamKeyForTrack(cur), resumePos, true)
            .catch(() => {
              const msg = "No se pudo reproducir esta canción";
              set({ playbackError: msg, loadingTrackId: null });
              useUiStore.getState().showToast(msg);
            });
          return;
        }
        const msg = "No se pudo reproducir esta canción";
        set({ playbackError: msg, loadingTrackId: null });
        useUiStore.getState().showToast(msg);
      },
    });

    audioEngine.setCallbacks({
      onTimeUpdate: (ct) => {
        if (applePlayer.isActive()) return;
        set({ position: ct });
        const tr = get().currentTrack();
        if (tr && get().isPlaying) {
          syncSystemPlayback(tr, true, ct, get().duration, false);
          checkPlaybackMilestones(tr, ct, get().duration);
          if (ct >= 2 && prefetchedNextForTrackId !== tr.id) {
            prefetchedNextForTrackId = tr.id;
            dispatchUpcomingPrefetch(get());
          }
        }
      },
      onDurationChange: (dur) => {
        if (applePlayer.isActive()) return;
        if (Number.isFinite(dur) && dur > 0) {
          set({ duration: dur });
          const tr = get().currentTrack();
          if (tr && get().isPlaying) {
            syncSystemPlayback(tr, true, audioEngine.getCurrentTime(), dur, true);
          }
        }
      },
      onPlayingChange: (playing) => {
        if (applePlayer.isActive()) return;
        if (playing) {
          consecutiveUnavailableSkips = 0;
        }
        set({ isPlaying: playing, loadingTrackId: null });
        const tr = get().currentTrack();
        syncSystemPlayback(tr, playing, audioEngine.getCurrentTime(), get().duration, true);
        if (playing && tr) {
          void api
            .getTrackQualityBadge(tr.id, trackProvider(tr))
            .then((badge) => {
              if (badge && get().currentTrack()?.id === tr.id) {
                set({ currentQualityBadge: badge });
              }
            })
            .catch(() => {});
        }
      },
      onEnded: () => {
        if (applePlayer.isActive()) return;
        void get().next(false);
      },
      onPrefetchThreshold: () => {
        if (applePlayer.isActive()) return;
        dispatchUpcomingPrefetch(get());
      },
      onAutoMixTrigger: () => {
        if (applePlayer.isActive()) return;
        const mode = get().config?.mixMode ?? "dj";
        if (mode === "normal") return;
        const nextIdx = resolveNextQueueIndex(get());
        if (nextIdx === null) return;
        if (get().repeat === "one" && nextIdx === get().currentIndex) return;
        void startTransitionToIndex(nextIdx);
      },
      onMixSwap: () => {
        if (pendingSwapTargetIndex !== null) {
          const idx = pendingSwapTargetIndex;
          pendingSwapTargetIndex = null;
          commitSwappedTrack(idx);
        }
      },
      onMixStateChange: (mixing) => set({ isMixing: mixing }),
      onError: (_msg, unavailable = false) => {
        if (unavailable) {
          consecutiveUnavailableSkips += 1;
          useUiStore.getState().showToast("No disponible para reproducir");
          set({ loadingTrackId: null });
          if (consecutiveUnavailableSkips < 3 && get().queue.length > 1) {
            void get().next(false);
            return;
          }
          set({ playbackError: "No disponible para reproducir", isPlaying: false });
          return;
        }
        const msg = "No se pudo reproducir esta canción";
        set({ playbackError: msg, loadingTrackId: null });
        useUiStore.getState().showToast(msg);
      },
    });

    await events.onSmtcEvent((ev) => {
      switch (ev.action) {
        case "play":
          if (!get().isPlaying) void get().togglePlay();
          break;
        case "pause":
          if (get().isPlaying) void get().togglePlay();
          break;
        case "toggle":
          void get().togglePlay();
          break;
        case "next":
          void get().next(true);
          break;
        case "previous":
          void get().previous();
          break;
        case "stop":
          applePlayer.stop();
          audioEngine.pause();
          audioEngine.seek(0);
          set({ isPlaying: false, position: 0 });
          break;
        case "seek":
          if (ev.positionSeconds !== null) get().seek(ev.positionSeconds);
          break;
        case "seek_relative":
          if (ev.positionSeconds !== null) {
            get().seek(getActivePlaybackPosition() + ev.positionSeconds);
          }
          break;
      }
    });

    await events.onMediaCommand((cmd) => {
      if (cmd === "toggle") void get().togglePlay();
      else if (cmd === "next") void get().next(true);
      else if (cmd === "previous") void get().previous();
    });

    await events.onOverlayPlayTrack((track) => {
      void get().playTrack(track);
    });

    await events.onOverlayQueueTrack((track) => {
      get().addToQueue(track);
      useUiStore.getState().showToast(`Añadida a la cola: ${track.title}`);
    });

    await events.onConfigUpdated((nextCfg) => {
      set({ config: nextCfg });
      useThemeStore
        .getState()
        .applyFromConfig(
          nextCfg.activeProvider ?? "youtube",
          nextCfg.themePreference ?? "auto",
          nextCfg.performanceMode ?? "auto",
        );
    });

    await events.onAppShutdown(() => {
      applePlayer.shutdown();
      audioEngine.shutdown();
      set({ isPlaying: false, isMixing: false, isDrmPlayback: false });
    });

    useThemeStore
      .getState()
      .applyFromConfig(
        cfg.activeProvider ?? "youtube",
        cfg.themePreference ?? "auto",
        cfg.performanceMode ?? "auto",
      );

    const activeProv = normalizeProviderKind(cfg.activeProvider);
    const isTrackFromActiveProvider = (t: Track): boolean => {
      const p = t.provider ? normalizeProviderKind(t.provider) : "youtube";
      return p === activeProv || useOfflineStore.getState().downloadedIds.has(t.id);
    };
    const filteredQueue = savedQueue.tracks.filter(isTrackFromActiveProvider);
    const prevCurrent =
      savedQueue.currentIndex !== null
        ? savedQueue.tracks[savedQueue.currentIndex]
        : null;
    const restoredIndex =
      prevCurrent && isTrackFromActiveProvider(prevCurrent)
        ? Math.max(0, filteredQueue.findIndex((t) => t.id === prevCurrent.id))
        : filteredQueue.length > 0
          ? 0
          : null;
    const restoredPos =
      prevCurrent && isTrackFromActiveProvider(prevCurrent)
        ? savedQueue.positionSeconds
        : 0;

    set({
      config: cfg,
      volume: cfg.volume,
      queue: filteredQueue,
      currentIndex: restoredIndex,
      position: restoredPos,
      shuffle: savedQueue.shuffle,
      repeat: savedQueue.repeat || "off",
      initialized: true,
    });

    const restored = get().currentTrack();
    if (restored) {
      set({ duration: restored.durationSeconds ?? 0 });
      const coverForAccent =
        useOfflineStore.getState().offlineCoverUrl(restored.id) ??
        restored.thumbnailUrl;
      void extractAccentColor(coverForAccent).then((color) => {
        useUiStore.getState().setAccentColor(color);
      });
      set({
        currentQualityBadge: restored.qualityBadge ?? null,
        isDrmPlayback: false,
      });
      void api
        .getTrackQualityBadge(restored.id, trackProvider(restored))
        .then((badge) => {
          if (badge && get().currentTrack()?.id === restored.id) {
            set({ currentQualityBadge: badge });
          }
        })
        .catch(() => {});
      void audioEngine
        .loadAndPlay(streamKeyForTrack(restored), restoredPos, false)
        .catch(() => {});
      syncSystemPlayback(restored, false, restoredPos, restored.durationSeconds ?? 0, true);
    }
  },

  playTrack: async (track, list, indexInList, playlistId) => {
    const prevTrack = get().currentTrack();
    const prevPos = getActivePlaybackPosition();
    if (prevTrack) {
      if (prevTrack.id === track.id) {
        sendTasteSignal("manual_play", track);
      } else if (
        prevPos >= 2 &&
        prevPos <= 18 &&
        !trackHasSeeked &&
        completedRecordedForTrackId !== prevTrack.id
      ) {
        sendTasteSignal("early_skip", prevTrack);
      }
    }
    if (useUiStore.getState().currentRoute().name === "search" && prevTrack?.id !== track.id) {
      sendTasteSignal("manual_play", track);
    }
    trackHasSeeked = false;
    playbackReportedForTrackId = null;
    completedRecordedForTrackId = null;
    prefetchedNextForTrackId = null;
    if (list !== undefined) {
      consecutiveUnavailableSkips = 0;
    }

    pendingSwapTargetIndex = null;
    let nextQueue = list && list.length > 0 ? [...list] : [track];
    let nextIdx =
      indexInList !== undefined && indexInList >= 0 && indexInList < nextQueue.length
        ? indexInList
        : nextQueue.findIndex((t) => t.id === track.id);

    if (nextIdx === -1) {
      nextQueue = [track, ...nextQueue];
      nextIdx = 0;
    }

    const prov = trackProvider(track);
    const offlineMeta = useOfflineStore
      .getState()
      .tracks.find((t) => t.id === track.id);
    const initialBadge = offlineMeta
      ? "OFFLINE"
      : (track.qualityBadge ??
        (prov === "spotify"
          ? "160K OPUS"
          : prov === "apple"
            ? useLibraryStore.getState().allStatuses.apple.account?.isPremium
              ? "256K AAC"
              : "160K OPUS"
            : prov === "soundcloud"
              ? useLibraryStore.getState().allStatuses.soundcloud.account?.isPremium
                ? "256K AAC"
                : "128K MP3"
              : null));

    set({
      queue: nextQueue,
      currentIndex: nextIdx,
      position: 0,
      duration: track.durationSeconds ?? 0,
      loadingTrackId: track.id,
      playbackError: null,
      lyrics: null,
      lyricsTrackId: null,
      currentQualityBadge: initialBadge,
      isDrmPlayback: false,
    });

    scheduleQueuePersist(get());

    const coverForAccent =
      useOfflineStore.getState().offlineCoverUrl(track.id) ?? track.thumbnailUrl;
    void extractAccentColor(coverForAccent).then((color) => {
      useUiStore.getState().setAccentColor(color);
    });

    void api
      .getTrackQualityBadge(track.id, prov)
      .then((badge) => {
        if (badge && get().currentTrack()?.id === track.id) {
          set({ currentQualityBadge: badge });
        }
      })
      .catch(() => {});

    try {
      let playedViaAppleDrm = false;
      if (shouldUseAppleDrm(track)) {
        audioEngine.pause();
        playedViaAppleDrm = await applePlayer.playTrack(track.id, 0, true);
        if (playedViaAppleDrm) {
          set({
            isDrmPlayback: true,
            currentQualityBadge: track.qualityBadge ?? "256k AAC",
          });
        }
      } else {
        applePlayer.stop();
      }

      if (!playedViaAppleDrm) {
        applePlayer.stop();
        await audioEngine.loadAndPlay(streamKeyForTrack(track), 0, true);
      }

      syncSystemPlayback(track, true, 0, track.durationSeconds ?? 0, true);
      if (nextQueue.length > 1) {
        dispatchUpcomingPrefetch(get());
      }
      if (!track.durationSeconds && prov === "youtube") {
        void api
          .getTrackDuration(track.id)
          .then((d) => {
            if (d && d > 0 && get().currentTrack()?.id === track.id && get().duration <= 0) {
              set({ duration: d });
            }
          })
          .catch(() => {});
      }
    } catch (err) {
      if (get().currentTrack()?.id !== track.id) return;
      const isUnavailable = err instanceof Error && err.message === "TRACK_UNAVAILABLE";
      if (isUnavailable) {
        consecutiveUnavailableSkips += 1;
        useUiStore.getState().showToast("No disponible para reproducir");
        set({ loadingTrackId: null });
        if (consecutiveUnavailableSkips < 3 && get().queue.length > 1) {
          void get().next(false);
          return;
        }
      }
      const msg = isUnavailable
        ? "No disponible para reproducir"
        : "No se pudo reproducir esta canción";
      set({ loadingTrackId: null, playbackError: msg });
      useUiStore.getState().showToast(msg);
    }

    if ((!list || list.length <= 1) && !useOfflineStore.getState().isEffectivelyOffline()) {
      void api
        .getNextQueue(track.id, playlistId ?? track.playlistId)
        .then((radioTracks) => {
          const cur = get().currentTrack();
          if (!cur || cur.id !== track.id) return;
          const filtered = radioTracks.filter((r) => r.id !== track.id);
          if (filtered.length > 0) {
            set({ queue: [track, ...filtered], currentIndex: 0 });
            scheduleQueuePersist(get());
          }
        })
        .catch(() => {});
    }

    const ui = useUiStore.getState();
    if (ui.rightPanel === "lyrics" || ui.currentRoute().name === "lyrics") {
      void get().fetchLyricsForCurrent();
    }
  },

  addToQueue: (track) => {
    const { queue, currentIndex } = get();
    if (queue.length === 0) {
      void get().playTrack(track);
      return;
    }
    const nextQueue = [...queue, track];
    set({ queue: nextQueue, currentIndex: currentIndex ?? 0 });
    scheduleQueuePersist(get());
  },

  playNextInQueue: (track) => {
    const { queue, currentIndex } = get();
    if (queue.length === 0 || currentIndex === null) {
      void get().playTrack(track);
      return;
    }
    const nextQueue = [...queue];
    nextQueue.splice(currentIndex + 1, 0, track);
    set({ queue: nextQueue });
    scheduleQueuePersist(get());
  },

  removeFromQueue: (index) => {
    const { queue, currentIndex } = get();
    if (index < 0 || index >= queue.length) return;
    if (index === currentIndex) return;
    const nextQueue = queue.filter((_, i) => i !== index);
    let nextIdx = currentIndex;
    if (nextIdx !== null && index < nextIdx) {
      nextIdx -= 1;
    }
    set({ queue: nextQueue, currentIndex: nextIdx });
    scheduleQueuePersist(get());
  },

  jumpToQueueIndex: async (index) => {
    const { queue } = get();
    const target = queue[index];
    if (!target) return;
    await get().playTrack(target, queue, index);
  },

  togglePlay: async () => {
    const cur = get().currentTrack();
    if (!cur) return;

    if (applePlayer.isActive()) {
      if (get().isPlaying) {
        applePlayer.pause();
      } else {
        await applePlayer.resume().catch(async () => {
          await get().playTrack(cur, get().queue, get().currentIndex ?? 0);
        });
      }
      return;
    }

    if (get().isPlaying) {
      audioEngine.pause();
    } else {
      try {
        await audioEngine.play();
      } catch {
        try {
          if (shouldUseAppleDrm(cur)) {
            await get().playTrack(cur, get().queue, get().currentIndex ?? 0);
          } else {
            await audioEngine.loadAndPlay(streamKeyForTrack(cur), get().position, true);
          }
        } catch {
          const msg = "No se pudo reproducir esta canción";
          set({ loadingTrackId: null, playbackError: msg });
          useUiStore.getState().showToast(msg);
        }
      }
    }
  },

  next: async (manual = true) => {
    const { queue, currentIndex, repeat, shuffle, isPlaying, config } = get();
    if (queue.length === 0 || currentIndex === null) return;

    if (repeat === "one" && !manual) {
      const cur = queue[currentIndex];
      if (cur) {
        if (applePlayer.isActive()) {
          applePlayer.seek(0);
          await applePlayer.resume().catch(() => {});
        } else {
          audioEngine.seek(0);
          await audioEngine.play();
        }
      }
      return;
    }

    let nextIdx: number | null = null;
    if (shuffle && queue.length > 1) {
      do {
        nextIdx = Math.floor(Math.random() * queue.length);
      } while (nextIdx === currentIndex);
    } else if (currentIndex + 1 < queue.length) {
      nextIdx = currentIndex + 1;
    } else if (repeat === "all") {
      nextIdx = 0;
    }

    if (nextIdx !== null && queue[nextIdx]) {
      if (!manual) {
        const cur = queue[currentIndex];
        if (cur && completedRecordedForTrackId !== cur.id) {
          completedRecordedForTrackId = cur.id;
          sendTasteSignal("completed", cur);
        }
      }
      const nextTrack = queue[nextIdx];
      const mode = config?.mixMode ?? "dj";
      // Micro-mix (1.8s Bass Swap) on manual skip when DJ Mix mode is active & playing (non-DRM)
      if (
        manual &&
        mode === "dj" &&
        isPlaying &&
        !audioEngine.isMixing() &&
        !applePlayer.isActive() &&
        !shouldUseAppleDrm(nextTrack)
      ) {
        pendingSwapTargetIndex = nextIdx;
        try {
          await audioEngine.startMixTransition(streamKeyForTrack(nextTrack), 1.8);
          return;
        } catch {
          pendingSwapTargetIndex = null;
        }
      }
      await get().playTrack(nextTrack, queue, nextIdx);
    } else {
      const cur = queue[currentIndex];
      if (cur && !useOfflineStore.getState().isEffectivelyOffline()) {
        try {
          const radio = await api.getNextQueue(cur.id, cur.playlistId);
          const existingIds = new Set(queue.map((t) => t.id));
          const fresh = radio.filter((t) => !existingIds.has(t.id));
          if (fresh.length > 0) {
            const expanded = [...queue, ...fresh];
            const idx = currentIndex + 1;
            await get().playTrack(expanded[idx], expanded, idx);
            return;
          }
        } catch {
          // Fall through
        }
      }
      set({ isPlaying: false });
      syncSystemPlayback(cur ?? null, false, 0, 0, true);
    }
  },

  previous: async () => {
    const { queue, currentIndex } = get();
    if (queue.length === 0 || currentIndex === null) return;

    if (getActivePlaybackPosition() > 3) {
      get().seek(0);
      return;
    }

    const prevIdx = currentIndex > 0 ? currentIndex - 1 : queue.length - 1;
    if (queue[prevIdx]) {
      await get().playTrack(queue[prevIdx], queue, prevIdx);
    }
  },

  seek: (seconds) => {
    trackHasSeeked = true;
    const tr = get().currentTrack();
    const maxDur = get().duration || tr?.durationSeconds || 0;
    const clamped =
      maxDur > 0
        ? Math.max(0, Math.min(Math.max(0, maxDur - 0.1), seconds))
        : Math.max(0, seconds);
    if (applePlayer.isActive()) {
      applePlayer.seek(clamped);
    } else {
      audioEngine.seek(clamped, maxDur);
    }
    set({ position: clamped });
    if (tr) {
      syncSystemPlayback(tr, get().isPlaying, clamped, maxDur, true);
    }
  },

  setVolume: (vol) => {
    const clamped = Math.max(0, Math.min(1, vol));
    audioEngine.setVolume(clamped);
    audioEngine.setMuted(false);
    applePlayer.setVolume(clamped);
    applePlayer.setMuted(false);
    set({ volume: clamped, muted: false });

    const cfg = get().config;
    if (cfg) {
      const updated = { ...cfg, volume: clamped };
      set({ config: updated });
      void api.updateConfig(updated);
    }
  },

  toggleMute: () => {
    const nextMuted = !get().muted;
    audioEngine.setMuted(nextMuted);
    applePlayer.setMuted(nextMuted);
    set({ muted: nextMuted });
  },

  toggleShuffle: () => {
    set((s) => ({ shuffle: !s.shuffle }));
    scheduleQueuePersist(get());
  },

  cycleRepeat: () => {
    const order: RepeatMode[] = ["off", "all", "one"];
    const nextMode = order[(order.indexOf(get().repeat) + 1) % order.length];
    set({ repeat: nextMode });
    scheduleQueuePersist(get());
  },

  cycleMixMode: async () => {
    const cfg = get().config;
    if (!cfg) return;
    const order: MixMode[] = ["dj", "smooth", "normal"];
    const cur = cfg.mixMode ?? "dj";
    const nextMode = order[(order.indexOf(cur) + 1) % order.length];
    await get().updateConfig({ ...cfg, mixMode: nextMode });
    const labels: Record<MixMode, string> = {
      dj: "Modo Mix DJ activado (Bass Swap)",
      smooth: "Crossfade Suave activado",
      normal: "Transición Normal (Gapless)",
    };
    useUiStore.getState().showToast(labels[nextMode]);
  },

  fetchLyricsForCurrent: async (force = false) => {
    const track = get().currentTrack();
    if (!track) return;
    if (!force && get().lyricsTrackId === track.id && get().lyrics) return;

    set({ lyricsLoading: true, lyricsTrackId: track.id });
    try {
      const artistName = track.artists[0]?.name ?? "";
      const data = await api.getLyrics(
        track.id,
        track.title,
        artistName,
        track.durationSeconds,
      );
      if (get().currentTrack()?.id === track.id) {
        set({ lyrics: data, lyricsLoading: false });
      }
    } catch {
      if (get().currentTrack()?.id === track.id) {
        set({
          lyrics: { lines: [], synced: false, source: "none", plainText: null },
          lyricsLoading: false,
        });
      }
    }
  },

  stopAndResetPlayback: () => {
    pendingSwapTargetIndex = null;
    if (persistTimer !== null) {
      window.clearTimeout(persistTimer);
      persistTimer = null;
    }
    applePlayer.stop();
    audioEngine.stopPlayback();
    set({
      queue: [],
      currentIndex: null,
      isPlaying: false,
      isMixing: false,
      isDrmPlayback: false,
      currentQualityBadge: null,
      position: 0,
      duration: 0,
      loadingTrackId: null,
      playbackError: null,
      lyrics: null,
      lyricsLoading: false,
      lyricsTrackId: null,
    });
    void api.savePersistedQueue({
      tracks: [],
      currentIndex: null,
      positionSeconds: 0,
      shuffle: get().shuffle,
      repeat: get().repeat,
    });
    void api.syncPlaybackState(null, false, 0);
  },

  updateConfig: async (next) => {
    const saved = await api.updateConfig(next);
    audioEngine.setVolume(saved.volume);
    audioEngine.setEqualizer(saved.equalizerEnabled, saved.equalizerGains);
    audioEngine.setNormalization(saved.normalizationEnabled);
    audioEngine.setMixSettings(saved.mixMode ?? "dj", saved.mixDurationSeconds ?? 8);
    useThemeStore
      .getState()
      .applyFromConfig(
        saved.activeProvider ?? "youtube",
        saved.themePreference ?? "auto",
        saved.performanceMode ?? "auto",
      );
    set({ config: saved, volume: saved.volume });
  },
}));
