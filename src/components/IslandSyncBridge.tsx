import { useEffect, useRef } from "react";
import { events, api } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { usePlayerStore } from "../store/usePlayerStore";
import type { IslandSyncState } from "../types/music";

function buildIslandSyncSnapshot(): IslandSyncState {
  const player = usePlayerStore.getState();
  const lib = useLibraryStore.getState();
  const track = player.currentTrack();
  return {
    track,
    isPlaying: player.isPlaying,
    currentTime: player.position,
    duration: player.duration,
    volume: player.volume,
    muted: player.muted,
    isLiked: track ? lib.isTrackLiked(track) : false,
    mixMode: player.config?.mixMode ?? "dj",
    isMixing: player.isMixing,
  };
}

export function IslandSyncBridge() {
  const trackId = usePlayerStore((s) => {
    const idx = s.currentIndex;
    return idx !== null ? s.queue[idx]?.id ?? null : null;
  });
  const isPlaying = usePlayerStore((s) => s.isPlaying);
  const duration = usePlayerStore((s) => s.duration);
  const volume = usePlayerStore((s) => s.volume);
  const muted = usePlayerStore((s) => s.muted);
  const isMixing = usePlayerStore((s) => s.isMixing);
  const mixMode = usePlayerStore((s) => s.config?.mixMode ?? "dj");
  const likedOverrides = useLibraryStore((s) => s.likedOverrides);

  const visibleRef = useRef(false);
  const playingRef = useRef(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    playingRef.current = isPlaying;
  }, [isPlaying]);

  useEffect(() => {
    const pushSync = () => {
      void events.emitToIsland("player:state_sync", buildIslandSyncSnapshot()).catch(() => {});
    };

    const startOrStopTimer = (visible: boolean) => {
      visibleRef.current = visible;
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current);
        timerRef.current = null;
      }
      if (visible) {
        pushSync();
        timerRef.current = window.setInterval(() => {
          if (visibleRef.current && playingRef.current) {
            pushSync();
          }
        }, 250);
      }
    };

    void api
      .getIslandState()
      .then((snap) => startOrStopTimer(snap.visible))
      .catch(() => {});

    const unlisteners: Promise<() => void>[] = [];

    unlisteners.push(
      events.onIslandVisibility((visible) => {
        startOrStopTimer(visible);
      }),
    );

    unlisteners.push(
      events.onPlayerRequestSync(() => {
        pushSync();
      }),
    );

    unlisteners.push(
      events.onPlayerRemoteControl((action) => {
        const player = usePlayerStore.getState();
        const lib = useLibraryStore.getState();
        switch (action.type) {
          case "togglePlay":
            void player.togglePlay().then(pushSync);
            break;
          case "next":
            void player.next(true).then(pushSync);
            break;
          case "previous":
            void player.previous().then(pushSync);
            break;
          case "seek":
            player.seek(action.seconds);
            pushSync();
            break;
          case "setVolume":
            player.setVolume(action.volume);
            pushSync();
            break;
          case "toggleMute":
            player.toggleMute();
            pushSync();
            break;
          case "toggleLike": {
            const tr = player.currentTrack();
            if (tr) {
              void lib.toggleLike(tr).then(pushSync);
            }
            break;
          }
          case "cycleMixMode":
            void player.cycleMixMode().then(pushSync);
            break;
        }
      }),
    );

    return () => {
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current);
      }
      unlisteners.forEach((p) => void p.then((u) => u()));
    };
  }, []);

  useEffect(() => {
    void events.emitToIsland("player:state_sync", buildIslandSyncSnapshot()).catch(() => {});
  }, [trackId, isPlaying, duration, volume, muted, isMixing, mixMode, likedOverrides]);

  return null;
}
