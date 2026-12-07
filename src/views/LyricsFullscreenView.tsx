import { useEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  Heart,
  Minus,
  Pause,
  Play,
  Plus,
  RefreshCw,
  SkipBack,
  SkipForward,
} from "lucide-react";
import { resizeCoverUrl, TrackCover } from "../components/TrackCover";
import {
  hasLongGapAfter,
  isInstrumentalLine,
  useSyncedLyricsClock,
} from "../lib/lyricsSync";
import { useLibraryStore } from "../store/useLibraryStore";
import { useOfflineStore } from "../store/useOfflineStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useThemeStore } from "../store/useThemeStore";
import { useUiStore } from "../store/useUiStore";
import { formatTime } from "../types/music";

function InstrumentalDots({ active }: { active: boolean }) {
  return (
    <span className="inline-flex items-center gap-2 py-1" aria-label="Instrumental">
      <span
        className={`w-2.5 h-2.5 rounded-full transition-all ${
          active ? "bg-white animate-bounce" : "bg-white/40"
        }`}
        style={{ animationDelay: "0ms" }}
      />
      <span
        className={`w-2.5 h-2.5 rounded-full transition-all ${
          active ? "bg-white animate-bounce" : "bg-white/40"
        }`}
        style={{ animationDelay: "160ms" }}
      />
      <span
        className={`w-2.5 h-2.5 rounded-full transition-all ${
          active ? "bg-white animate-bounce" : "bg-white/40"
        }`}
        style={{ animationDelay: "320ms" }}
      />
    </span>
  );
}

export function LyricsFullscreenView() {
  const {
    currentTrack,
    isPlaying,
    duration,
    loadingTrackId,
    lyrics,
    lyricsLoading,
    fetchLyricsForCurrent,
    togglePlay,
    next,
    previous,
    seek,
  } = usePlayerStore();
  const { isTrackLiked, toggleLike } = useLibraryStore();
  const { goBack, navigate, accentColor } = useUiStore();
  const isLightPerf = useThemeStore((s) => s.effectivePerf() === "light");

  const track = currentTrack();
  const liked = isTrackLiked(track);

  const { activeIndex, preciseTimeSec, offsetSec, adjustOffset, resetOffset } =
    useSyncedLyricsClock(track?.id, lyrics, isPlaying, true);

  const activeRef = useRef<HTMLButtonElement | null>(null);
  const scrollPauseUntilRef = useRef<number>(0);
  const progressRef = useRef<HTMLDivElement | null>(null);
  const [hoverPct, setHoverPct] = useState<number | null>(null);
  const [hoverTime, setHoverTime] = useState(0);
  const [isDragging, setIsDragging] = useState(false);
  const [dragTime, setDragTime] = useState(0);

  useEffect(() => {
    if (track) {
      void fetchLyricsForCurrent();
    }
  }, [track?.id, fetchLyricsForCurrent]);

  useEffect(() => {
    if (!lyrics?.synced || activeIndex < 0) return;
    if (Date.now() < scrollPauseUntilRef.current) return;
    activeRef.current?.scrollIntoView({
      behavior: "smooth",
      block: "center",
    });
  }, [activeIndex, lyrics?.synced]);

  if (!track) {
    return (
      <div className="h-full flex flex-col items-center justify-center gap-4 text-sm text-zinc-400">
        <p>Reproduce una canción para ver las letras inmersivas.</p>
        <button
          onClick={goBack}
          className="px-4 py-2 rounded-xl bg-white/[0.08] hover:bg-white/[0.14] text-zinc-200 text-xs"
        >
          Volver
        </button>
      </div>
    );
  }

  const effectiveDuration = duration > 0 ? duration : track.durationSeconds ?? 0;
  const displayTime = isDragging ? dragTime : preciseTimeSec;
  const progressPct =
    effectiveDuration > 0
      ? Math.min(100, Math.max(0, (displayTime / effectiveDuration) * 100))
      : 0;

  const coverUrl =
    useOfflineStore.getState().offlineCoverUrl(track.id) ||
    track.thumbnailUrl ||
    `https://i.ytimg.com/vi/${track.id}/hqdefault.jpg`;
  const coverBlurUrl = resizeCoverUrl(coverUrl, "sm");

  const computeTimeFromX = (clientX: number) => {
    const rect = progressRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || effectiveDuration <= 0) return null;
    const pct = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return { pct: pct * 100, time: pct * effectiveDuration };
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const res = computeTimeFromX(e.clientX);
    if (!res) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    setIsDragging(true);
    setDragTime(res.time);
    setHoverPct(res.pct);
    setHoverTime(res.time);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const res = computeTimeFromX(e.clientX);
    if (!res) return;
    setHoverPct(res.pct);
    setHoverTime(res.time);
    if (isDragging) setDragTime(res.time);
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!isDragging) return;
    const res = computeTimeFromX(e.clientX);
    const target = res ? res.time : dragTime;
    setIsDragging(false);
    seek(target);
    try {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
    } catch {
      // ignore
    }
  };

  return (
    <div className="relative h-full w-full overflow-hidden flex flex-col bg-[#08080b]">
      {/* Mesh Gradient Background (static radial in light mode, animated blur layers in normal mode) */}
      <div className="pointer-events-none absolute inset-0 overflow-hidden">
        {!isLightPerf ? (
          <>
            <div
              className="absolute top-1/2 left-1/3 w-[320px] h-[320px] -translate-x-1/2 -translate-y-1/2 scale-[3.4] animate-mesh-a"
              style={{
                backgroundImage: `url(${coverBlurUrl})`,
                backgroundSize: "cover",
                backgroundPosition: "center",
                filter: "blur(64px) saturate(180%) brightness(0.45)",
                willChange: "transform",
              }}
            />
            <div
              className="absolute top-1/2 left-2/3 w-[320px] h-[320px] -translate-x-1/2 -translate-y-1/2 scale-[3.4] opacity-75 animate-mesh-b"
              style={{
                backgroundImage: `url(${coverBlurUrl})`,
                backgroundSize: "cover",
                backgroundPosition: "center",
                filter: "blur(72px) saturate(190%) brightness(0.42)",
                willChange: "transform",
              }}
            />
            <div
              className="absolute inset-0 opacity-35"
              style={{
                background: `radial-gradient(circle at 22% 45%, ${accentColor}, transparent 68%)`,
              }}
            />
            <div className="absolute inset-0 bg-black/35" />
          </>
        ) : (
          <div
            className="absolute inset-0"
            style={{
              background: `radial-gradient(circle at 22% 42%, ${accentColor}44, #08080b 72%)`,
            }}
          />
        )}
      </div>

      {/* Top Floating Bar */}
      <div className="relative px-8 pt-5 flex items-center justify-between z-10">
        <button
          onClick={goBack}
          className="px-3.5 py-1.5 rounded-full bg-[rgba(18,18,22,0.92)] hover:bg-white/[0.16] border border-white/[0.12] text-xs font-medium text-white flex items-center gap-1.5 transition-colors"
        >
          <ArrowLeft className="w-3.5 h-3.5" />
          Volver
        </button>

        {/* Sync Offset Control */}
        {lyrics?.synced && (
          <div className="flex items-center gap-1 px-2 py-1 rounded-full bg-[rgba(18,18,22,0.92)] border border-white/[0.1] text-[11px] text-zinc-200">
            <button
              onClick={() => adjustOffset(-0.25)}
              className="w-6 h-6 rounded-full hover:bg-white/[0.12] flex items-center justify-center transition-colors"
              title="Adelantar letra (-0.25s)"
            >
              <Minus className="w-3 h-3" />
            </button>
            <button
              onClick={resetOffset}
              className="px-2 py-0.5 rounded-full hover:bg-white/[0.1] tabular-nums font-medium transition-colors"
              title="Restablecer sincronización a 0s"
            >
              {Math.abs(offsetSec) < 0.01
                ? "Sincronización"
                : `${offsetSec > 0 ? "+" : ""}${offsetSec.toFixed(2)}s`}
            </button>
            <button
              onClick={() => adjustOffset(0.25)}
              className="w-6 h-6 rounded-full hover:bg-white/[0.12] flex items-center justify-center transition-colors"
              title="Retrasar letra (+0.25s)"
            >
              <Plus className="w-3 h-3" />
            </button>
          </div>
        )}
      </div>

      {/* 2 Balanced Columns (~40% Left / ~60% Right) */}
      <div className="relative flex-1 min-h-0 grid grid-cols-1 lg:grid-cols-[40fr_60fr] gap-10 px-8 lg:px-14 pb-8 pt-4 items-center max-w-7xl mx-auto w-full z-10">
        {/* Left Column (~40%): Artwork + Meta + Controls */}
        <div className="flex flex-col items-center lg:items-start justify-center space-y-5 max-w-[360px] mx-auto w-full">
          <TrackCover
            src={track.thumbnailUrl}
            videoId={track.id}
            alt={track.title}
            size="lg"
            className="w-64 h-64 sm:w-80 sm:h-80 rounded-2xl object-cover shadow-[0_24px_60px_rgba(0,0,0,0.65)] border border-white/15"
            iconClassName="w-16 h-16"
          />

          <div className="w-full flex items-start justify-between gap-3">
            <div className="min-w-0">
              <h2 className="text-2xl font-bold text-white truncate">{track.title}</h2>
              <p className="text-sm text-white/75 font-medium truncate mt-0.5">
                {track.artists.map((a, idx) => (
                  <span key={`${a.name}-${idx}`}>
                    {idx > 0 && ", "}
                    {a.id ? (
                      <button
                        onClick={() => navigate({ name: "artist", id: a.id!, label: a.name })}
                        className="hover:text-white hover:underline transition-colors"
                      >
                        {a.name}
                      </button>
                    ) : (
                      a.name
                    )}
                  </span>
                ))}
              </p>
            </div>
            <button
              onClick={() => void toggleLike(track)}
              className={`p-2 rounded-full bg-white/[0.08] hover:bg-white/[0.14] transition-colors shrink-0 ${
                liked ? "text-[var(--accent-text)] animate-heart-pop" : "text-white/70 hover:text-white"
              }`}
              title={liked ? "Quitar Me gusta" : "Me gusta"}
            >
              <Heart className={`w-4 h-4 ${liked ? "fill-[var(--accent-text)]" : ""}`} />
            </button>
          </div>

          {/* Mini Progress Bar */}
          <div className="w-full space-y-1.5">
            <div
              ref={progressRef}
              onPointerDown={handlePointerDown}
              onPointerMove={handlePointerMove}
              onPointerUp={handlePointerUp}
              onPointerCancel={() => setIsDragging(false)}
              onMouseLeave={() => {
                if (!isDragging) setHoverPct(null);
              }}
              className="group relative w-full h-4 flex items-center cursor-pointer touch-none"
            >
              {hoverPct !== null && (
                <div
                  style={{ left: `${hoverPct}%` }}
                  className="absolute -top-7 -translate-x-1/2 px-1.5 py-0.5 rounded bg-black/80 border border-white/15 text-[10px] text-white tabular-nums pointer-events-none"
                >
                  {formatTime(hoverTime)}
                </div>
              )}
              <div className="w-full h-1.5 rounded-full bg-white/20 overflow-hidden">
                <div
                  style={{ width: `${progressPct}%` }}
                  className="h-full bg-white rounded-full"
                />
              </div>
            </div>
            <div className="flex justify-between text-[11px] text-white/60 tabular-nums">
              <span>{formatTime(displayTime)}</span>
              <span>{formatTime(effectiveDuration)}</span>
            </div>
          </div>

          {/* Clean Playback Controls */}
          <div className="w-full flex items-center justify-center gap-6 pt-1">
            <button
              onClick={() => void previous()}
              className="p-2 rounded-full text-white/80 hover:text-white hover:bg-white/[0.08] transition-colors"
              title="Anterior"
            >
              <SkipBack className="w-5 h-5 fill-current" />
            </button>
            <button
              onClick={() => void togglePlay()}
              className="w-12 h-12 rounded-full bg-white text-black hover:scale-105 active:scale-95 flex items-center justify-center shadow-xl transition-transform"
              title={isPlaying ? "Pausar" : "Reproducir"}
            >
              {loadingTrackId ? (
                <span className="w-5 h-5 rounded-full border-2 border-black border-t-transparent animate-spin" />
              ) : isPlaying ? (
                <Pause className="w-5 h-5 fill-black" />
              ) : (
                <Play className="w-5 h-5 fill-black ml-0.5" />
              )}
            </button>
            <button
              onClick={() => void next(true)}
              className="p-2 rounded-full text-white/80 hover:text-white hover:bg-white/[0.08] transition-colors"
              title="Siguiente"
            >
              <SkipForward className="w-5 h-5 fill-current" />
            </button>
          </div>
        </div>

        {/* Right Column (~60%): Large Apple Music Lyrics */}
        <div
          onWheel={() => {
            scrollPauseUntilRef.current = Date.now() + 3000;
          }}
          className="h-full max-h-[calc(100vh-150px)] overflow-y-auto no-scrollbar lyrics-fade-mask pr-4 py-24 space-y-6"
        >
          {lyricsLoading ? (
            <div className="h-full flex items-center justify-center gap-3 text-white/75 text-base">
              <span className="w-5 h-5 rounded-full border-2 border-white border-t-transparent animate-spin" />
              Buscando letra...
            </div>
          ) : !lyrics || lyrics.lines.length === 0 ? (
            <div className="h-full flex flex-col items-center justify-center text-center space-y-4 px-6">
              <p className="text-xl font-semibold text-white/80">
                No hay letra disponible para esta canción
              </p>
              <button
                onClick={() => void fetchLyricsForCurrent(true)}
                className="px-4 py-2 rounded-full bg-white/[0.1] hover:bg-white/[0.18] border border-white/[0.14] text-xs font-medium text-white flex items-center gap-2 transition-colors"
              >
                <RefreshCw className="w-3.5 h-3.5" />
                Reintentar búsqueda
              </button>
            </div>
          ) : (
            lyrics.lines.map((line, i) => {
              const nextLine = lyrics.lines[i + 1];
              const isActive = lyrics.synced && i === activeIndex;
              const isPast = lyrics.synced && activeIndex > i;
              const isInstrumental = isInstrumentalLine(line, nextLine);
              const showGapAfter = !isInstrumental && hasLongGapAfter(line, nextLine);

              return (
                <div key={i} className="space-y-4">
                  <button
                    ref={isActive ? activeRef : undefined}
                    disabled={!lyrics.synced || line.timeMs === null}
                    onClick={() => {
                      if (line.timeMs !== null) {
                        scrollPauseUntilRef.current = 0;
                        seek(line.timeMs / 1000);
                      }
                    }}
                    className={`block w-full text-left font-bold leading-snug origin-left transition-all duration-300 ${
                      lyrics.synced ? "cursor-pointer" : "cursor-default"
                    } ${
                      isActive
                        ? "text-3xl xl:text-4xl text-white scale-100 opacity-100 blur-0 drop-shadow-[0_2px_18px_rgba(255,255,255,0.28)]"
                        : isPast
                        ? `text-2xl xl:text-3xl ${isLightPerf ? "text-white/35" : "text-white/30 scale-[0.94] blur-[1.5px] hover:blur-0"} hover:text-white/80`
                        : lyrics.synced
                        ? `text-2xl xl:text-3xl ${isLightPerf ? "text-white/35" : "text-white/40 scale-[0.94] blur-[1.5px] hover:blur-0"} hover:text-white/80`
                        : "text-2xl text-white/85"
                    }`}
                  >
                    {isInstrumental ? <InstrumentalDots active={isActive} /> : line.text}
                  </button>

                  {showGapAfter && (
                    <div className="pl-1">
                      <InstrumentalDots active={isActive} />
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
