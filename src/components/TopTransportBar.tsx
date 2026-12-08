import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AudioLines,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Crown,
  Disc3,
  Heart,
  Layers,
  ListMusic,
  LogOut,
  Maximize2,
  Mic2,
  Minus,
  Moon,
  Pause,
  Play,
  Repeat,
  Repeat1,
  Settings,
  Shuffle,
  SkipBack,
  SkipForward,
  Square,
  Sun,
  User,
  Volume1,
  Volume2,
  VolumeX,
  WifiOff,
  X,
} from "lucide-react";
import { useOfflineStore } from "../store/useOfflineStore";
import { TrackCover } from "./TrackCover";
import { useLibraryStore } from "../store/useLibraryStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useThemeStore } from "../store/useThemeStore";
import { useUiStore } from "../store/useUiStore";
import { formatTime, type ProviderKind } from "../types/music";

const PROVIDER_META: Array<{ id: ProviderKind; label: string; dot: string }> = [
  { id: "youtube", label: "YouTube Music", dot: "#f43f5e" },
  { id: "spotify", label: "Spotify", dot: "#1ed760" },
  { id: "apple", label: "Apple Music", dot: "#fa2d48" },
  { id: "soundcloud", label: "SoundCloud", dot: "#ff5500" },
];

export function TopTransportBar({ minimal = false }: { minimal?: boolean } = {}) {
  const {
    canGoBack,
    canGoForward,
    goBack,
    goForward,
    navigate,
    currentRoute,
    rightPanel,
    toggleRightPanel,
  } = useUiStore();
  const {
    activeProvider,
    allStatuses,
    authStatus,
    logout,
    startLogin,
    switchProvider,
    setPlatformSwitcherOpen,
    isTrackLiked,
    toggleLike,
  } = useLibraryStore();
  const isOnline = useOfflineStore((s) => s.isOnline);
  const offlineModeEnabled = useOfflineStore((s) => s.offlineModeEnabled);
  const effectivelyOffline = !isOnline || offlineModeEnabled;
  const {
    currentTrack,
    isPlaying,
    isMixing,
    isDrmPlayback,
    currentQualityBadge,
    position,
    duration,
    shuffle,
    repeat,
    volume,
    muted,
    loadingTrackId,
    config,
    togglePlay,
    next,
    previous,
    seek,
    setVolume,
    toggleMute,
    toggleShuffle,
    cycleRepeat,
    cycleMixMode,
    fetchLyricsForCurrent,
  } = usePlayerStore();

  const [isMaximized, setIsMaximized] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const colorMode = useThemeStore((s) => s.colorMode);
  const chooseColorMode = useThemeStore((s) => s.chooseColorMode);
  const [hoverPct, setHoverPct] = useState<number | null>(null);
  const [hoverTime, setHoverTime] = useState(0);
  const [isDragging, setIsDragging] = useState(false);
  const [dragTime, setDragTime] = useState(0);
  const progressRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const win = getCurrentWindow();
    void win.isMaximized().then(setIsMaximized).catch(() => {});
    const unlistenPromise = win.onResized(async () => {
      try {
        setIsMaximized(await win.isMaximized());
      } catch {
        // ignore
      }
    });
    return () => {
      void unlistenPromise.then((u) => u());
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }
      if (!usePlayerStore.getState().currentTrack()) return;

      if (e.code === "Space") {
        e.preventDefault();
        void usePlayerStore.getState().togglePlay();
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        const st = usePlayerStore.getState();
        st.seek(st.position + 5);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        const st = usePlayerStore.getState();
        st.seek(st.position - 5);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const track = currentTrack();
  const liked = isTrackLiked(track);
  const effectiveDuration = duration > 0 ? duration : track?.durationSeconds ?? 0;
  const displayPosition = isDragging ? dragTime : position;
  const progressPct =
    effectiveDuration > 0
      ? Math.min(100, Math.max(0, (displayPosition / effectiveDuration) * 100))
      : 0;

  const account = authStatus.account;
  const VolumeIcon = muted || volume === 0 ? VolumeX : volume < 0.5 ? Volume1 : Volume2;

  const computeTimeFromClientX = (clientX: number): { pct: number; time: number } | null => {
    const rect = progressRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0 || effectiveDuration <= 0) return null;
    const pct = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    return { pct: pct * 100, time: pct * effectiveDuration };
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    const res = computeTimeFromClientX(e.clientX);
    if (!res) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    setIsDragging(true);
    setDragTime(res.time);
    setHoverPct(res.pct);
    setHoverTime(res.time);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const res = computeTimeFromClientX(e.clientX);
    if (!res) return;
    setHoverPct(res.pct);
    setHoverTime(res.time);
    if (isDragging) {
      setDragTime(res.time);
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (!isDragging) return;
    const res = computeTimeFromClientX(e.clientX);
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

  const handleOpenLyrics = () => {
    void fetchLyricsForCurrent();
    if (currentRoute().name === "lyrics") {
      navigate({ name: "home" });
    } else {
      toggleRightPanel("lyrics");
    }
  };

  const handleOpenFullscreen = () => {
    void fetchLyricsForCurrent();
    if (currentRoute().name === "lyrics") {
      navigate({ name: "home" });
    } else {
      navigate({ name: "lyrics" });
    }
  };

  const windowControls = (
    <div className="flex items-center ml-0.5 pl-1.5 border-l border-white/[0.08]">
      <button
        onClick={() => void getCurrentWindow().minimize()}
        className="w-7 h-7 flex items-center justify-center rounded-md text-zinc-400 hover:text-white hover:bg-white/[0.08] transition-colors"
        title="Minimizar"
      >
        <Minus className="w-3.5 h-3.5" />
      </button>
      <button
        onClick={async () => {
          const win = getCurrentWindow();
          await win.toggleMaximize();
          setIsMaximized(await win.isMaximized());
        }}
        className="w-7 h-7 flex items-center justify-center rounded-md text-zinc-400 hover:text-white hover:bg-white/[0.08] transition-colors"
        title={isMaximized ? "Restaurar" : "Maximizar"}
      >
        {isMaximized ? <Copy className="w-3 h-3" /> : <Square className="w-3 h-3" />}
      </button>
      <button
        onClick={() => void getCurrentWindow().close()}
        className="w-7 h-7 flex items-center justify-center rounded-md text-zinc-400 hover:text-white hover:bg-red-600 transition-colors"
        title={config?.closeToTray ? "Minimizar a la bandeja" : "Cerrar Sonora"}
      >
        <X className="w-3.5 h-3.5" />
      </button>
    </div>
  );

  if (minimal) {
    return (
      <header
        data-tauri-drag-region
        className="h-[44px] w-full shrink-0 px-3 flex items-center justify-between bg-transparent select-none z-40"
      >
        <div
          data-tauri-drag-region
          className="flex items-center gap-2 text-xs font-semibold text-zinc-400 pl-1"
        >
          <Disc3 className="w-3.5 h-3.5 text-[var(--accent)]" />
          <span>Sonora</span>
        </div>
        {windowControls}
      </header>
    );
  }

  return (
    <header
      data-tauri-drag-region
      className="h-[62px] w-full shrink-0 px-3 grid grid-cols-[auto_minmax(280px,1fr)_auto] items-center gap-3 bg-[var(--bg-topbar)] border-b border-white/[0.08] select-none z-40"
    >
      {/* Left: History Nav + Apple Music Transport Controls */}
      <div className="flex items-center gap-3" data-tauri-drag-region>
        <div className="flex items-center gap-1">
          <button
            onClick={goBack}
            disabled={!canGoBack()}
            className="w-7 h-7 rounded-lg flex items-center justify-center text-zinc-400 hover:text-white hover:bg-white/[0.08] disabled:opacity-25 disabled:pointer-events-none transition-colors"
            title="Atrás"
          >
            <ChevronLeft className="w-4 h-4" />
          </button>
          <button
            onClick={goForward}
            disabled={!canGoForward()}
            className="w-7 h-7 rounded-lg flex items-center justify-center text-zinc-400 hover:text-white hover:bg-white/[0.08] disabled:opacity-25 disabled:pointer-events-none transition-colors"
            title="Adelante"
          >
            <ChevronRight className="w-4 h-4" />
          </button>
        </div>

        <div className="h-5 w-px bg-white/[0.08]" />

        <div className="flex items-center gap-1">
          <motion.button
            whileTap={{ scale: 0.9 }}
            onClick={toggleShuffle}
            className={`w-7 h-7 rounded-lg flex items-center justify-center transition-colors ${
              shuffle
                ? "text-[var(--accent-text)] bg-[var(--accent)]/15"
                : "text-zinc-400 hover:text-white hover:bg-white/[0.07]"
            }`}
            title="Aleatorio"
          >
            <Shuffle className="w-3.5 h-3.5" />
          </motion.button>

          <motion.button
            whileTap={{ scale: 0.9 }}
            onClick={() => void previous()}
            disabled={!track}
            className="w-8 h-8 rounded-lg flex items-center justify-center text-zinc-200 hover:text-white hover:bg-white/[0.08] disabled:opacity-30 transition-colors"
            title="Anterior"
          >
            <SkipBack className="w-4 h-4 fill-current" />
          </motion.button>

          <motion.button
            whileTap={{ scale: 0.9 }}
            onClick={() => void togglePlay()}
            disabled={!track}
            className="w-9 h-9 rounded-full bg-white/[0.12] hover:bg-white/[0.2] border border-white/[0.12] text-white flex items-center justify-center disabled:opacity-30 transition-colors"
            title={isPlaying ? "Pausar" : "Reproducir"}
          >
            {loadingTrackId ? (
              <span className="w-4 h-4 rounded-full border-2 border-[var(--accent-text)] border-t-transparent animate-spin" />
            ) : isPlaying ? (
              <Pause className="w-4 h-4 fill-current" />
            ) : (
              <Play className="w-4 h-4 fill-current ml-0.5" />
            )}
          </motion.button>

          <motion.button
            whileTap={{ scale: 0.9 }}
            onClick={() => void next(true)}
            disabled={!track}
            className="w-8 h-8 rounded-lg flex items-center justify-center text-zinc-200 hover:text-white hover:bg-white/[0.08] disabled:opacity-30 transition-colors"
            title="Siguiente"
          >
            <SkipForward className="w-4 h-4 fill-current" />
          </motion.button>

          <motion.button
            whileTap={{ scale: 0.9 }}
            onClick={cycleRepeat}
            className={`w-7 h-7 rounded-lg flex items-center justify-center transition-colors ${
              repeat !== "off"
                ? "text-[var(--accent-text)] bg-[var(--accent)]/15"
                : "text-zinc-400 hover:text-white hover:bg-white/[0.07]"
            }`}
            title={
              repeat === "off"
                ? "Repetir: desactivado"
                : repeat === "all"
                ? "Repetir: lista"
                : "Repetir: canción"
            }
          >
            {repeat === "one" ? (
              <Repeat1 className="w-3.5 h-3.5" />
            ) : (
              <Repeat className="w-3.5 h-3.5" />
            )}
          </motion.button>
        </div>
      </div>

      {/* Center: Apple Music / Cider LCD Now Playing Capsule (non-draggable interactive region) */}
      <div
        className="flex justify-center min-w-0 px-2"
        onMouseDown={(e) => e.stopPropagation()}
        onPointerDown={(e) => e.stopPropagation()}
      >
        <div className="relative w-full max-w-[520px] h-[46px] rounded-xl bg-white/[0.055] border border-white/[0.09] shadow-inner flex items-center gap-3 px-2.5">
          {track ? (
            <>
              <AnimatePresence mode="wait" initial={false}>
                <motion.div
                  key={track.id}
                  initial={{ opacity: 0, y: 4 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, y: -4 }}
                  transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
                  className="flex items-center gap-3 min-w-0 flex-1"
                >
                  <button
                    onClick={handleOpenFullscreen}
                    className="relative group w-8 h-8 rounded-lg overflow-hidden shrink-0 bg-zinc-800 shadow mb-1"
                    title="Abrir letras inmersivas"
                  >
                    <TrackCover
                      src={track.thumbnailUrl}
                      videoId={track.id}
                      alt={track.title}
                      className="w-full h-full object-cover"
                      iconClassName="w-3.5 h-3.5"
                    />
                    <span className="absolute inset-0 bg-black/50 opacity-0 group-hover:opacity-100 flex items-center justify-center transition-opacity">
                      <Maximize2 className="w-3 h-3 text-white" />
                    </span>
                  </button>

                  <div className="min-w-0 flex-1 pb-2">
                    <div className="flex items-center justify-between gap-2">
                      <span
                        onClick={handleOpenFullscreen}
                        className="text-xs font-semibold text-white truncate cursor-pointer hover:underline"
                      >
                        {track.title}
                      </span>
                      <div className="flex items-center gap-1.5 shrink-0">
                        {currentQualityBadge && (
                          <span className="hidden sm:inline-flex items-center px-1.5 py-[1px] rounded bg-white/[0.07] border border-white/[0.08] text-[9px] font-medium text-zinc-300 tracking-wide uppercase">
                            {currentQualityBadge}
                          </span>
                        )}
                        <span className="text-[10px] text-zinc-400 tabular-nums">
                          {formatTime(displayPosition)} / {formatTime(effectiveDuration)}
                        </span>
                      </div>
                    </div>
                    <div className="text-[11px] text-zinc-400 truncate">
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
                            <span>{a.name}</span>
                          )}
                        </span>
                      ))}
                      {track.album ? ` — ${track.album.name}` : ""}
                    </div>
                  </div>
                </motion.div>
              </AnimatePresence>

              <motion.button
                whileTap={{ scale: 0.85 }}
                animate={liked ? { scale: [1, 1.32, 0.95, 1] } : { scale: 1 }}
                transition={{ duration: 0.28 }}
                onClick={() => void toggleLike(track)}
                className={`p-1.5 rounded-lg transition-colors shrink-0 mb-1 ${
                  liked
                    ? "text-[var(--accent-text)]"
                    : "text-zinc-400 hover:text-white"
                }`}
                title={liked ? "Quitar Me gusta" : "Me gusta"}
              >
                <Heart className={`w-3.5 h-3.5 ${liked ? "fill-[var(--accent-text)]" : ""}`} />
              </motion.button>

              {/* Interactive Scrubbing Progress Bar (14px hitbox, 3px->6px visual track) */}
              <div
                ref={progressRef}
                onMouseDown={(e) => e.stopPropagation()}
                onPointerDown={handlePointerDown}
                onPointerMove={handlePointerMove}
                onPointerUp={handlePointerUp}
                onPointerCancel={() => setIsDragging(false)}
                onMouseLeave={() => {
                  if (!isDragging) setHoverPct(null);
                }}
                className="group/bar absolute inset-x-0 bottom-0 h-[14px] flex items-end cursor-pointer z-20 touch-none"
              >
                {hoverPct !== null && (
                  <div
                    style={{ left: `${hoverPct}%` }}
                    className="absolute bottom-4 -translate-x-1/2 px-1.5 py-0.5 rounded bg-zinc-900/95 border border-white/15 text-[10px] text-white tabular-nums pointer-events-none shadow-lg"
                  >
                    {formatTime(hoverTime)}
                  </div>
                )}
                <div className="relative w-full h-[3px] group-hover/bar:h-[6px] bg-white/[0.12] rounded-b-xl overflow-visible transition-all">
                  <div
                    style={{ width: `${progressPct}%` }}
                    className="h-full bg-[var(--accent)] rounded-bl-xl"
                  />
                  <div
                    style={{ left: `${progressPct}%` }}
                    className={`absolute top-1/2 -translate-y-1/2 -translate-x-1/2 w-2.5 h-2.5 rounded-full bg-[var(--accent)] shadow transition-opacity pointer-events-none ${
                      isDragging ? "opacity-100 scale-110" : "opacity-0 group-hover/bar:opacity-100"
                    }`}
                  />
                </div>
              </div>
            </>
          ) : (
            <div className="w-full flex items-center justify-center gap-2 text-xs text-zinc-400">
              <Disc3 className="w-4 h-4 text-[var(--accent)]/80" />
              <span className="font-medium text-zinc-300">Sonora</span>
              <span className="text-zinc-500">• Selecciona una canción</span>
            </div>
          )}
        </div>
      </div>

      {/* Right: Offline badge, Volume, Lyrics/Queue, Account & Window Controls */}
      <div className="flex items-center gap-2">
        {effectivelyOffline && (
          <button
            onClick={() => navigate({ name: "downloads" })}
            className="h-7 px-2.5 rounded-full bg-amber-500/15 hover:bg-amber-500/25 border border-amber-500/30 text-amber-300 text-[11px] font-medium flex items-center gap-1.5 transition-colors"
            title="Sin conexión — Ir a Descargas"
          >
            <WifiOff className="w-3 h-3" />
            <span className="hidden lg:inline">Sin conexión</span>
          </button>
        )}
        <div
          className="hidden md:flex items-center gap-1.5 px-2 py-1 rounded-lg bg-white/[0.04] border border-white/[0.06]"
          onWheel={(e) => {
            e.preventDefault();
            setVolume(volume + (e.deltaY < 0 ? 0.05 : -0.05));
          }}
        >
          <button
            onClick={toggleMute}
            className="p-1 text-zinc-400 hover:text-white transition-colors"
            title={muted ? "Activar sonido" : "Silenciar"}
          >
            <VolumeIcon className="w-3.5 h-3.5" />
          </button>
          <input
            type="range"
            min={0}
            max={1}
            step={0.01}
            value={muted ? 0 : volume}
            onChange={(e) => setVolume(parseFloat(e.target.value))}
            className="w-20 accent-[var(--accent)] h-1 cursor-pointer bg-white/[0.15] rounded-lg"
            title={`Volumen: ${Math.round((muted ? 0 : volume) * 100)}%`}
          />
        </div>

        <motion.button
          whileTap={{ scale: 0.9 }}
          onClick={() => void cycleMixMode()}
          className={`h-8 px-2 rounded-lg flex items-center gap-1.5 transition-colors text-[11px] font-medium ${
            isDrmPlayback
              ? "text-zinc-500 bg-white/[0.03] hover:text-zinc-300 opacity-75"
              : isMixing
              ? "text-white bg-[var(--accent)] shadow-lg shadow-[var(--accent)]/30 animate-pulse"
              : (config?.mixMode ?? "dj") !== "normal"
              ? "text-[var(--accent-text)] bg-[var(--accent)]/15 hover:bg-[var(--accent)]/25"
              : "text-zinc-400 hover:text-white hover:bg-white/[0.07]"
          }`}
          title={
            isDrmPlayback
              ? "Disponible en pistas descargadas o sin DRM"
              : (config?.mixMode ?? "dj") === "dj"
              ? "Modo Mix DJ (AutoMix con Bass Swap)"
              : config?.mixMode === "smooth"
              ? "Transición Suave (Crossfade)"
              : "Transición Normal (Gapless)"
          }
        >
          <AudioLines className="w-4 h-4 shrink-0" />
          {isMixing ? (
            <span className="hidden sm:inline">Mezclando...</span>
          ) : (
            <span className="hidden xl:inline">
              {(config?.mixMode ?? "dj") === "dj"
                ? "Mix DJ"
                : config?.mixMode === "smooth"
                ? "Suave"
                : "Normal"}
            </span>
          )}
        </motion.button>

        <button
          onClick={handleOpenLyrics}
          disabled={!track}
          className={`w-8 h-8 rounded-lg flex items-center justify-center transition-colors disabled:opacity-30 ${
            rightPanel === "lyrics" || currentRoute().name === "lyrics"
              ? "text-[var(--accent-text)] bg-[var(--accent)]/15"
              : "text-zinc-400 hover:text-white hover:bg-white/[0.07]"
          }`}
          title="Letras"
        >
          <Mic2 className="w-4 h-4" />
        </button>

        <button
          onClick={() => toggleRightPanel("queue")}
          className={`w-8 h-8 rounded-lg flex items-center justify-center transition-colors ${
            rightPanel === "queue"
              ? "text-[var(--accent-text)] bg-[var(--accent)]/15"
              : "text-zinc-400 hover:text-white hover:bg-white/[0.07]"
          }`}
          title="Cola de reproducción"
        >
          <ListMusic className="w-4 h-4" />
        </button>

        <button
          onClick={() => chooseColorMode(colorMode === "dark" ? "light" : "dark")}
          className="w-8 h-8 rounded-lg flex items-center justify-center text-zinc-400 hover:text-white hover:bg-white/[0.07] transition-colors"
          title={colorMode === "dark" ? "Cambiar a modo claro" : "Cambiar a modo oscuro"}
        >
          {colorMode === "dark" ? <Sun className="w-4 h-4" /> : <Moon className="w-4 h-4" />}
        </button>

        {/* Profile pill */}
        <div className="relative">
          <button
            onClick={() => setMenuOpen((o) => !o)}
            className="flex items-center gap-1.5 h-8 pl-1 pr-2 rounded-full bg-white/[0.06] hover:bg-white/[0.11] border border-white/[0.08] transition-colors"
            title={authStatus.authenticated ? account?.name ?? "Cuenta" : "Invitado"}
          >
            {account?.avatarUrl ? (
              <img
                src={account.avatarUrl}
                alt={account.name}
                className="w-6 h-6 rounded-full object-cover"
              />
            ) : (
              <span className="w-6 h-6 rounded-full bg-zinc-800 flex items-center justify-center">
                <User className="w-3.5 h-3.5 text-zinc-400" />
              </span>
            )}
            {account?.isPremium && (
              <Crown className="w-3 h-3 text-amber-400 shrink-0" />
            )}
          </button>

          {menuOpen && (
            <>
              <div className="fixed inset-0 z-40" onClick={() => setMenuOpen(false)} />
              <div className="absolute right-0 mt-2 w-60 rounded-xl bg-[var(--bg-elevated)] border border-white/[0.1] shadow-2xl py-1.5 z-50 text-xs">
                {authStatus.authenticated ? (
                  <div className="px-3 py-2 border-b border-white/[0.07]">
                    <div className="font-semibold text-white truncate">
                      {account?.name ?? "Cuenta conectada"}
                    </div>
                    <div className="text-[11px] text-zinc-400 truncate">
                      {PROVIDER_META.find((p) => p.id === activeProvider)?.label} •{" "}
                      {account?.planLabel ?? (account?.isPremium ? "Premium" : "Free")}
                    </div>
                  </div>
                ) : (
                  <button
                    onClick={() => {
                      setMenuOpen(false);
                      void startLogin(activeProvider);
                    }}
                    className="w-full px-3 py-2 text-left text-[var(--accent-text)] hover:bg-white/[0.07] flex items-center gap-2 font-medium border-b border-white/[0.07]"
                  >
                    <User className="w-3.5 h-3.5" />
                    Iniciar sesión en {PROVIDER_META.find((p) => p.id === activeProvider)?.label}
                  </button>
                )}

                <div className="py-1 border-b border-white/[0.07]">
                  <div className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
                    Plataforma activa
                  </div>
                  {PROVIDER_META.map((p) => {
                    const st =
                      p.id === "spotify"
                        ? allStatuses.spotify
                        : p.id === "apple"
                          ? allStatuses.apple
                          : p.id === "soundcloud"
                            ? allStatuses.soundcloud
                            : allStatuses.youtube;
                    const isCur = activeProvider === p.id;
                    return (
                      <button
                        key={p.id}
                        onClick={() => {
                          setMenuOpen(false);
                          if (st.authenticated) {
                            void switchProvider(p.id);
                          } else {
                            void startLogin(p.id);
                          }
                        }}
                        className="w-full px-3 py-1.5 text-left hover:bg-white/[0.07] flex items-center justify-between gap-2 text-zinc-200"
                      >
                        <span className="flex items-center gap-2 min-w-0">
                          <span
                            className="w-2 h-2 rounded-full shrink-0"
                            style={{ backgroundColor: p.dot }}
                          />
                          <span className="truncate">{p.label}</span>
                        </span>
                        {isCur ? (
                          <Check className="w-3.5 h-3.5 text-[var(--accent-text)] shrink-0" />
                        ) : (
                          <span className="text-[10px] text-zinc-500 shrink-0">
                            {st.authenticated ? "Usar" : "Conectar"}
                          </span>
                        )}
                      </button>
                    );
                  })}
                </div>

                <button
                  onClick={() => {
                    setMenuOpen(false);
                    setPlatformSwitcherOpen(true);
                  }}
                  className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2"
                >
                  <Layers className="w-3.5 h-3.5 text-zinc-400" />
                  Cambiar de plataforma...
                </button>
                <button
                  onClick={() => {
                    setMenuOpen(false);
                    chooseColorMode(colorMode === "dark" ? "light" : "dark");
                  }}
                  className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2"
                >
                  {colorMode === "dark" ? (
                    <>
                      <Sun className="w-3.5 h-3.5 text-zinc-400" />
                      Cambiar a modo claro
                    </>
                  ) : (
                    <>
                      <Moon className="w-3.5 h-3.5 text-zinc-400" />
                      Cambiar a modo oscuro
                    </>
                  )}
                </button>
                <button
                  onClick={() => {
                    setMenuOpen(false);
                    navigate({ name: "settings" });
                  }}
                  className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2"
                >
                  <Settings className="w-3.5 h-3.5 text-zinc-400" />
                  Ajustes
                </button>
                {authStatus.authenticated && (
                  <button
                    onClick={() => {
                      setMenuOpen(false);
                      void logout(activeProvider);
                    }}
                    className="w-full px-3 py-2 text-left text-red-400 hover:bg-white/[0.07] flex items-center gap-2"
                  >
                    <LogOut className="w-3.5 h-3.5" />
                    Cerrar sesión
                  </button>
                )}
              </div>
            </>
          )}
        </div>

        {/* Native Windows Controls */}
        {windowControls}
      </div>
    </header>
  );
}
