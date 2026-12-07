import { useMemo, useState } from "react";
import {
  ArrowDownToLine,
  Clock3,
  ListMusic,
  Pause,
  Play,
  Search,
  Shuffle,
  Trash2,
  X,
} from "lucide-react";
import { MotionStaggerItem } from "../components/MotionStagger";
import { TrackCover } from "../components/TrackCover";
import { TrackRow } from "../components/TrackRow";
import { useOfflineStore } from "../store/useOfflineStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { offlineTrackToTrack } from "../types/music";

function formatSize(bytes: number): string {
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function DownloadsView() {
  const {
    tracks,
    playlists,
    totalSizeBytes,
    activeDownloads,
    activeVideoId,
    isPaused,
    queueCount,
    proxyOrigin,
    pauseQueue,
    resumeQueue,
    clearQueue,
    deletePlaylist,
  } = useOfflineStore();
  const { playTrack } = usePlayerStore();
  const [filterQuery, setFilterQuery] = useState("");

  const trackMap = useMemo(() => {
    const map = new Map<string, ReturnType<typeof offlineTrackToTrack>>();
    for (const t of tracks) {
      map.set(t.id, offlineTrackToTrack(t));
    }
    return map;
  }, [tracks]);

  const playableTracks = useMemo(() => {
    const q = filterQuery.trim().toLowerCase();
    return tracks
      .filter((t) => {
        if (!q) return true;
        return (
          t.title.toLowerCase().includes(q) ||
          t.artist.toLowerCase().includes(q) ||
          t.album.toLowerCase().includes(q)
        );
      })
      .map(offlineTrackToTrack);
  }, [tracks, filterQuery]);

  const activeProgress = activeVideoId
    ? activeDownloads[activeVideoId]
    : Object.values(activeDownloads)[0];

  const handlePlayAll = () => {
    if (playableTracks.length === 0) return;
    void playTrack(playableTracks[0], playableTracks, 0);
  };

  const handleShuffle = () => {
    if (playableTracks.length === 0) return;
    const shuffled = [...playableTracks].sort(() => Math.random() - 0.5);
    void playTrack(shuffled[0], shuffled, 0);
  };

  const handlePlayOfflinePlaylist = (trackIds: string[]) => {
    const list = trackIds
      .map((id) => trackMap.get(id))
      .filter((t): t is NonNullable<typeof t> => Boolean(t));
    if (list.length === 0) return;
    void playTrack(list[0], list, 0);
  };

  return (
    <div className="px-8 py-6 space-y-8 pb-16">
      {/* Header */}
      <div className="flex flex-col md:flex-row md:items-end justify-between gap-4 border-b border-white/[0.07] pb-6">
        <div className="space-y-1.5">
          <div className="text-[11px] font-semibold uppercase tracking-widest text-emerald-400">
            Biblioteca sin conexión
          </div>
          <h1 className="text-3xl font-bold tracking-tight text-white">Descargas</h1>
          <p className="text-xs text-zinc-400">
            {tracks.length} {tracks.length === 1 ? "canción" : "canciones"} •{" "}
            {formatSize(totalSizeBytes)} en disco
          </p>
        </div>

        <div className="flex items-center gap-3 flex-wrap">
          <div className="relative">
            <Search className="absolute left-3 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-zinc-400 pointer-events-none" />
            <input
              type="text"
              value={filterQuery}
              onChange={(e) => setFilterQuery(e.target.value)}
              placeholder="Filtrar descargas..."
              className="h-9 w-56 pl-8 pr-7 rounded-xl bg-white/[0.06] border border-white/[0.08] focus:border-white/25 text-xs text-white placeholder-zinc-500 outline-none"
            />
            {filterQuery && (
              <button
                onClick={() => setFilterQuery("")}
                className="absolute right-2 top-1/2 -translate-y-1/2 text-zinc-400 hover:text-white"
              >
                <X className="w-3.5 h-3.5" />
              </button>
            )}
          </div>

          <button
            onClick={handlePlayAll}
            disabled={playableTracks.length === 0}
            className="h-9 px-5 rounded-xl bg-[var(--accent)] hover:brightness-110 text-white text-xs font-semibold flex items-center gap-2 transition-all disabled:opacity-40"
          >
            <Play className="w-3.5 h-3.5 fill-white" />
            Reproducir todo
          </button>

          <button
            onClick={handleShuffle}
            disabled={playableTracks.length === 0}
            className="h-9 px-4 rounded-xl bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.08] text-white text-xs font-medium flex items-center gap-2 transition-colors disabled:opacity-40"
          >
            <Shuffle className="w-3.5 h-3.5" />
            Aleatorio
          </button>
        </div>
      </div>

      {/* Active Queue Banner */}
      {queueCount > 0 && activeProgress && (
        <div className="rounded-2xl bg-white/[0.05] border border-white/[0.1] p-4 space-y-3">
          <div className="flex items-center justify-between gap-4">
            <div className="min-w-0">
              <div className="flex items-center gap-2 text-xs font-semibold text-emerald-400">
                <span className="w-2 h-2 rounded-full bg-emerald-400 animate-pulse" />
                {isPaused ? "Cola en pausa" : "Descargando ahora"}
                <span className="text-zinc-400 font-normal">
                  • {queueCount === 1 ? "Última canción" : `Quedan ${queueCount} canciones`}
                </span>
              </div>
              <div className="text-sm font-semibold text-white truncate mt-0.5">
                {activeProgress.title} —{" "}
                <span className="text-zinc-400 font-normal">{activeProgress.artist}</span>
              </div>
            </div>

            <div className="flex items-center gap-2 shrink-0">
              <span className="text-xs font-mono text-zinc-300 tabular-nums">
                {Math.round(activeProgress.percent)}%
              </span>
              <button
                onClick={() => void (isPaused ? resumeQueue() : pauseQueue())}
                className="px-3 py-1.5 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] text-xs font-medium text-white flex items-center gap-1.5 transition-colors"
              >
                {isPaused ? (
                  <>
                    <Play className="w-3.5 h-3.5" />
                    Reanudar
                  </>
                ) : (
                  <>
                    <Pause className="w-3.5 h-3.5" />
                    Pausar
                  </>
                )}
              </button>
              <button
                onClick={() => void clearQueue()}
                className="px-3 py-1.5 rounded-lg bg-red-500/15 hover:bg-red-500/25 text-xs font-medium text-red-300 transition-colors"
              >
                Cancelar
              </button>
            </div>
          </div>

          <div className="w-full h-1.5 rounded-full bg-white/[0.08] overflow-hidden">
            <div
              style={{ width: `${Math.min(100, activeProgress.percent)}%` }}
              className="h-full bg-emerald-400 rounded-full transition-all duration-150"
            />
          </div>
        </div>
      )}

      {/* Downloaded Playlists */}
      {playlists.length > 0 && !filterQuery.trim() && (
        <section className="space-y-3">
          <h2 className="text-lg font-bold text-white">Playlists y Álbumes guardados</h2>
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-3.5">
            {playlists.map((pl, pIdx) => {
              const firstTrackId = pl.trackIds[0];
              const plCoverSrc =
                pl.coverFilename && proxyOrigin
                  ? `${proxyOrigin}/offline-cover/pl_${encodeURIComponent(pl.id)}`
                  : null;
              const availableCount = pl.trackIds.filter((id) => trackMap.has(id)).length;

              return (
                <MotionStaggerItem key={pl.id} index={pIdx}>
                  <div
                    onClick={() => handlePlayOfflinePlaylist(pl.trackIds)}
                    className="group flex items-center gap-3 p-2.5 rounded-2xl bg-white/[0.045] hover:bg-white/[0.09] active:scale-[0.98] border border-white/[0.07] cursor-pointer transition-all duration-150"
                  >
                    <div className="relative w-14 h-14 rounded-xl overflow-hidden shrink-0 bg-zinc-800">
                      {plCoverSrc || firstTrackId ? (
                        <TrackCover
                          src={plCoverSrc}
                          videoId={firstTrackId}
                          alt={pl.title}
                          className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
                          iconClassName="w-5 h-5"
                        />
                      ) : (
                        <div className="w-full h-full flex items-center justify-center text-zinc-500">
                          <ListMusic className="w-5 h-5" />
                        </div>
                      )}
                      <span className="absolute inset-0 bg-black/50 opacity-0 group-hover:opacity-100 flex items-center justify-center transition-opacity">
                        <Play className="w-5 h-5 text-white fill-white ml-0.5" />
                      </span>
                    </div>
                    <div className="min-w-0 flex-1">
                      <div className="text-sm font-semibold text-white truncate">
                        {pl.title}
                      </div>
                      <div className="text-xs text-zinc-400 truncate">
                        {availableCount} canciones
                      </div>
                    </div>
                    <button
                      onClick={(e) => {
                        e.stopPropagation();
                        void deletePlaylist(pl.id, true);
                      }}
                      className="p-2 rounded-lg text-zinc-500 opacity-0 group-hover:opacity-100 hover:text-red-400 hover:bg-white/[0.08] transition-all"
                      title="Eliminar playlist offline"
                    >
                      <Trash2 className="w-4 h-4" />
                    </button>
                  </div>
                </MotionStaggerItem>
              );
            })}
          </div>
        </section>
      )}

      {/* Downloaded Tracks List */}
      {tracks.length === 0 ? (
        <div className="py-20 flex flex-col items-center justify-center text-center space-y-3">
          <div className="w-14 h-14 rounded-2xl bg-white/[0.05] border border-white/[0.08] flex items-center justify-center text-zinc-400">
            <ArrowDownToLine className="w-6 h-6" />
          </div>
          <div className="text-base font-semibold text-white">
            Aún no tienes canciones descargadas
          </div>
          <p className="text-xs text-zinc-400 max-w-sm leading-relaxed">
            Descarga cualquier canción, álbum o playlist para escucharla sin conexión a
            internet con carátula, letras y Modo Mix DJ intactos.
          </p>
        </div>
      ) : playableTracks.length === 0 ? (
        <div className="py-12 text-center text-sm text-zinc-500">
          Ninguna descarga coincide con "{filterQuery}".
        </div>
      ) : (
        <section className="space-y-2">
          <div className="grid items-center gap-3 px-3 py-2 border-b border-white/[0.07] text-[11px] font-semibold uppercase tracking-wider text-zinc-500 grid-cols-[32px_minmax(0,1.4fr)_minmax(0,1fr)_auto_auto_64px_32px]">
            <span className="text-center">#</span>
            <span>Título</span>
            <span>Álbum</span>
            <span />
            <span />
            <span className="flex justify-end">
              <Clock3 className="w-3.5 h-3.5" />
            </span>
            <span />
          </div>
          <div className="space-y-0.5">
            {playableTracks.map((track, idx) => (
              <MotionStaggerItem key={track.id} index={idx}>
                <TrackRow
                  track={track}
                  index={idx}
                  list={playableTracks}
                />
              </MotionStaggerItem>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
