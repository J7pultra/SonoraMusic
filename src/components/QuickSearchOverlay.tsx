import { useEffect, useRef, useState } from "react";
import { motion } from "framer-motion";
import { ListPlus, Play, Search } from "lucide-react";
import { TrackCover } from "./TrackCover";
import { api, events } from "../lib/tauri";
import { applyDomPerf, applyDomTheme, resolveEffectivePerf } from "../store/useThemeStore";
import { formatTime, type Track } from "../types/music";

export function QuickSearchOverlay() {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<Track[]>([]);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [loading, setLoading] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
    void Promise.all([
      api.getConfig(),
      api.getHardwareProfile().catch(() => null),
    ])
      .then(([cfg, hw]) => {
        const pref = cfg.themePreference ?? "auto";
        applyDomTheme(pref === "auto" ? cfg.activeProvider ?? "youtube" : pref);
        applyDomPerf(resolveEffectivePerf(cfg.performanceMode ?? "auto", hw));
      })
      .catch(() => {});

    const unlisten = events.onOverlayOpened(() => {
      setQuery("");
      setResults([]);
      setSelectedIndex(0);
      window.setTimeout(() => inputRef.current?.focus(), 30);
    });
    const unlistenTheme = events.onThemeChanged((theme) => {
      applyDomTheme(theme);
    });
    const unlistenPerf = events.onPerfChanged((perf) => {
      applyDomPerf(perf);
    });
    return () => {
      void unlisten.then((u) => u());
      void unlistenTheme.then((u) => u());
      void unlistenPerf.then((u) => u());
    };
  }, []);

  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      setResults([]);
      setLoading(false);
      return;
    }

    setLoading(true);
    const timer = window.setTimeout(() => {
      void api
        .searchMusic(trimmed, "songs", null)
        .then((res) => {
          setResults(res.tracks.slice(0, 8));
          setSelectedIndex(0);
          setLoading(false);
        })
        .catch(() => {
          setLoading(false);
        });
    }, 180);

    return () => window.clearTimeout(timer);
  }, [query]);

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      void api.hideOverlay();
      return;
    }
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSelectedIndex((i) => (results.length > 0 ? (i + 1) % results.length : 0));
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      setSelectedIndex((i) =>
        results.length > 0 ? (i - 1 + results.length) % results.length : 0,
      );
      return;
    }
    if (e.key === "Enter" && results[selectedIndex]) {
      e.preventDefault();
      const target = results[selectedIndex];
      if (e.shiftKey) {
        void api.overlayQueueTrack(target);
      } else {
        void api.overlayPlayTrack(target);
      }
    }
  };

  return (
    <div className="h-screen w-screen p-3 flex items-start justify-center bg-transparent select-none">
      <motion.div
        initial={{ scale: 0.96, opacity: 0, y: -8 }}
        animate={{ scale: 1, opacity: 1, y: 0 }}
        transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
        className="sonora-glass-overlay w-full h-full rounded-2xl bg-[var(--bg-elevated)] backdrop-blur-2xl border border-white/[0.12] shadow-2xl flex flex-col overflow-hidden"
      >
        <div className="flex items-center gap-3 px-4 h-14 border-b border-white/[0.08] shrink-0">
          <Search className="w-5 h-5 text-[var(--accent-text)] shrink-0" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={handleKeyDown}
            placeholder="Búsqueda rápida en Sonora..."
            className="flex-1 bg-transparent text-base text-white placeholder-zinc-500 outline-none"
          />
          {loading && (
            <span className="w-4 h-4 rounded-full border-2 border-[var(--accent-text)] border-t-transparent animate-spin shrink-0" />
          )}
          <kbd className="text-[10px] px-1.5 py-0.5 rounded bg-white/[0.08] text-zinc-400 font-mono">
            ESC
          </kbd>
        </div>

        <div className="flex-1 overflow-y-auto sonora-scroll p-2">
          {!query.trim() ? (
            <div className="h-full flex flex-col items-center justify-center text-center px-6 text-xs text-zinc-400 gap-2">
              <div className="text-zinc-200 font-medium text-sm">
                Spotlight de Sonora
              </div>
              <div>
                Pulsa{" "}
                <kbd className="px-1.5 py-0.5 rounded bg-white/[0.08] text-zinc-200">Enter</kbd>{" "}
                para reproducir o{" "}
                <kbd className="px-1.5 py-0.5 rounded bg-white/[0.08] text-zinc-200">
                  Shift + Enter
                </kbd>{" "}
                para añadir a la cola.
              </div>
            </div>
          ) : results.length === 0 && !loading ? (
            <div className="h-full flex items-center justify-center text-xs text-zinc-500">
              No se encontraron canciones para "{query}"
            </div>
          ) : (
            <div className="space-y-1">
              {results.map((track, idx) => {
                const active = idx === selectedIndex;
                return (
                  <div
                    key={`${track.id}-${idx}`}
                    onMouseEnter={() => setSelectedIndex(idx)}
                    onClick={() => void api.overlayPlayTrack(track)}
                    className={`flex items-center gap-3 px-3 py-2 rounded-xl cursor-pointer transition-colors ${
                      active ? "bg-white/[0.11]" : "hover:bg-white/[0.06]"
                    }`}
                  >
                    <TrackCover
                      src={track.thumbnailUrl}
                      videoId={track.id}
                      alt={track.title}
                      className="w-10 h-10 rounded-lg object-cover shrink-0 bg-zinc-800"
                      iconClassName="w-4 h-4"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-medium text-white truncate">
                        {track.title}
                      </div>
                      <div className="text-xs text-zinc-400 truncate">
                        {track.artists.map((a) => a.name).join(", ")}
                        {track.album ? ` • ${track.album.name}` : ""}
                      </div>
                    </div>
                    <span className="text-xs text-zinc-500 tabular-nums mr-1">
                      {track.durationText ?? formatTime(track.durationSeconds)}
                    </span>
                    <button
                      onClick={(e) => {
                        e.stopPropagation();
                        void api.overlayQueueTrack(track);
                      }}
                      className="p-1.5 rounded-lg text-zinc-400 hover:text-white hover:bg-white/[0.1] transition-colors"
                      title="Añadir a la cola (Shift+Enter)"
                    >
                      <ListPlus className="w-4 h-4" />
                    </button>
                    <button
                      onClick={(e) => {
                        e.stopPropagation();
                        void api.overlayPlayTrack(track);
                      }}
                      className="p-1.5 rounded-full bg-[var(--accent)] text-white hover:brightness-110 transition-all"
                      title="Reproducir (Enter)"
                    >
                      <Play className="w-3.5 h-3.5 fill-white ml-0.5" />
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      </motion.div>
    </div>
  );
}
