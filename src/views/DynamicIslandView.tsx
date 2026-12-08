import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import {
  AudioLines,
  ExternalLink,
  Heart,
  Music2,
  Pause,
  Pin,
  PinOff,
  Play,
  SkipBack,
  SkipForward,
  Volume1,
  Volume2,
  VolumeX,
} from "lucide-react";
import { TrackCover } from "../components/TrackCover";
import { extractAccentColor } from "../lib/colorExtractor";
import { api, events } from "../lib/tauri";
import { applyDomTheme } from "../store/useThemeStore";
import { formatTime, type IslandSyncState } from "../types/music";

const INITIAL_SYNC: IslandSyncState = {
  track: null,
  isPlaying: false,
  currentTime: 0,
  duration: 0,
  volume: 0.85,
  muted: false,
  isLiked: false,
  mixMode: "dj",
  isMixing: false,
};

export function DynamicIslandView() {
  const [sync, setSync] = useState<IslandSyncState>(INITIAL_SYNC);
  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const [isToast, setIsToast] = useState(false);
  const [visible, setVisible] = useState(true);
  const [scrubTime, setScrubTime] = useState<number | null>(null);
  const [volumeDrag, setVolumeDrag] = useState<number | null>(null);
  const [ambientColor, setAmbientColor] = useState<string>("var(--accent)");

  const prevTrackIdRef = useRef<string | null>(null);
  const prevMixingRef = useRef(false);
  const toastTimerRef = useRef<number | null>(null);
  const progressRef = useRef<HTMLDivElement | null>(null);
  const volumeRef = useRef<HTMLDivElement | null>(null);
  const accentCacheRef = useRef<Map<string, string>>(new Map());

  useEffect(() => {
    document.documentElement.classList.add("island-root");
    return () => {
      document.documentElement.classList.remove("island-root");
    };
  }, []);

  useEffect(() => {
    const triggerToast = () => {
      setIsToast(true);
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
      void api.notifyIslandToast(2800).catch(() => {});
      toastTimerRef.current = window.setTimeout(() => {
        setIsToast(false);
      }, 2800);
    };

    void api
      .getConfig()
      .then((cfg) => {
        const pref = cfg.themePreference ?? "auto";
        const resolved = pref === "auto" ? cfg.activeProvider ?? "youtube" : pref;
        applyDomTheme(resolved);
      })
      .catch(() => {});

    void api
      .getIslandState()
      .then((st) => {
        setHovered(st.hovered);
        setPinned(st.pinned);
        setVisible(st.visible);
      })
      .catch(() => {});

    void events.emitToMain("player:request_sync", null).catch(() => {});

    const unlisteners: Promise<() => void>[] = [
      events.onPlayerStateSync((next) => {
        const nextId = next.track?.id ?? null;
        if (nextId && prevTrackIdRef.current !== nextId) {
          prevTrackIdRef.current = nextId;
          triggerToast();
        } else if (next.isMixing && !prevMixingRef.current) {
          triggerToast();
        }
        prevMixingRef.current = next.isMixing;
        setSync(next);
      }),
      events.onIslandHover((h) => setHovered(h)),
      events.onIslandPinned((p) => setPinned(p)),
      events.onIslandVisibility((vis) => {
        setVisible(vis);
        if (vis) {
          void events.emitToMain("player:request_sync", null).catch(() => {});
        }
      }),
      events.onIslandAnimateEnter(() => {
        setVisible(true);
        void events.emitToMain("player:request_sync", null).catch(() => {});
      }),
      events.onThemeChanged((theme) => {
        applyDomTheme(theme);
      }),
    ];

    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
      unlisteners.forEach((p) => void p.then((u) => u()));
    };
  }, []);

  const isExpanded = hovered || pinned;
  const track = sync.track;
  const trackId = track?.id ?? null;
  const trackThumb = track?.thumbnailUrl ?? "";

  useEffect(() => {
    if (!trackId || !trackThumb) {
      setAmbientColor("var(--accent)");
      return;
    }
    const cached = accentCacheRef.current.get(trackId);
    if (cached) {
      setAmbientColor(cached);
      return;
    }
    let cancelled = false;
    void extractAccentColor(trackThumb).then((color) => {
      if (accentCacheRef.current.size > 40) {
        accentCacheRef.current.clear();
      }
      accentCacheRef.current.set(trackId, color);
      if (!cancelled) {
        setAmbientColor(color);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [trackId, trackThumb]);

  const effectiveDuration = sync.duration > 0 ? sync.duration : track?.durationSeconds ?? 0;
  const displayedTime = scrubTime !== null ? scrubTime : sync.currentTime;
  const progressRatio =
    effectiveDuration > 0
      ? Math.max(0, Math.min(1, displayedTime / effectiveDuration))
      : 0;
  const displayedVolume = volumeDrag !== null ? volumeDrag : sync.muted ? 0 : sync.volume;
  const artistText = track?.artists.map((a) => a.name).join(", ") ?? "";

  const computeTimeFromPointer = (clientX: number) => {
    const el = progressRef.current;
    if (!el || effectiveDuration <= 0) return 0;
    const rect = el.getBoundingClientRect();
    const pct = Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
    return pct * effectiveDuration;
  };

  const computeVolFromPointer = (clientX: number) => {
    const el = volumeRef.current;
    if (!el) return sync.volume;
    const rect = el.getBoundingClientRect();
    return Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
  };

  const shellWidth = isExpanded ? 710 : isToast ? 330 : 220;
  const shellHeight = isExpanded ? 76 : isToast ? 40 : 38;
  const shellRadius = isExpanded ? 24 : 20;

  return (
    <div className="w-[760px] h-[120px] flex items-start justify-center bg-transparent select-none overflow-hidden">
      <AnimatePresence mode="wait">
        {visible && (
          <motion.div
            key="island-shell"
            initial={{ y: -28, scale: 0.92, opacity: 0 }}
            animate={{ y: 0, scale: 1, opacity: 1 }}
            exit={{
              y: -28,
              scale: 0.92,
              opacity: 0,
              transition: { duration: 0.16, ease: [0.4, 0, 1, 1] },
            }}
            transition={{ duration: 0.24, ease: [0.22, 1, 0.36, 1] }}
            style={{ willChange: "transform, opacity" }}
            className="flex justify-center"
          >
            <div
              style={{
                width: `${shellWidth}px`,
                height: `${shellHeight}px`,
                borderRadius: `${shellRadius}px`,
                transition:
                  "width 260ms cubic-bezier(0.22, 1, 0.36, 1), height 260ms cubic-bezier(0.22, 1, 0.36, 1), border-radius 260ms cubic-bezier(0.22, 1, 0.36, 1)",
                contain: "layout style paint",
              }}
              className="relative overflow-hidden bg-[#0c0c11]/95 border border-white/[0.13] shadow-[0_8px_20px_rgba(0,0,0,0.55),inset_0_1px_0_rgba(255,255,255,0.08)] flex items-center justify-center"
            >
              {/* Pure CSS radial ambient glow (zero live blur-2xl / backdrop-filter readback) */}
              <div
                aria-hidden="true"
                className="absolute inset-0 pointer-events-none transition-opacity duration-300"
                style={{
                  opacity: track ? 0.28 : 0.12,
                  background: `radial-gradient(ellipse 65% 110% at 22% 50%, ${ambientColor}, transparent 72%)`,
                }}
              />

              {/* COMPACT & TOAST VIEW (fixed inner width prevents reflow while shell morphs) */}
              <div
                style={{
                  transition: "opacity 140ms ease, transform 200ms cubic-bezier(0.22, 1, 0.36, 1)",
                  width: isToast ? "306px" : "200px",
                }}
                className={`absolute inset-y-0 left-1/2 -translate-x-1/2 z-10 flex items-center justify-between gap-2.5 ${
                  isExpanded
                    ? "opacity-0 scale-95 pointer-events-none"
                    : "opacity-100 scale-100 pointer-events-auto"
                }`}
              >
                <div className="relative w-6 h-6 rounded-full overflow-hidden shrink-0 bg-white/[0.08] ring-1 ring-white/15">
                  {track ? (
                    <TrackCover
                      src={track.thumbnailUrl}
                      videoId={track.id}
                      alt={track.title}
                      className={`w-full h-full object-cover will-change-transform ${
                        !isExpanded && visible && sync.isPlaying
                          ? "animate-[spin_14s_linear_infinite]"
                          : ""
                      }`}
                      iconClassName="w-3 h-3"
                    />
                  ) : (
                    <div className="w-full h-full flex items-center justify-center">
                      <Music2 className="w-3 h-3 text-zinc-400" />
                    </div>
                  )}
                </div>

                <div className="min-w-0 flex-1 flex items-center gap-1.5">
                  {isToast && track ? (
                    <div className="min-w-0 flex items-center gap-1.5 text-xs leading-none">
                      <span className="font-semibold text-white truncate max-w-[140px]">
                        {track.title}
                      </span>
                      {artistText && (
                        <span className="text-zinc-400 truncate max-w-[110px]">
                          • {artistText}
                        </span>
                      )}
                    </div>
                  ) : sync.isMixing ? (
                    <span className="text-[11px] font-semibold text-emerald-300 truncate">
                      Mix DJ • {track?.title ?? "Mezclando"}
                    </span>
                  ) : (
                    <span className="text-xs font-medium text-zinc-100 truncate">
                      {track ? track.title : "Sonora"}
                    </span>
                  )}
                </div>

                {sync.isPlaying && !isExpanded && visible ? (
                  <div className="flex items-end gap-[2.5px] h-3.5 shrink-0 pr-0.5" aria-hidden="true">
                    <span className="w-[2.5px] h-full rounded-full bg-[var(--accent-text)] origin-bottom animate-eq-1 will-change-transform" />
                    <span className="w-[2.5px] h-full rounded-full bg-[var(--accent)] origin-bottom animate-eq-2 will-change-transform" />
                    <span className="w-[2.5px] h-full rounded-full bg-[var(--accent-text)] origin-bottom animate-eq-3 will-change-transform" />
                    <span className="w-[2.5px] h-full rounded-full bg-[var(--accent)] origin-bottom animate-eq-4 will-change-transform" />
                  </div>
                ) : (
                  <Pause className="w-3.5 h-3.5 text-zinc-400 shrink-0" />
                )}
              </div>

              {/* EXPANDED FLOATING BAR VIEW (fixed 678px layout prevents 60fps flex reflow during width morph) */}
              <div
                style={{
                  transition: isExpanded
                    ? "opacity 200ms ease 45ms, transform 240ms cubic-bezier(0.22, 1, 0.36, 1)"
                    : "opacity 120ms ease, transform 180ms ease",
                }}
                className={`w-[678px] shrink-0 relative z-10 flex items-center gap-3.5 ${
                  isExpanded
                    ? "opacity-100 scale-100 pointer-events-auto"
                    : "opacity-0 scale-[0.96] pointer-events-none"
                }`}
              >
            {/* Left: Media Controls */}
            <div className="flex items-center gap-1 shrink-0">
              <button
                onClick={() => void events.emitToMain("player:remote_control", { type: "previous" })}
                className="w-8 h-8 flex items-center justify-center rounded-full text-zinc-300 hover:text-white hover:bg-white/[0.08] transition-colors"
                title="Anterior"
              >
                <SkipBack className="w-4 h-4 fill-current" />
              </button>
              <button
                onClick={() => void events.emitToMain("player:remote_control", { type: "togglePlay" })}
                className="w-9 h-9 flex items-center justify-center rounded-full bg-white text-black hover:scale-105 active:scale-95 transition-transform shadow-md"
                title={sync.isPlaying ? "Pausar" : "Reproducir"}
              >
                {sync.isPlaying ? (
                  <Pause className="w-4 h-4 fill-current" />
                ) : (
                  <Play className="w-4 h-4 fill-current ml-0.5" />
                )}
              </button>
              <button
                onClick={() => void events.emitToMain("player:remote_control", { type: "next" })}
                className="w-8 h-8 flex items-center justify-center rounded-full text-zinc-300 hover:text-white hover:bg-white/[0.08] transition-colors"
                title="Siguiente"
              >
                <SkipForward className="w-4 h-4 fill-current" />
              </button>
            </div>

            {/* Center: Cover + Info + Scrubbable Progress */}
            <div className="flex-1 min-w-0 flex items-center gap-3 px-2 py-1.5 rounded-2xl bg-white/[0.05] border border-white/[0.07]">
              <div className="w-11 h-11 rounded-xl overflow-hidden shrink-0 bg-zinc-800 shadow">
                {track ? (
                  <TrackCover
                    src={track.thumbnailUrl}
                    videoId={track.id}
                    alt={track.title}
                    className="w-full h-full object-cover"
                    iconClassName="w-4 h-4"
                  />
                ) : (
                  <div className="w-full h-full flex items-center justify-center">
                    <Music2 className="w-4 h-4 text-zinc-500" />
                  </div>
                )}
              </div>

              <div className="flex-1 min-w-0">
                <div className="flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-[12.5px] font-semibold text-white truncate leading-tight">
                      {track ? track.title : "Sin reproducción activa"}
                    </div>
                    <div className="text-[11px] text-zinc-400 truncate leading-tight mt-0.5">
                      {artistText || "Elige una canción en Sonora"}
                    </div>
                  </div>
                  {track && (
                    <button
                      onClick={() =>
                        void events.emitToMain("player:remote_control", { type: "toggleLike" })
                      }
                      className={`p-1 rounded-md transition-colors shrink-0 ${
                        sync.isLiked
                          ? "text-[var(--accent-text)]"
                          : "text-zinc-400 hover:text-white"
                      }`}
                      title={sync.isLiked ? "Quitar Me gusta" : "Me gusta"}
                    >
                      <Heart className={`w-3.5 h-3.5 ${sync.isLiked ? "fill-[var(--accent-text)]" : ""}`} />
                    </button>
                  )}
                </div>

                {/* Progress bar */}
                <div className="flex items-center gap-2 mt-1">
                  <span className="text-[10px] text-zinc-400 tabular-nums w-8 text-right shrink-0">
                    {formatTime(displayedTime)}
                  </span>
                  <div
                    ref={progressRef}
                    onPointerDown={(e) => {
                      e.stopPropagation();
                      if (effectiveDuration <= 0) return;
                      e.currentTarget.setPointerCapture(e.pointerId);
                      void api.setIslandInteracting(true);
                      setScrubTime(computeTimeFromPointer(e.clientX));
                    }}
                    onPointerMove={(e) => {
                      if (scrubTime === null) return;
                      setScrubTime(computeTimeFromPointer(e.clientX));
                    }}
                    onPointerUp={(e) => {
                      if (scrubTime === null) return;
                      const finalSec = computeTimeFromPointer(e.clientX);
                      setScrubTime(null);
                      void api.setIslandInteracting(false);
                      void events.emitToMain("player:remote_control", {
                        type: "seek",
                        seconds: finalSec,
                      });
                    }}
                    onPointerCancel={() => {
                      setScrubTime(null);
                      void api.setIslandInteracting(false);
                    }}
                    className="group relative flex-1 h-3.5 flex items-center cursor-pointer"
                  >
                    <div className="w-full h-1 rounded-full bg-white/[0.15] overflow-hidden">
                      <div
                        className={`w-full h-full bg-white group-hover:bg-[var(--accent-text)] rounded-full origin-left will-change-transform ${
                          scrubTime === null ? "transition-transform duration-200 linear" : ""
                        }`}
                        style={{ transform: `scaleX(${progressRatio})` }}
                      />
                    </div>
                  </div>
                  <span className="text-[10px] text-zinc-400 tabular-nums w-8 shrink-0">
                    {formatTime(effectiveDuration)}
                  </span>
                </div>
              </div>
            </div>

            {/* Right: Volume + Mix + Pin + Open */}
            <div className="flex items-center gap-1.5 shrink-0">
              <div className="flex items-center gap-1.5 px-2 py-1 rounded-lg bg-white/[0.04]">
                <button
                  onClick={() =>
                    void events.emitToMain("player:remote_control", { type: "toggleMute" })
                  }
                  className="text-zinc-300 hover:text-white transition-colors"
                  title={sync.muted ? "Activar sonido" : "Silenciar"}
                >
                  {displayedVolume <= 0.01 ? (
                    <VolumeX className="w-3.5 h-3.5" />
                  ) : displayedVolume < 0.5 ? (
                    <Volume1 className="w-3.5 h-3.5" />
                  ) : (
                    <Volume2 className="w-3.5 h-3.5" />
                  )}
                </button>
                <div
                  ref={volumeRef}
                  onPointerDown={(e) => {
                    e.stopPropagation();
                    e.currentTarget.setPointerCapture(e.pointerId);
                    void api.setIslandInteracting(true);
                    const v = computeVolFromPointer(e.clientX);
                    setVolumeDrag(v);
                    void events.emitToMain("player:remote_control", {
                      type: "setVolume",
                      volume: v,
                    });
                  }}
                  onPointerMove={(e) => {
                    if (volumeDrag === null) return;
                    const v = computeVolFromPointer(e.clientX);
                    setVolumeDrag(v);
                    void events.emitToMain("player:remote_control", {
                      type: "setVolume",
                      volume: v,
                    });
                  }}
                  onPointerUp={() => {
                    if (volumeDrag === null) return;
                    setVolumeDrag(null);
                    void api.setIslandInteracting(false);
                  }}
                  onPointerCancel={() => {
                    setVolumeDrag(null);
                    void api.setIslandInteracting(false);
                  }}
                  className="w-12 h-3.5 flex items-center cursor-pointer"
                >
                  <div className="w-full h-1 rounded-full bg-white/[0.18] overflow-hidden">
                    <div
                      className="w-full h-full bg-white rounded-full origin-left will-change-transform"
                      style={{ transform: `scaleX(${displayedVolume})` }}
                    />
                  </div>
                </div>
              </div>

              <button
                onClick={() =>
                  void events.emitToMain("player:remote_control", { type: "cycleMixMode" })
                }
                className={`h-7 px-2 rounded-lg text-[10px] font-semibold flex items-center gap-1 border transition-colors ${
                  sync.isMixing
                    ? "bg-emerald-500/20 border-emerald-400/40 text-emerald-300"
                    : sync.mixMode === "dj"
                    ? "bg-[var(--accent-soft)] border-[var(--accent-border)] text-[var(--accent-text)]"
                    : "bg-white/[0.05] border-white/[0.08] text-zinc-400 hover:text-white"
                }`}
                title="Cambiar modo AutoMix"
              >
                <AudioLines className="w-3 h-3" />
                {sync.mixMode === "dj" ? "DJ" : sync.mixMode === "smooth" ? "Mix" : "Off"}
              </button>

              <button
                onClick={() => {
                  const nextPin = !pinned;
                  setPinned(nextPin);
                  void api.setIslandPinned(nextPin);
                }}
                className={`w-7 h-7 flex items-center justify-center rounded-lg border transition-colors ${
                  pinned
                    ? "bg-[var(--accent-soft)] border-[var(--accent-border)] text-[var(--accent-text)]"
                    : "bg-white/[0.05] border-white/[0.08] text-zinc-400 hover:text-white"
                }`}
                title={pinned ? "Desfijar barra superior" : "Fijar abierta arriba"}
              >
                {pinned ? <PinOff className="w-3.5 h-3.5" /> : <Pin className="w-3.5 h-3.5" />}
              </button>

              <button
                onClick={() => void api.showMainWindow()}
                className="w-7 h-7 flex items-center justify-center rounded-lg bg-white/[0.08] hover:bg-white/[0.16] text-zinc-200 hover:text-white transition-colors"
                title="Abrir Sonora"
              >
                <ExternalLink className="w-3.5 h-3.5" />
              </button>
              </div>
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
