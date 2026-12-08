import { useEffect, useRef, useState } from "react";
import { motion } from "framer-motion";
import { Play, Search, X } from "lucide-react";
import { MediaCard } from "../components/MediaCard";
import { MotionStaggerItem } from "../components/MotionStagger";
import { TrackCover } from "../components/TrackCover";
import { TrackRow } from "../components/TrackRow";
import { api } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import {
  mediaItemToTrack,
  type SearchResults,
  type SearchSuggestion,
} from "../types/music";

type SearchFilter = "all" | "songs" | "albums" | "artists" | "playlists";

const FILTERS: { id: SearchFilter; label: string }[] = [
  { id: "all", label: "Todo" },
  { id: "songs", label: "Canciones" },
  { id: "albums", label: "Álbumes" },
  { id: "artists", label: "Artistas" },
  { id: "playlists", label: "Playlists" },
];

export function SearchView({ initialQuery }: { initialQuery?: string }) {
  const activeProvider = useLibraryStore((s) => s.activeProvider);
  const [query, setQuery] = useState(initialQuery ?? "");
  const [submittedQuery, setSubmittedQuery] = useState(initialQuery ?? "");
  const [filter, setFilter] = useState<SearchFilter>("all");
  const [suggestions, setSuggestions] = useState<SearchSuggestion[]>([]);
  const [showSuggestions, setShowSuggestions] = useState(false);
  const [results, setResults] = useState<SearchResults | null>(null);
  const [loading, setLoading] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);

  const inputRef = useRef<HTMLInputElement | null>(null);
  const { playTrack } = usePlayerStore();
  const { navigate, showToast } = useUiStore();

  useEffect(() => {
    inputRef.current?.focus();
    if (initialQuery && initialQuery.trim()) {
      void executeSearch(initialQuery, filter);
    }
  }, [initialQuery]);

  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      setSuggestions([]);
      return;
    }
    const timer = window.setTimeout(() => {
      void api
        .getSearchSuggestions(trimmed)
        .then(setSuggestions)
        .catch(() => setSuggestions([]));
    }, 200);
    return () => window.clearTimeout(timer);
  }, [query]);

  const executeSearch = async (q: string, f: SearchFilter) => {
    const trimmed = q.trim();
    if (!trimmed) return;
    setSubmittedQuery(trimmed);
    setShowSuggestions(false);
    setLoading(true);
    setSearchError(null);
    try {
      const res = await api.searchMusic(trimmed, f === "all" ? null : f, null);
      setResults(res);
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e || "No se pudo completar la búsqueda");
      setSearchError(msg);
      showToast(msg);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (submittedQuery) {
      void executeSearch(submittedQuery, filter);
    }
  }, [filter]);

  const handleLoadMore = async () => {
    if (!results?.continuation || loading) return;
    setLoading(true);
    try {
      const more = await api.searchMusic(
        submittedQuery,
        filter === "all" ? null : filter,
        results.continuation,
      );
      setResults({
        ...results,
        tracks: [...results.tracks, ...more.tracks],
        albums: [...results.albums, ...more.albums],
        artists: [...results.artists, ...more.artists],
        playlists: [...results.playlists, ...more.playlists],
        continuation: more.continuation,
      });
    } finally {
      setLoading(false);
    }
  };

  const handleOpenTopResult = () => {
    const top = results?.topResult;
    if (!top) return;
    if (top.itemType === "track") {
      const tr = mediaItemToTrack(top);
      if (tr) void playTrack(tr);
    } else if (top.itemType === "artist" && top.browseId) {
      navigate({ name: "artist", id: top.browseId, label: top.title });
    } else if (top.itemType === "album" && top.browseId) {
      navigate({ name: "album", id: top.browseId, title: top.title });
    } else if (top.browseId || top.playlistId) {
      navigate({
        name: "playlist",
        id: top.browseId ?? top.playlistId!,
        title: top.title,
      });
    }
  };

  return (
    <div className="px-8 py-6 space-y-6 pb-14">
      <div className="flex flex-col md:flex-row md:items-center justify-between gap-4">
        <div className="relative flex-1 max-w-xl">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void executeSearch(query, filter);
            }}
            className="relative flex items-center"
          >
            <Search className="absolute left-3.5 w-4 h-4 text-zinc-400 pointer-events-none" />
            <input
              ref={inputRef}
              type="text"
              value={query}
              onFocus={() => setShowSuggestions(true)}
              onChange={(e) => {
                setQuery(e.target.value);
                setShowSuggestions(true);
              }}
              placeholder="Artistas, canciones, álbumes y más..."
              className="w-full h-10 pl-10 pr-10 rounded-xl bg-white/[0.06] border border-white/[0.09] focus:border-[var(--accent)]/70 text-sm text-white placeholder-zinc-500 outline-none transition-colors"
            />
            {query && (
              <button
                type="button"
                onClick={() => {
                  setQuery("");
                  setSuggestions([]);
                  inputRef.current?.focus();
                }}
                className="absolute right-3 p-1 rounded-full text-zinc-400 hover:text-white"
              >
                <X className="w-4 h-4" />
              </button>
            )}
          </form>

          {showSuggestions && suggestions.length > 0 && (
            <>
              <div className="fixed inset-0 z-20" onClick={() => setShowSuggestions(false)} />
              <div className="absolute left-0 right-0 mt-1.5 rounded-2xl bg-[var(--bg-elevated)] border border-white/[0.1] shadow-2xl py-2 z-30">
                {suggestions.slice(0, 7).map((sug, idx) => (
                  <button
                    key={`${sug.text}-${idx}`}
                    onClick={() => {
                      setQuery(sug.text);
                      void executeSearch(sug.text, filter);
                    }}
                    className="w-full px-4 py-2 text-left text-sm text-zinc-200 hover:bg-white/[0.07] flex items-center gap-3"
                  >
                    <Search className="w-3.5 h-3.5 text-zinc-500 shrink-0" />
                    <span className="truncate">{sug.text}</span>
                  </button>
                ))}
              </div>
            </>
          )}
        </div>

        <div className="flex items-center gap-1.5 flex-wrap">
          {FILTERS.map((f) => {
            const active = filter === f.id;
            return (
              <motion.button
                key={f.id}
                whileTap={{ scale: 0.96 }}
                onClick={() => setFilter(f.id)}
                className={`relative px-3.5 py-1.5 rounded-full text-xs font-medium border transition-colors ${
                  active
                    ? "border-[var(--accent)] text-white"
                    : "bg-white/[0.06] hover:bg-white/[0.12] border-white/[0.08] text-zinc-200"
                }`}
              >
                {active && (
                  <motion.div
                    layoutId="search-filter-pill"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-full bg-[var(--accent)] shadow pointer-events-none"
                  />
                )}
                <span className="relative z-10">{f.label}</span>
              </motion.button>
            );
          })}
        </div>
      </div>

      {loading && !results && (
        <div className="space-y-6 py-2">
          <div className="grid grid-cols-1 lg:grid-cols-[320px_1fr] gap-6">
            <div className="h-52 rounded-2xl bg-white/[0.05] animate-pulse" />
            <div className="space-y-2">
              {Array.from({ length: 5 }).map((_, i) => (
                <div key={i} className="h-12 rounded-xl bg-white/[0.04] animate-pulse" />
              ))}
            </div>
          </div>
          <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
            {Array.from({ length: 6 }).map((_, i) => (
              <div key={i} className="aspect-square rounded-2xl bg-white/[0.05] animate-pulse" />
            ))}
          </div>
        </div>
      )}

      {!results && !loading && !searchError && (
        <div className="py-16 text-center text-sm text-zinc-500">
          Explora el catálogo completo de{" "}
          {activeProvider === "spotify"
            ? "Spotify"
            : activeProvider === "apple"
              ? "Apple Music"
              : activeProvider === "soundcloud"
                ? "SoundCloud"
                : "YouTube Music"}
          .
        </div>
      )}

      {searchError && !loading && (
        <div className="py-16 text-center space-y-2">
          <div className="text-sm text-zinc-300">No se pudo completar la búsqueda</div>
          <div className="text-xs text-zinc-500 max-w-md mx-auto">{searchError}</div>
        </div>
      )}

      {results &&
        !loading &&
        !results.topResult &&
        results.tracks.length === 0 &&
        results.albums.length === 0 &&
        results.artists.length === 0 &&
        results.playlists.length === 0 && (
          <div className="py-16 text-center text-sm text-zinc-500">
            No se encontraron resultados para «{submittedQuery}».
          </div>
        )}

      {results && (
        <div className="space-y-8">
          {(results.topResult || results.tracks.length > 0) && (
            <div className="grid grid-cols-1 lg:grid-cols-[320px_1fr] gap-6">
              {results.topResult && (
                <div className="space-y-3">
                  <h2 className="text-lg font-bold text-white">Mejor resultado</h2>
                  <div
                    onClick={handleOpenTopResult}
                    className="group relative p-5 rounded-2xl bg-white/[0.045] hover:bg-white/[0.08] border border-white/[0.08] cursor-pointer transition-colors space-y-4"
                  >
                    <TrackCover
                      src={results.topResult.thumbnailUrl}
                      videoId={results.topResult.videoId}
                      alt={results.topResult.title}
                      className={`w-24 h-24 object-cover shadow-xl bg-zinc-800 ${
                        results.topResult.itemType === "artist" ? "rounded-full" : "rounded-2xl"
                      }`}
                      iconClassName="w-8 h-8"
                    />
                    <div>
                      <div className="text-xl font-bold text-white truncate">
                        {results.topResult.title}
                      </div>
                      <div className="text-xs text-zinc-400 mt-1 truncate">
                        {results.topResult.subtitle}
                      </div>
                    </div>
                    {results.topResult.videoId && (
                      <button
                        onClick={(e) => {
                          e.stopPropagation();
                          const tr = mediaItemToTrack(results.topResult!);
                          if (tr) void playTrack(tr);
                        }}
                        className="absolute right-5 bottom-5 w-10 h-10 rounded-full bg-[var(--accent)] hover:brightness-110 text-white flex items-center justify-center shadow-xl opacity-0 translate-y-1 group-hover:opacity-100 group-hover:translate-y-0 transition-all"
                      >
                        <Play className="w-4 h-4 fill-white ml-0.5" />
                      </button>
                    )}
                  </div>
                </div>
              )}

              {results.tracks.length > 0 && (
                <div className="space-y-3 min-w-0">
                  <h2 className="text-lg font-bold text-white">Canciones</h2>
                  <div className="space-y-0.5">
                    {results.tracks.map((track, idx) => (
                      <MotionStaggerItem key={`${track.id}-${idx}`} index={idx}>
                        <TrackRow
                          track={track}
                          index={idx}
                          list={results.tracks}
                        />
                      </MotionStaggerItem>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}

          {results.albums.length > 0 && (
            <section className="space-y-3">
              <h2 className="text-lg font-bold text-white">Álbumes</h2>
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {results.albums.map((item, i) => (
                  <MotionStaggerItem key={`${item.id}-${i}`} index={i}>
                    <MediaCard item={item} />
                  </MotionStaggerItem>
                ))}
              </div>
            </section>
          )}

          {results.artists.length > 0 && (
            <section className="space-y-3">
              <h2 className="text-lg font-bold text-white">Artistas</h2>
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {results.artists.map((item, i) => (
                  <MotionStaggerItem key={`${item.id}-${i}`} index={i}>
                    <MediaCard item={item} />
                  </MotionStaggerItem>
                ))}
              </div>
            </section>
          )}

          {results.playlists.length > 0 && (
            <section className="space-y-3">
              <h2 className="text-lg font-bold text-white">Playlists</h2>
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {results.playlists.map((item, i) => (
                  <MotionStaggerItem key={`${item.id}-${i}`} index={i}>
                    <MediaCard item={item} />
                  </MotionStaggerItem>
                ))}
              </div>
            </section>
          )}

          {results.continuation && (
            <div className="flex justify-center pt-2">
              <button
                onClick={() => void handleLoadMore()}
                disabled={loading}
                className="px-5 py-2 rounded-full bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.08] text-xs font-medium text-zinc-200 transition-colors"
              >
                {loading ? "Cargando..." : "Cargar más"}
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
