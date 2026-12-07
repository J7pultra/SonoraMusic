import { useCallback, useEffect, useState } from "react";
import { audioEngine } from "./audioEngine";
import type { LyricLine, LyricsData } from "../types/music";

const VISUAL_LEAD_SECONDS = 0.12;
const OFFSET_STORAGE_PREFIX = "sonora_lyrics_offset_";

export function loadTrackLyricsOffset(videoId: string | undefined | null): number {
  if (!videoId || typeof window === "undefined") return 0;
  try {
    const raw = window.localStorage.getItem(`${OFFSET_STORAGE_PREFIX}${videoId}`);
    if (!raw) return 0;
    const val = parseFloat(raw);
    return Number.isFinite(val) ? val : 0;
  } catch {
    return 0;
  }
}

export function saveTrackLyricsOffset(videoId: string | undefined | null, offsetSec: number) {
  if (!videoId || typeof window === "undefined") return;
  try {
    if (Math.abs(offsetSec) < 0.001) {
      window.localStorage.removeItem(`${OFFSET_STORAGE_PREFIX}${videoId}`);
    } else {
      window.localStorage.setItem(`${OFFSET_STORAGE_PREFIX}${videoId}`, offsetSec.toFixed(2));
    }
  } catch {
    // ignore storage errors
  }
}

export function isInstrumentalLine(
  line: LyricLine,
  nextLine: LyricLine | undefined,
): boolean {
  const trimmed = line.text.trim();
  if (trimmed === "" || trimmed === "♪" || trimmed === "♫" || trimmed === "...") {
    return true;
  }
  if (
    line.timeMs !== null &&
    nextLine?.timeMs !== null &&
    nextLine?.timeMs !== undefined &&
    nextLine.timeMs - line.timeMs > 5000 &&
    trimmed.length === 0
  ) {
    return true;
  }
  return false;
}

export function hasLongGapAfter(
  line: LyricLine,
  nextLine: LyricLine | undefined,
): boolean {
  if (line.timeMs === null || nextLine?.timeMs === null || nextLine?.timeMs === undefined) {
    return false;
  }
  return nextLine.timeMs - line.timeMs > 5000;
}

export function useSyncedLyricsClock(
  trackId: string | undefined | null,
  lyrics: LyricsData | null,
  isPlaying: boolean,
  active: boolean,
) {
  const [offsetSec, setOffsetSec] = useState<number>(() => loadTrackLyricsOffset(trackId));
  const [activeIndex, setActiveIndex] = useState<number>(-1);
  const [preciseTimeSec, setPreciseTimeSec] = useState<number>(() =>
    audioEngine.getPreciseCurrentTime(),
  );

  useEffect(() => {
    setOffsetSec(loadTrackLyricsOffset(trackId));
  }, [trackId]);

  const adjustOffset = useCallback(
    (delta: number) => {
      setOffsetSec((prev) => {
        const next = Math.round((prev + delta) * 100) / 100;
        saveTrackLyricsOffset(trackId, next);
        return next;
      });
    },
    [trackId],
  );

  const resetOffset = useCallback(() => {
    setOffsetSec(0);
    saveTrackLyricsOffset(trackId, 0);
  }, [trackId]);

  useEffect(() => {
    if (!active) return;

    const computeIndex = (timeSec: number) => {
      if (!lyrics?.synced || lyrics.lines.length === 0) return -1;
      // Positive offset makes lyrics appear earlier (adds to playback clock)
      const effectiveMs = (timeSec + VISUAL_LEAD_SECONDS + offsetSec) * 1000;
      let idx = -1;
      for (let i = 0; i < lyrics.lines.length; i++) {
        const t = lyrics.lines[i].timeMs;
        if (t !== null && t <= effectiveMs) {
          idx = i;
        } else if (t !== null && t > effectiveMs) {
          break;
        }
      }
      return idx;
    };

    const curNow = audioEngine.getPreciseCurrentTime();
    setPreciseTimeSec(curNow);
    setActiveIndex(computeIndex(curNow));

    if (!isPlaying || !lyrics?.synced) {
      return;
    }

    let rafId = 0;
    let lastTickMs = 0;
    const tick = (nowMs: number) => {
      const isLight =
        typeof document !== "undefined" &&
        document.documentElement.getAttribute("data-perf") === "light";
      const minIntervalMs = isLight ? 42 : 0; // ~24 FPS in light mode vs 60+ FPS in normal mode
      if (!isLight || nowMs - lastTickMs >= minIntervalMs) {
        lastTickMs = nowMs;
        const t = audioEngine.getPreciseCurrentTime();
        setPreciseTimeSec(t);
        const nextIdx = computeIndex(t);
        setActiveIndex((prev) => (prev === nextIdx ? prev : nextIdx));
      }
      rafId = requestAnimationFrame(tick);
    };

    rafId = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(rafId);
  }, [active, isPlaying, lyrics, offsetSec]);

  return {
    activeIndex,
    preciseTimeSec,
    offsetSec,
    adjustOffset,
    resetOffset,
  };
}
