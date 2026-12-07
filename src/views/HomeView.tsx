import { useEffect, useMemo, useRef } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { Disc3, Play, Sparkles } from "lucide-react";
import { MediaCard } from "../components/MediaCard";
import { MotionStaggerItem } from "../components/MotionStagger";
import { TrackCover } from "../components/TrackCover";
import { useLibraryStore } from "../store/useLibraryStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import {
  normalizeProviderKind,
  type DynamicMix,
  type HomeSection,
  type MediaItem,
  type Track,
} from "../types/music";

function isVideoSection(sec: HomeSection): boolean {
  const t = sec.title.toLowerCase();
  return (
    t.includes("vídeos") ||
    t.includes("videos") ||
    t.includes("music video") ||
    t.includes("videoclips")
  );
}

function trackToMediaItem(track: Track): MediaItem {
  return {
    id: track.id,
    title: track.title,
    subtitle: track.artists.map((a) => a.name).join(", ") || "Artista",
    thumbnailUrl: track.thumbnailUrl,
    itemType: "track",
    videoId: track.id,
    browseId: null,
    playlistId: track.playlistId ?? null,
    artists: track.artists,
    album: track.album,
    durationSeconds: track.durationSeconds,
    durationText: track.durationText,
  };
}

function fallbackGreeting(): string {
  const h = new Date().getHours();
  if (h >= 6 && h < 12) return "Buenos días";
  if (h >= 12 && h < 19) return "Buenas tardes";
  return "Buenas noches";
}

function HeroMixCard({
  mix,
  onPlay,
}: {
  mix: DynamicMix;
  onPlay: (mix: DynamicMix) => void;
}) {
  const mosaicTracks = useMemo(() => {
    const unique: Track[] = [];
    const seen = new Set<string>();
    for (const t of mix.tracks) {
      const key = t.thumbnailUrl || t.id;
      if (!seen.has(key)) {
        seen.add(key);
        unique.push(t);
      }
      if (unique.length >= 4) break;
    }
    while (unique.length > 0 && unique.length < 4) {
      unique.push(unique[unique.length % mix.tracks.length]);
    }
    return unique;
  }, [mix.tracks]);

  return (
    <motion.div
      whileHover={{ y: -2 }}
      whileTap={{ scale: 0.99 }}
      onClick={() => onPlay(mix)}
      className="group relative overflow-hidden rounded-2xl border border-white/[0.09] bg-white/[0.04] hover:bg-white/[0.08] p-4 cursor-pointer transition-colors duration-200 flex items-center gap-4 shadow-lg"
    >
      <div
        className="pointer-events-none absolute inset-0 opacity-25 group-hover:opacity-40 transition-opacity duration-300"
        style={{
          background:
            mix.kind === "dj"
              ? "linear-gradient(135deg, var(--accent) 0%, transparent 65%)"
              : mix.kind === "discovery"
                ? "linear-gradient(135deg, rgba(56,189,248,0.45) 0%, transparent 65%)"
                : "linear-gradient(135deg, var(--accent) 0%, rgba(255,255,255,0.04) 70%)",
        }}
      />

      {/* 2x2 Mosaic Cover */}
      <div className="relative w-20 h-20 rounded-xl overflow-hidden shrink-0 bg-zinc-900 border border-white/10 shadow-md grid grid-cols-2 grid-rows-2">
        {mosaicTracks.map((t, idx) => (
          <TrackCover
            key={`${mix.id}-cov-${t.id}-${idx}`}
            src={t.thumbnailUrl}
            videoId={t.id}
            alt={t.title}
            className="w-full h-full object-cover"
            iconClassName="w-3 h-3"
          />
        ))}
        <div className="absolute inset-0 bg-black/35 opacity-0 group-hover:opacity-100 transition-opacity flex items-center justify-center">
          <div className="w-9 h-9 rounded-full bg-[var(--accent)] text-white flex items-center justify-center shadow-lg">
            <Play className="w-4 h-4 fill-white ml-0.5" />
          </div>
        </div>
      </div>

      <div className="relative min-w-0 flex-1 space-y-1">
        <div className="flex items-center gap-1.5">
          {mix.autoDjMode ? (
            <Disc3 className="w-3.5 h-3.5 text-[var(--accent-text)] shrink-0" />
          ) : mix.kind === "discovery" ? (
            <Sparkles className="w-3.5 h-3.5 text-sky-300 shrink-0" />
          ) : null}
          <span className="text-[11px] uppercase tracking-wider font-semibold text-zinc-400">
            {mix.autoDjMode
              ? "Modo DJ"
              : mix.kind === "discovery"
                ? "Nuevas joyas"
                : "Para este momento"}
          </span>
        </div>
        <h3 className="text-[15px] font-bold text-white truncate">{mix.title}</h3>
        <p className="text-xs text-zinc-400 line-clamp-2 leading-snug">
          {mix.subtitle}
        </p>
      </div>
    </motion.div>
  );
}

export function HomeView() {
  const {
    personalizedHome,
    homeLoading,
    homeMoreLoading,
    homeError,
    activeChipParams,
    allStatuses,
    fetchHome,
    fetchMoreHome,
    maybeAutoRefreshHome,
  } = useLibraryStore();
  const { accentColor, openTrackContextMenu } = useUiStore();
  const { playTrack, config, updateConfig } = usePlayerStore();
  const sentinelRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!personalizedHome && !homeLoading) {
      void fetchHome();
    } else if (personalizedHome) {
      maybeAutoRefreshHome();
    }
  }, [personalizedHome, homeLoading, fetchHome, maybeAutoRefreshHome]);

  // Periodic silent check for time-slot change or 15-min staleness
  useEffect(() => {
    const id = window.setInterval(() => {
      maybeAutoRefreshHome();
    }, 60_000);
    return () => window.clearInterval(id);
  }, [maybeAutoRefreshHome]);

  // Infinite scroll observer
  useEffect(() => {
    const el = sentinelRef.current;
    if (!el || !personalizedHome?.continuation) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          void fetchMoreHome();
        }
      },
      { rootMargin: "320px" },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [personalizedHome?.continuation, fetchMoreHome]);

  const handlePlayMix = (mix: DynamicMix) => {
    const first = mix.tracks[0];
    if (!first) return;
    if (mix.autoDjMode) {
      const prov = first.provider ? normalizeProviderKind(first.provider) : "youtube";
      const isAppleDrm = prov === "apple" && Boolean(allStatuses.apple.account?.isPremium);
      if (!isAppleDrm && config && (config.mixMode ?? "normal") !== "dj") {
        void updateConfig({ ...config, mixMode: "dj" });
      }
    }
    void playTrack(first, mix.tracks, 0, mix.id);
  };

  const mixes = personalizedHome?.mixes ?? [];
  const contextualShelves = personalizedHome?.contextualShelves ?? [];
  const quickPickItems = useMemo(
    () => (personalizedHome?.quickPicks ?? []).slice(0, 9).map(trackToMediaItem),
    [personalizedHome?.quickPicks],
  );
  const chips = personalizedHome?.chips ?? [];
  const rawSections = personalizedHome?.sections ?? [];

  // Move video shelves to the bottom so clean music stays prioritized
  const { musicSections, videoSections } = useMemo(() => {
    const music: HomeSection[] = [];
    const videos: HomeSection[] = [];
    for (const sec of rawSections) {
      if (isVideoSection(sec)) {
        videos.push(sec);
      } else {
        music.push(sec);
      }
    }
    return { musicSections: music, videoSections: videos };
  }, [rawSections]);

  const hasAnyContent =
    mixes.length > 0 ||
    contextualShelves.length > 0 ||
    quickPickItems.length > 0 ||
    rawSections.length > 0;

  return (
    <div className="relative min-h-full pb-14">
      {/* Warm translucent ambient glow tinted by current album art */}
      <div
        className="pointer-events-none absolute inset-x-0 top-0 h-80 opacity-20 transition-colors duration-700"
        style={{
          background: `radial-gradient(ellipse at top center, ${accentColor}, transparent 72%)`,
        }}
      />

      <div className="relative px-8 pt-6 space-y-8">
        {/* Clean Header + Mood Pills (No Refresh Button) */}
        <div className="space-y-4">
          <h1 className="text-3xl font-bold tracking-tight text-white">
            {personalizedHome?.greeting ?? fallbackGreeting()}
          </h1>

          {chips.length > 0 && (
            <div className="flex items-center gap-2 overflow-x-auto no-scrollbar pb-1">
              <motion.button
                whileTap={{ scale: 0.96 }}
                onClick={() => void fetchHome(null, null)}
                className={`relative px-3.5 py-1.5 rounded-full text-xs font-medium shrink-0 transition-colors border ${
                  activeChipParams === null
                    ? "border-[var(--accent)] text-white"
                    : "bg-white/[0.06] hover:bg-white/[0.12] border-white/[0.08] text-zinc-200"
                }`}
              >
                {activeChipParams === null && (
                  <motion.div
                    layoutId="home-mood-pill"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-full bg-[var(--accent)] shadow pointer-events-none"
                  />
                )}
                <span className="relative z-10">Todo</span>
              </motion.button>
              {chips.map((chip) => {
                const active = activeChipParams === chip.params;
                return (
                  <motion.button
                    key={chip.params}
                    whileTap={{ scale: 0.96 }}
                    onClick={() =>
                      void fetchHome(
                        active ? null : chip.params,
                        active ? null : chip.title,
                      )
                    }
                    className={`relative px-3.5 py-1.5 rounded-full text-xs font-medium shrink-0 transition-colors border ${
                      active
                        ? "border-[var(--accent)] text-white"
                        : "bg-white/[0.06] hover:bg-white/[0.12] border-white/[0.08] text-zinc-200"
                    }`}
                  >
                    {active && (
                      <motion.div
                        layoutId="home-mood-pill"
                        transition={{ type: "spring", stiffness: 450, damping: 35 }}
                        className="absolute inset-0 rounded-full bg-[var(--accent)] shadow pointer-events-none"
                      />
                    )}
                    <span className="relative z-10">{chip.title}</span>
                  </motion.button>
                );
              })}
            </div>
          )}
        </div>

        {homeError && !hasAnyContent && (
          <div className="rounded-2xl bg-red-500/10 border border-red-500/20 p-5 text-sm text-red-200 flex items-center justify-between gap-4">
            <span>Error cargando el inicio: {homeError}</span>
            <button
              onClick={() => void fetchHome(activeChipParams)}
              className="px-3 py-1.5 rounded-lg bg-red-500/20 hover:bg-red-500/30 text-xs font-medium shrink-0"
            >
              Reintentar
            </button>
          </div>
        )}

        {!homeLoading && !homeError && !hasAnyContent && (
          <div className="rounded-2xl bg-white/[0.04] border border-white/[0.08] p-6 text-sm text-zinc-300">
            <span>
              Empieza a escuchar o buscar música para que Sonora construya tus mixes personalizados en tiempo real.
            </span>
          </div>
        )}

        {homeLoading && !hasAnyContent && (
          <div className="space-y-6">
            <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
              {Array.from({ length: 3 }).map((_, i) => (
                <div key={i} className="h-28 rounded-2xl bg-white/[0.05] animate-pulse" />
              ))}
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
              {Array.from({ length: 6 }).map((_, i) => (
                <div key={i} className="h-16 rounded-xl bg-white/[0.05] animate-pulse" />
              ))}
            </div>
          </div>
        )}

        {/* Block 1: Hero Row of Mixes for You */}
        {mixes.length > 0 && (
          <section className="space-y-3.5">
            <div className="border-b border-white/[0.06] pb-2">
              <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold">
                Generado para ti
              </div>
              <h2 className="text-lg font-bold text-white">Mixes para ti</h2>
            </div>
            <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
              {mixes.map((mix) => (
                <HeroMixCard key={mix.id} mix={mix} onPlay={handlePlayMix} />
              ))}
            </div>
          </section>
        )}

        {/* Block 2: Dynamic Contextual Shelves ("Porque escuchaste a [Artista]") */}
        {contextualShelves.map((shelf, sIdx) => (
          <section key={`${shelf.title}-${sIdx}`} className="space-y-3.5">
            <div className="border-b border-white/[0.06] pb-2">
              {shelf.strapline && (
                <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold">
                  {shelf.strapline}
                </div>
              )}
              <h2 className="text-lg font-bold text-white">{shelf.title}</h2>
            </div>
            <div className="flex gap-4 overflow-x-auto no-scrollbar pb-2">
              <AnimatePresence initial={false}>
                {shelf.tracks.map((tr, idx) => (
                  <motion.div
                    key={tr.id}
                    layout
                    initial={{ opacity: 0, scale: 0.96 }}
                    animate={{ opacity: 1, scale: 1 }}
                    exit={{ opacity: 0, scale: 0.9 }}
                    transition={{ duration: 0.2 }}
                    onClick={() => void playTrack(tr, shelf.tracks, idx)}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      openTrackContextMenu(e.clientX, e.clientY, tr, shelf.tracks, idx);
                    }}
                    className="group w-40 shrink-0 cursor-pointer flex flex-col active:scale-[0.98] transition-transform"
                  >
                    <div className="relative mb-2.5 aspect-square w-full overflow-hidden rounded-[14px] bg-zinc-900 border border-white/[0.08] shadow-lg">
                      <TrackCover
                        src={tr.thumbnailUrl}
                        videoId={tr.id}
                        alt={tr.title}
                        className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
                        iconClassName="w-8 h-8"
                      />
                      <div className="absolute inset-0 bg-gradient-to-t from-black/55 via-transparent to-transparent opacity-0 group-hover:opacity-100 transition-opacity duration-200" />
                      <button
                        type="button"
                        className="absolute bottom-2.5 left-2.5 w-9 h-9 rounded-full bg-white/20 hover:bg-[var(--accent)] border border-white/25 text-white flex items-center justify-center shadow-xl opacity-0 translate-y-2 group-hover:opacity-100 group-hover:translate-y-0 transition-all duration-200"
                        title="Reproducir"
                      >
                        <Play className="w-4 h-4 fill-white ml-0.5" />
                      </button>
                    </div>
                    <div className="text-[13px] font-medium text-zinc-100 truncate">
                      {tr.title}
                    </div>
                    <div className="text-[11px] text-zinc-400 truncate mt-0.5">
                      {tr.artists.map((a) => a.name).join(", ") || "Artista"}
                    </div>
                  </motion.div>
                ))}
              </AnimatePresence>
            </div>
          </section>
        ))}

        {/* Block 3: Vuelve a escuchar / Selecciones rápidas (3x3 Anti-fatigue Grid) */}
        {quickPickItems.length > 0 && (
          <section className="space-y-3.5">
            <div className="border-b border-white/[0.06] pb-2">
              <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold">
                Selecciones rápidas
              </div>
              <h2 className="text-lg font-bold text-white">Vuelve a escuchar</h2>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-2.5">
              {quickPickItems.map((item, idx) => (
                <MotionStaggerItem key={`${item.id}-${idx}`} index={idx}>
                  <MediaCard item={item} compact />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        )}

        {/* Music Shelves */}
        {musicSections.map((sec, sIdx) => (
          <section key={`${sec.title}-${sIdx}`} className="space-y-3.5">
            <div className="border-b border-white/[0.06] pb-2">
              {sec.strapline && (
                <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold">
                  {sec.strapline}
                </div>
              )}
              <h2 className="text-lg font-bold text-white">{sec.title}</h2>
            </div>
            <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
              {sec.items.slice(0, 12).map((item, idx) => (
                <MotionStaggerItem key={`${item.id}-${idx}`} index={idx}>
                  <MediaCard item={item} />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        ))}

        {/* Video Shelves pushed to bottom */}
        {videoSections.map((sec, sIdx) => (
          <section key={`vid-${sec.title}-${sIdx}`} className="space-y-3.5">
            <div className="border-b border-white/[0.06] pb-2">
              {sec.strapline && (
                <div className="text-[11px] uppercase tracking-wider text-zinc-400 font-semibold">
                  {sec.strapline}
                </div>
              )}
              <h2 className="text-lg font-bold text-white">{sec.title}</h2>
            </div>
            <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
              {sec.items.slice(0, 12).map((item, idx) => (
                <MotionStaggerItem key={`${item.id}-${idx}`} index={idx}>
                  <MediaCard item={item} />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        ))}

        {/* Infinite Scroll Sentinel */}
        {personalizedHome?.continuation && (
          <div ref={sentinelRef} className="flex justify-center py-4">
            {homeMoreLoading && (
              <div className="text-xs text-zinc-400">Cargando más recomendaciones...</div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
