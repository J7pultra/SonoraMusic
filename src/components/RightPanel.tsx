import { useEffect, useRef } from "react";
import { AnimatePresence, motion } from "framer-motion";
import {
  ListMusic,
  Maximize2,
  Mic2,
  Minus,
  Play,
  Plus,
  RefreshCw,
  Trash2,
  X,
} from "lucide-react";
import { TrackCover } from "./TrackCover";
import {
  hasLongGapAfter,
  isInstrumentalLine,
  useSyncedLyricsClock,
} from "../lib/lyricsSync";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import { formatTime } from "../types/music";

export function RightPanel() {
  const { rightPanel, setRightPanel, navigate, accentColor } = useUiStore();
  const {
    queue,
    currentIndex,
    currentTrack,
    isPlaying,
    jumpToQueueIndex,
    removeFromQueue,
    lyrics,
    lyricsLoading,
    fetchLyricsForCurrent,
    seek,
  } = usePlayerStore();

  const activeLineRef = useRef<HTMLButtonElement | null>(null);
  const scrollPauseUntilRef = useRef<number>(0);
  const track = currentTrack();

  const { activeIndex, offsetSec, adjustOffset, resetOffset } =
    useSyncedLyricsClock(
      track?.id,
      lyrics,
      isPlaying,
      rightPanel === "lyrics",
    );

  useEffect(() => {
    if (rightPanel === "lyrics" && track) {
      void fetchLyricsForCurrent();
    }
  }, [rightPanel, track?.id, fetchLyricsForCurrent]);

  useEffect(() => {
    if (rightPanel !== "lyrics" || !lyrics?.synced || activeIndex < 0) return;
    if (Date.now() < scrollPauseUntilRef.current) return;
    activeLineRef.current?.scrollIntoView({
      behavior: "smooth",
      block: "center",
    });
  }, [activeIndex, rightPanel, lyrics?.synced]);

  const upcoming =
    currentIndex !== null
      ? queue.map((t, idx) => ({ track: t, idx })).slice(currentIndex + 1)
      : [];

  return (
    <AnimatePresence>
      {rightPanel !== "none" && (
        <motion.aside
          key="right-panel"
          initial={{ x: 40, opacity: 0 }}
          animate={{ x: 0, opacity: 1 }}
          exit={{ x: 40, opacity: 0 }}
          transition={{ duration: 0.22, ease: [0.22, 1, 0.36, 1] }}
          className="relative w-[340px] shrink-0 h-full bg-[var(--bg-surface)]/90 border-l border-white/[0.07] flex flex-col overflow-hidden"
          style={
            rightPanel === "lyrics" && track
              ? {
                  background: `linear-gradient(180deg, color-mix(in srgb, ${accentColor} 22%, #111116) 0%, #101015 100%)`,
                }
              : undefined
          }
        >
          {/* Header */}
          <div className="h-12 px-3 flex items-center justify-between border-b border-white/[0.07] shrink-0 z-10">
            <div className="flex items-center gap-1 p-1 rounded-lg bg-white/[0.05]">
              <button
                onClick={() => setRightPanel("queue")}
                className={`relative px-3 py-1 rounded-md text-xs font-medium flex items-center gap-1.5 transition-colors ${
                  rightPanel === "queue"
                    ? "text-white"
                    : "text-zinc-400 hover:text-white"
                }`}
              >
                {rightPanel === "queue" && (
                  <motion.div
                    layoutId="right-panel-tab"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-md bg-white/[0.12] pointer-events-none"
                  />
                )}
                <ListMusic className="relative z-10 w-3.5 h-3.5" />
                <span className="relative z-10">A continuación</span>
              </button>
              <button
                onClick={() => setRightPanel("lyrics")}
                className={`relative px-3 py-1 rounded-md text-xs font-medium flex items-center gap-1.5 transition-colors ${
                  rightPanel === "lyrics"
                    ? "text-white"
                    : "text-zinc-400 hover:text-white"
                }`}
              >
                {rightPanel === "lyrics" && (
                  <motion.div
                    layoutId="right-panel-tab"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-md bg-white/[0.12] pointer-events-none"
                  />
                )}
                <Mic2 className="relative z-10 w-3.5 h-3.5" />
                <span className="relative z-10">Letras</span>
              </button>
            </div>

        <div className="flex items-center gap-1">
          {rightPanel === "lyrics" && track && (
            <button
              onClick={() => {
                setRightPanel("none");
                navigate({ name: "lyrics" });
              }}
              className="p-1.5 rounded-lg text-zinc-300 hover:text-white hover:bg-white/[0.08] transition-colors"
              title="Expandir a pantalla completa"
            >
              <Maximize2 className="w-3.5 h-3.5" />
            </button>
          )}
          <button
            onClick={() => setRightPanel("none")}
            className="p-1.5 rounded-lg text-zinc-400 hover:text-white hover:bg-white/[0.07] transition-colors"
            title="Cerrar panel"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* Body */}
      <AnimatePresence mode="wait" initial={false}>
        {rightPanel === "queue" ? (
          <motion.div
            key="panel-queue"
            initial={{ x: -12, opacity: 0 }}
            animate={{ x: 0, opacity: 1 }}
            exit={{ x: -12, opacity: 0 }}
            transition={{ duration: 0.16, ease: [0.22, 1, 0.36, 1] }}
            className="flex-1 overflow-y-auto sonora-scroll p-3 space-y-4"
          >
          {track && (
            <div>
              <div className="px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-500">
                Reproduciendo
              </div>
              <div className="flex items-center gap-3 p-2.5 rounded-xl bg-white/[0.07] border border-white/[0.08]">
                <TrackCover
                  src={track.thumbnailUrl}
                  videoId={track.id}
                  alt={track.title}
                  className="w-10 h-10 rounded-lg object-cover shrink-0"
                  iconClassName="w-4 h-4"
                />
                <div className="min-w-0 flex-1">
                  <div className="text-[13px] font-semibold text-[var(--accent-text)] truncate">
                    {track.title}
                  </div>
                  <div className="text-xs text-zinc-400 truncate">
                    {track.artists.map((a) => a.name).join(", ")}
                  </div>
                </div>
              </div>
            </div>
          )}

          <div>
            <div className="px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-500">
              Cola ({upcoming.length})
            </div>
            {upcoming.length === 0 ? (
              <div className="px-2 py-6 text-xs text-zinc-500 text-center">
                No hay más canciones en la cola.
              </div>
            ) : (
              <div className="space-y-1">
                {upcoming.map(({ track: t, idx }) => (
                  <div
                    key={`${t.id}-${idx}`}
                    className="group flex items-center gap-2.5 p-2 rounded-xl hover:bg-white/[0.06] transition-colors"
                  >
                    <button
                      onClick={() => void jumpToQueueIndex(idx)}
                      className="relative w-9 h-9 rounded-lg overflow-hidden shrink-0 bg-zinc-800"
                    >
                      <TrackCover
                        src={t.thumbnailUrl}
                        videoId={t.id}
                        alt={t.title}
                        className="w-full h-full object-cover"
                        iconClassName="w-3.5 h-3.5"
                      />
                      <span className="absolute inset-0 bg-black/55 opacity-0 group-hover:opacity-100 flex items-center justify-center">
                        <Play className="w-3.5 h-3.5 text-white fill-white" />
                      </span>
                    </button>
                    <div
                      onClick={() => void jumpToQueueIndex(idx)}
                      className="min-w-0 flex-1 cursor-pointer"
                    >
                      <div className="text-xs font-medium text-zinc-100 truncate">
                        {t.title}
                      </div>
                      <div className="text-[11px] text-zinc-400 truncate">
                        {t.artists.map((a) => a.name).join(", ")}
                      </div>
                    </div>
                    <span className="text-[11px] text-zinc-500 tabular-nums">
                      {t.durationText ?? formatTime(t.durationSeconds)}
                    </span>
                    <button
                      onClick={() => removeFromQueue(idx)}
                      className="p-1 rounded-md text-zinc-500 opacity-0 group-hover:opacity-100 hover:text-red-400 transition-all"
                      title="Quitar de la cola"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        </motion.div>
      ) : (
        <motion.div
          key="panel-lyrics"
          initial={{ x: 12, opacity: 0 }}
          animate={{ x: 0, opacity: 1 }}
          exit={{ x: 12, opacity: 0 }}
          transition={{ duration: 0.16, ease: [0.22, 1, 0.36, 1] }}
          className="relative flex-1 min-h-0 flex flex-col"
        >
          {/* Compact Sync Offset Bar */}
          {track && lyrics?.synced && (
            <div className="px-4 pt-2.5 flex items-center justify-end z-10">
              <div className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-white/[0.07] border border-white/[0.08] text-[10px] text-zinc-300">
                <button
                  onClick={() => adjustOffset(-0.25)}
                  className="p-1 hover:text-white transition-colors"
                  title="Adelantar (-0.25s)"
                >
                  <Minus className="w-2.5 h-2.5" />
                </button>
                <button
                  onClick={resetOffset}
                  className="px-1.5 tabular-nums hover:text-white"
                  title="Resetear offset a 0s"
                >
                  {Math.abs(offsetSec) < 0.01
                    ? "0s"
                    : `${offsetSec > 0 ? "+" : ""}${offsetSec.toFixed(2)}s`}
                </button>
                <button
                  onClick={() => adjustOffset(0.25)}
                  className="p-1 hover:text-white transition-colors"
                  title="Retrasar (+0.25s)"
                >
                  <Plus className="w-2.5 h-2.5" />
                </button>
              </div>
            </div>
          )}

          <div
            onWheel={() => {
              scrollPauseUntilRef.current = Date.now() + 3000;
            }}
            className="flex-1 overflow-y-auto no-scrollbar lyrics-fade-mask px-5 py-10 space-y-4"
          >
            {!track ? (
              <div className="h-full flex items-center justify-center text-xs text-zinc-400">
                Reproduce una canción para ver su letra.
              </div>
            ) : lyricsLoading ? (
              <div className="h-full flex flex-col items-center justify-center gap-3 text-xs text-zinc-300">
                <div className="w-6 h-6 rounded-full border-2 border-[var(--accent)] border-t-transparent animate-spin" />
                Buscando letra...
              </div>
            ) : !lyrics || lyrics.lines.length === 0 ? (
              <div className="h-full flex flex-col items-center justify-center text-xs text-zinc-400 text-center px-4 space-y-3">
                <span>No hay letra disponible para esta canción.</span>
                <button
                  onClick={() => void fetchLyricsForCurrent(true)}
                  className="px-3 py-1.5 rounded-full bg-white/[0.08] hover:bg-white/[0.15] text-zinc-200 flex items-center gap-1.5 transition-colors"
                >
                  <RefreshCw className="w-3 h-3" />
                  Reintentar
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
                  <div key={i} className="space-y-3">
                    <button
                      ref={isActive ? activeLineRef : undefined}
                      disabled={!lyrics.synced || line.timeMs === null}
                      onClick={() => {
                        if (line.timeMs !== null) {
                          scrollPauseUntilRef.current = 0;
                          seek(line.timeMs / 1000);
                        }
                      }}
                      className={`block w-full text-left text-lg xl:text-xl leading-snug font-bold origin-left transition-all duration-200 ${
                        lyrics.synced ? "cursor-pointer" : "cursor-default"
                      } ${
                        isActive
                          ? "text-white scale-100 opacity-100 blur-0 drop-shadow-[0_1px_12px_rgba(255,255,255,0.22)]"
                          : isPast
                          ? "text-white/30 scale-[0.95] blur-[0.8px] hover:blur-0 hover:text-white/80"
                          : lyrics.synced
                          ? "text-white/40 scale-[0.95] blur-[0.8px] hover:blur-0 hover:text-white/80"
                          : "text-zinc-200"
                      }`}
                    >
                      {isInstrumental ? (
                        <span className="inline-flex items-center gap-1.5 py-0.5">
                          <span
                            className={`w-2 h-2 rounded-full ${
                              isActive ? "bg-white animate-bounce" : "bg-white/40"
                            }`}
                          />
                          <span
                            className={`w-2 h-2 rounded-full ${
                              isActive ? "bg-white animate-bounce" : "bg-white/40"
                            }`}
                            style={{ animationDelay: "150ms" }}
                          />
                          <span
                            className={`w-2 h-2 rounded-full ${
                              isActive ? "bg-white animate-bounce" : "bg-white/40"
                            }`}
                            style={{ animationDelay: "300ms" }}
                          />
                        </span>
                      ) : (
                        line.text
                      )}
                    </button>
                    {showGapAfter && (
                      <div className="pl-0.5 inline-flex items-center gap-1.5">
                        <span className="w-1.5 h-1.5 rounded-full bg-white/35" />
                        <span className="w-1.5 h-1.5 rounded-full bg-white/35" />
                        <span className="w-1.5 h-1.5 rounded-full bg-white/35" />
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        </motion.div>
      )}
      </AnimatePresence>
    </motion.aside>
      )}
    </AnimatePresence>
  );
}
