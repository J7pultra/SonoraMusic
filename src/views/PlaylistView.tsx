import { useEffect, useState } from "react";
import { ArrowDownToLine, Check, Clock3, Pause, Pencil, Play, Shuffle, X } from "lucide-react";
import { MotionStaggerItem } from "../components/MotionStagger";
import { TrackCover } from "../components/TrackCover";
import { TrackRow } from "../components/TrackRow";
import { extractAccentColor } from "../lib/colorExtractor";
import { api } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { useOfflineStore } from "../store/useOfflineStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import type { Album, Playlist, Track } from "../types/music";

const EMPTY_IDS: string[] = [];

interface PlaylistViewProps {
  mode: "playlist" | "album";
  id: string;
  initialTitle?: string;
}

export function PlaylistView({ mode, id, initialTitle }: PlaylistViewProps) {
  const [playlist, setPlaylist] = useState<Playlist | null>(null);
  const [album, setAlbum] = useState<Album | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [headerAccent, setHeaderAccent] = useState("var(--accent)");

  const { playTrack } = usePlayerStore();
  const { navigate, openEditPlaylistModal } = useUiStore();
  const activeProvider = useLibraryStore((s) => s.activeProvider);
  const isPlaylistEditable = useLibraryStore((s) => s.isPlaylistEditable);
  const cleanId = id.replace(/^spotify:playlist:/, "");
  const playlistVersion = useLibraryStore(
    (s) => s.playlistVersions[cleanId] ?? s.playlistVersions[id] ?? 0,
  );
  const optimisticRemoved = useLibraryStore(
    (s) => s.optimisticRemovedByPlaylist[cleanId] ?? EMPTY_IDS,
  );
  const {
    downloadedIds,
    activeDownloads,
    isPaused,
    downloadPlaylist,
    pauseQueue,
    resumeQueue,
    clearQueue,
    deletePlaylist,
  } = useOfflineStore();

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    setPlaylist(null);
    setAlbum(null);

    const load = async () => {
      try {
        if (mode === "album") {
          const data = await api.getAlbum(id);
          if (!active) return;
          setAlbum(data);
          void extractAccentColor(data.thumbnailUrl).then((c) => active && setHeaderAccent(c));
        } else {
          const data = await api.getPlaylist(id);
          if (!active) return;
          setPlaylist(data);
          void extractAccentColor(data.thumbnailUrl).then((c) => active && setHeaderAccent(c));
        }
      } catch (e) {
        if (active) setError(e instanceof Error ? e.message : String(e));
      } finally {
        if (active) setLoading(false);
      }
    };

    void load();
    return () => {
      active = false;
    };
  }, [mode, id, playlistVersion]);

  const title = mode === "album" ? album?.title : playlist?.title;
  const cover = mode === "album" ? album?.thumbnailUrl : playlist?.thumbnailUrl;
  const description = mode === "album" ? album?.description : playlist?.description;
  const rawTracks: Track[] = mode === "album" ? album?.tracks ?? [] : playlist?.tracks ?? [];
  const tracks: Track[] =
    mode === "playlist" && optimisticRemoved.length > 0
      ? rawTracks.filter((t) => !optimisticRemoved.includes(t.id))
      : rawTracks;
  const canEditThisPlaylist =
    mode === "playlist" && activeProvider === "spotify" && isPlaylistEditable(id);
  const durationText = mode === "album" ? album?.durationText : playlist?.durationText;
  const audioPlaylistId = mode === "album" ? album?.audioPlaylistId : playlist?.id;

  const handlePlayAll = () => {
    if (tracks.length === 0) return;
    void playTrack(tracks[0], tracks, 0, audioPlaylistId);
  };

  const handleShufflePlay = () => {
    if (tracks.length === 0) return;
    const shuffled = [...tracks].sort(() => Math.random() - 0.5);
    void playTrack(shuffled[0], shuffled, 0, audioPlaylistId);
  };

  const handleLoadMore = async () => {
    if (mode !== "playlist" || !playlist?.continuation || loadingMore) return;
    setLoadingMore(true);
    try {
      const more = await api.getPlaylist(id, playlist.continuation);
      setPlaylist({
        ...playlist,
        tracks: [...playlist.tracks, ...more.tracks],
        continuation: more.continuation,
      });
    } finally {
      setLoadingMore(false);
    }
  };

  if (loading) {
    return (
      <div className="px-8 py-8 space-y-6">
        <div className="flex items-end gap-6">
          <div className="w-52 h-52 rounded-2xl bg-white/[0.06] animate-pulse shrink-0" />
          <div className="space-y-3 flex-1">
            <div className="h-4 w-20 rounded bg-white/[0.06] animate-pulse" />
            <div className="h-10 w-72 rounded bg-white/[0.08] animate-pulse" />
            <div className="h-4 w-48 rounded bg-white/[0.05] animate-pulse" />
          </div>
        </div>
        <div className="space-y-2 pt-4">
          {Array.from({ length: 8 }).map((_, i) => (
            <div key={i} className="h-12 rounded-xl bg-white/[0.04] animate-pulse" />
          ))}
        </div>
      </div>
    );
  }

  if (error) {
    return (
      <div className="p-8 text-sm text-red-300">
        Error cargando {mode === "album" ? "el álbum" : "la playlist"}: {error}
      </div>
    );
  }

  return (
    <div className="relative min-h-full pb-14">
      <div
        className="pointer-events-none absolute inset-x-0 top-0 h-80 opacity-25 transition-colors duration-500"
        style={{
          background: `radial-gradient(ellipse at top left, ${headerAccent} 0%, transparent 70%)`,
        }}
      />

      <div className="relative px-8 pt-7 pb-6 flex flex-col sm:flex-row sm:items-end gap-7">
        <TrackCover
          src={cover}
          videoId={tracks[0]?.id}
          alt={title ?? initialTitle ?? ""}
          className="w-52 h-52 rounded-2xl object-cover shadow-2xl border border-white/[0.1] bg-zinc-900 shrink-0"
          iconClassName="w-12 h-12"
        />
        <div className="min-w-0 space-y-2.5">
          <div className="text-[11px] font-semibold uppercase tracking-widest text-[var(--accent-text)]">
            {mode === "album" ? "Álbum" : "Playlist"}
          </div>
          <div className="flex items-center gap-2.5 flex-wrap">
            <h1 className="text-3xl lg:text-4xl font-bold tracking-tight text-white break-words">
              {title ?? initialTitle}
            </h1>
            {canEditThisPlaylist && playlist && (
              <button
                type="button"
                onClick={() =>
                  openEditPlaylistModal(id, playlist.title, playlist.description ?? "")
                }
                title="Editar detalles de la playlist"
                className="p-2 rounded-xl bg-white/[0.06] hover:bg-white/[0.12] border border-white/[0.08] text-zinc-300 hover:text-white transition-colors"
              >
                <Pencil className="w-4 h-4" />
              </button>
            )}
          </div>

          {description && (
            <p className="text-xs text-zinc-300/85 line-clamp-2 max-w-2xl">
              {description}
            </p>
          )}

          <div className="flex flex-wrap items-center gap-2 text-xs text-zinc-300">
            {mode === "album" && album?.artists && album.artists.length > 0 && (
              <span className="font-semibold text-[var(--accent-text)]">
                {album.artists.map((a, idx) => (
                  <span key={`${a.name}-${idx}`}>
                    {idx > 0 && ", "}
                    {a.id ? (
                      <button
                        onClick={() => navigate({ name: "artist", id: a.id!, label: a.name })}
                        className="hover:underline"
                      >
                        {a.name}
                      </button>
                    ) : (
                      a.name
                    )}
                  </span>
                ))}
              </span>
            )}
            {mode === "playlist" && playlist?.author && (
              <span className="font-semibold text-zinc-100">{playlist.author}</span>
            )}
            {mode === "album" && album?.year && <span>• {album.year}</span>}
            <span>• {tracks.length} canciones</span>
            {durationText && !/cancion|song/i.test(durationText) && (
              <span>• {durationText}</span>
            )}
          </div>

          <div className="flex items-center gap-3 pt-2 flex-wrap">
            <button
              onClick={handlePlayAll}
              disabled={tracks.length === 0}
              className="h-10 px-6 rounded-xl bg-[var(--accent)] hover:brightness-110 active:scale-[0.98] text-white font-semibold text-sm flex items-center gap-2 shadow-lg shadow-[var(--accent)]/25 transition-all disabled:opacity-40"
            >
              <Play className="w-4 h-4 fill-white" />
              Reproducir
            </button>
            <button
              onClick={handleShufflePlay}
              disabled={tracks.length === 0}
              className="h-10 px-5 rounded-xl bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.08] text-white font-medium text-sm flex items-center gap-2 transition-colors disabled:opacity-40"
            >
              <Shuffle className="w-4 h-4" />
              Aleatorio
            </button>

            {tracks.length > 0 && (() => {
              const totalCount = tracks.length;
              const downloadedCount = tracks.filter((t) => downloadedIds.has(t.id)).length;
              const activeCount = tracks.filter((t) => Boolean(activeDownloads[t.id])).length;
              const allDownloaded = downloadedCount === totalCount;

              if (activeCount > 0) {
                return (
                  <div className="h-10 px-4 rounded-xl bg-white/[0.08] border border-white/[0.1] flex items-center gap-2.5 text-xs font-medium text-zinc-200">
                    <span className="w-2 h-2 rounded-full bg-emerald-400 animate-pulse" />
                    <span>
                      Descargando {downloadedCount}/{totalCount}
                    </span>
                    <button
                      onClick={() => void (isPaused ? resumeQueue() : pauseQueue())}
                      className="p-1 rounded hover:bg-white/[0.1] text-zinc-300 hover:text-white"
                      title={isPaused ? "Reanudar" : "Pausar"}
                    >
                      {isPaused ? <Play className="w-3.5 h-3.5" /> : <Pause className="w-3.5 h-3.5" />}
                    </button>
                    <button
                      onClick={() => void clearQueue()}
                      className="p-1 rounded hover:bg-white/[0.1] text-zinc-400 hover:text-red-400"
                      title="Cancelar cola"
                    >
                      <X className="w-3.5 h-3.5" />
                    </button>
                  </div>
                );
              }

              if (allDownloaded) {
                return (
                  <button
                    onClick={() => void deletePlaylist(id, true)}
                    className="h-10 px-5 rounded-xl bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-500/30 text-emerald-300 font-medium text-sm flex items-center gap-2 transition-colors"
                    title="Eliminar descarga offline"
                  >
                    <span className="w-4 h-4 rounded-full bg-emerald-500 text-black flex items-center justify-center">
                      <Check className="w-2.5 h-2.5 stroke-[3]" />
                    </span>
                    Descargada
                  </button>
                );
              }

              return (
                <button
                  onClick={() =>
                    void downloadPlaylist(
                      {
                        id,
                        title: title ?? initialTitle ?? "Colección",
                        subtitle:
                          mode === "album"
                            ? album?.artists.map((a) => a.name).join(", ") ?? "Álbum"
                            : playlist?.author ?? "Playlist",
                        thumbnailUrl: cover ?? null,
                      },
                      tracks,
                    )
                  }
                  className="h-10 px-5 rounded-xl bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.08] text-white font-medium text-sm flex items-center gap-2 transition-colors"
                >
                  <ArrowDownToLine className="w-4 h-4" />
                  Descargar
                </button>
              );
            })()}
          </div>
        </div>
      </div>

      <div className="relative px-8">
        <div
          className={`grid items-center gap-3 px-3 py-2 border-b border-white/[0.07] text-[11px] font-semibold uppercase tracking-wider text-zinc-500 mb-1 ${
            mode === "album"
              ? "grid-cols-[32px_minmax(0,1fr)_auto_auto_64px_32px]"
              : "grid-cols-[32px_minmax(0,1.4fr)_minmax(0,1fr)_auto_auto_64px_32px]"
          }`}
        >
          <span className="text-center">#</span>
          <span>Título</span>
          {mode !== "album" && <span>Álbum</span>}
          <span />
          <span />
          <span className="flex justify-end">
            <Clock3 className="w-3.5 h-3.5" />
          </span>
          <span />
        </div>

        <div className="space-y-0.5">
          {tracks.map((track, idx) => (
            <MotionStaggerItem key={`${track.id}-${idx}`} index={idx}>
              <TrackRow
                track={track}
                index={idx}
                list={tracks}
                playlistId={audioPlaylistId}
                hideAlbum={mode === "album"}
              />
            </MotionStaggerItem>
          ))}
        </div>

        {playlist?.continuation && (
          <div className="flex justify-center pt-6">
            <button
              onClick={() => void handleLoadMore()}
              disabled={loadingMore}
              className="px-5 py-2 rounded-full bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.08] text-xs font-medium text-zinc-200 transition-colors"
            >
              {loadingMore ? "Cargando más..." : "Cargar más canciones"}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
