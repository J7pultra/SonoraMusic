import { useState } from "react";
import { motion } from "framer-motion";
import {
  ArrowDownToLine,
  Check,
  Disc,
  Heart,
  ListPlus,
  MoreHorizontal,
  Pause,
  Play,
  Radio,
  Trash2,
  User,
  X,
} from "lucide-react";
import { useLibraryStore } from "../store/useLibraryStore";
import { useOfflineStore } from "../store/useOfflineStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import { formatTime, type Track } from "../types/music";
import { TrackCover } from "./TrackCover";

interface TrackRowProps {
  track: Track;
  index: number;
  list?: Track[];
  playlistId?: string | null;
  hideAlbum?: boolean;
}

function CircularDownloadRing({ percent }: { percent: number }) {
  const radius = 7;
  const circumference = 2 * Math.PI * radius;
  const clamped = Math.max(4, Math.min(100, percent));
  const offset = circumference - (clamped / 100) * circumference;

  return (
    <svg className="w-4 h-4 -rotate-90" viewBox="0 0 18 18">
      <circle
        cx="9"
        cy="9"
        r={radius}
        fill="none"
        stroke="rgba(255,255,255,0.18)"
        strokeWidth="2"
      />
      <circle
        cx="9"
        cy="9"
        r={radius}
        fill="none"
        stroke="#10b981"
        strokeWidth="2"
        strokeLinecap="round"
        strokeDasharray={circumference}
        strokeDashoffset={offset}
      />
    </svg>
  );
}

export function TrackRow({
  track,
  index,
  list,
  playlistId,
  hideAlbum = false,
}: TrackRowProps) {
  const {
    currentTrack,
    isPlaying,
    loadingTrackId,
    playTrack,
    togglePlay,
    addToQueue,
    playNextInQueue,
  } = usePlayerStore();
  const { isTrackLiked, toggleLike } = useLibraryStore();
  const {
    downloadedIds,
    activeDownloads,
    downloadTrack,
    cancelTrack,
    deleteTrack,
  } = useOfflineStore();
  const { navigate, showToast, openTrackContextMenu } = useUiStore();
  const [menuOpen, setMenuOpen] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);

  const cur = currentTrack();
  const isCurrent = cur?.id === track.id;
  const isLoading = loadingTrackId === track.id;
  const liked = isTrackLiked(track);

  const isDownloaded = downloadedIds.has(track.id);
  const progress = activeDownloads[track.id];

  const handleRowPlay = () => {
    if (isCurrent) {
      void togglePlay();
    } else {
      void playTrack(track, list, index, playlistId);
    }
  };

  return (
    <div
      onDoubleClick={handleRowPlay}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        openTrackContextMenu(e.clientX, e.clientY, track, list, index, playlistId);
      }}
      onMouseLeave={() => setConfirmDelete(false)}
      className={`group relative grid items-center gap-3 px-3 py-2 rounded-xl transition-colors cursor-default ${
        hideAlbum
          ? "grid-cols-[32px_minmax(0,1fr)_auto_auto_64px_32px]"
          : "grid-cols-[32px_minmax(0,1.4fr)_minmax(0,1fr)_auto_auto_64px_32px]"
      } ${
        isCurrent
          ? "bg-white/[0.08] border border-white/[0.06]"
          : "hover:bg-white/[0.05] border border-transparent"
      }`}
    >
      {/* Index / Play toggle */}
      <div className="flex items-center justify-center w-8">
        <button
          onClick={handleRowPlay}
          className="w-7 h-7 flex items-center justify-center rounded-lg text-zinc-400 hover:text-white"
          title={isCurrent && isPlaying ? "Pausar" : "Reproducir"}
        >
          {isLoading ? (
            <span className="w-3.5 h-3.5 rounded-full border-2 border-[var(--accent-text)] border-t-transparent animate-spin" />
          ) : isCurrent && isPlaying ? (
            <>
              <span className="group-hover:hidden flex items-end gap-[2px] h-3">
                <span className="w-[2px] h-full bg-[var(--accent-text)] rounded-full origin-bottom animate-eq-1" />
                <span className="w-[2px] h-full bg-[var(--accent-text)] rounded-full origin-bottom animate-eq-2" />
                <span className="w-[2px] h-full bg-[var(--accent-text)] rounded-full origin-bottom animate-eq-3" />
              </span>
              <Pause className="hidden group-hover:block w-4 h-4 text-white fill-white" />
            </>
          ) : (
            <>
              <span
                className={`group-hover:hidden text-xs tabular-nums ${
                  isCurrent ? "text-[var(--accent-text)] font-semibold" : "text-zinc-500"
                }`}
              >
                {index + 1}
              </span>
              <Play className="hidden group-hover:block w-4 h-4 text-white fill-white" />
            </>
          )}
        </button>
      </div>

      {/* Cover + Title + Artist */}
      <div className="flex items-center gap-3 min-w-0">
        <TrackCover
          src={track.thumbnailUrl}
          videoId={track.id}
          alt={track.title}
          className="w-10 h-10 rounded-lg object-cover shrink-0 bg-zinc-800 border border-white/[0.06]"
          iconClassName="w-4 h-4"
        />
        <div className="min-w-0">
          <div className="flex items-center gap-1.5">
            <span
              onClick={handleRowPlay}
              className={`text-[13px] font-medium truncate cursor-pointer ${
                isCurrent ? "text-[var(--accent-text)]" : "text-zinc-100"
              }`}
            >
              {track.title}
            </span>
            {track.isExplicit && (
              <span className="px-1 py-[1px] rounded text-[9px] font-bold bg-white/[0.12] text-zinc-200 shrink-0">
                E
              </span>
            )}
          </div>
          <div className="text-xs text-zinc-400 truncate">
            {track.artists.length > 0 ? (
              track.artists.map((a, i) => (
                <span key={`${a.name}-${i}`}>
                  {i > 0 && ", "}
                  {a.id ? (
                    <button
                      onClick={(e) => {
                        e.stopPropagation();
                        navigate({ name: "artist", id: a.id!, label: a.name });
                      }}
                      className="hover:text-white hover:underline transition-colors"
                    >
                      {a.name}
                    </button>
                  ) : (
                    <span>{a.name}</span>
                  )}
                </span>
              ))
            ) : (
              <span>Artista desconocido</span>
            )}
          </div>
        </div>
      </div>

      {/* Album */}
      {!hideAlbum && (
        <div className="min-w-0 text-xs text-zinc-400 truncate">
          {track.album ? (
            track.album.id ? (
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  navigate({
                    name: "album",
                    id: track.album!.id!,
                    title: track.album!.name,
                  });
                }}
                className="hover:text-white hover:underline truncate max-w-full block text-left"
              >
                {track.album.name}
              </button>
            ) : (
              <span className="truncate">{track.album.name}</span>
            )
          ) : (
            <span className="text-zinc-600">—</span>
          )}
        </div>
      )}

      {/* Offline Download Control */}
      <div className="flex items-center justify-center">
        {progress ? (
          <button
            onClick={(e) => {
              e.stopPropagation();
              void cancelTrack(track.id);
            }}
            className="relative p-1.5 rounded-full hover:bg-white/[0.08] flex items-center justify-center group/dl"
            title={`Descargando ${Math.round(progress.percent)}% — Clic para cancelar`}
          >
            <span className="group-hover/dl:hidden">
              <CircularDownloadRing percent={progress.percent} />
            </span>
            <X className="hidden group-hover/dl:block w-4 h-4 text-red-400" />
          </button>
        ) : isDownloaded ? (
          confirmDelete ? (
            <button
              onClick={(e) => {
                e.stopPropagation();
                setConfirmDelete(false);
                void deleteTrack(track.id);
              }}
              className="px-2 py-0.5 rounded-full bg-red-500/20 border border-red-500/40 text-[10px] font-medium text-red-300 hover:bg-red-500/30 transition-colors"
              title="Confirmar eliminación"
            >
              Eliminar
            </button>
          ) : (
            <button
              onClick={(e) => {
                e.stopPropagation();
                setConfirmDelete(true);
              }}
              className="p-1.5 rounded-full text-emerald-400 hover:bg-white/[0.08] transition-colors"
              title="Descargada sin conexión (clic para eliminar)"
            >
              <span className="w-4 h-4 rounded-full bg-emerald-500 text-black flex items-center justify-center">
                <Check className="w-2.5 h-2.5 stroke-[3]" />
              </span>
            </button>
          )
        ) : (
          <button
            onClick={(e) => {
              e.stopPropagation();
              void downloadTrack(track);
            }}
            className="p-1.5 rounded-lg text-zinc-400 opacity-0 group-hover:opacity-100 hover:text-white hover:bg-white/[0.08] transition-all"
            title="Descargar para escuchar sin conexión"
          >
            <ArrowDownToLine className="w-4 h-4" />
          </button>
        )}
      </div>

      {/* Like heart */}
      <motion.button
        whileTap={{ scale: 0.85 }}
        animate={liked ? { scale: [1, 1.35, 0.95, 1] } : { scale: 1 }}
        transition={{ duration: 0.3, ease: [0.22, 1, 0.36, 1] }}
        onClick={(e) => {
          e.stopPropagation();
          void toggleLike(track);
        }}
        className={`p-1.5 rounded-lg transition-colors ${
          liked
            ? "text-[var(--accent-text)] opacity-100"
            : "text-zinc-400 opacity-0 group-hover:opacity-100 hover:text-white"
        }`}
        title={liked ? "Quitar Me gusta" : "Me gusta"}
      >
        <Heart className={`w-4 h-4 ${liked ? "fill-[var(--accent-text)]" : ""}`} />
      </motion.button>

      {/* Duration */}
      <div className="text-xs text-zinc-400 tabular-nums text-right">
        {track.durationText ?? formatTime(track.durationSeconds)}
      </div>

      {/* Context Menu */}
      <div className="relative flex justify-end">
        <button
          onClick={(e) => {
            e.stopPropagation();
            setMenuOpen((v) => !v);
          }}
          className="p-1.5 rounded-lg text-zinc-400 opacity-0 group-hover:opacity-100 hover:text-white hover:bg-white/[0.08] transition-all"
          title="Más opciones"
        >
          <MoreHorizontal className="w-4 h-4" />
        </button>

        {menuOpen && (
          <>
            <div className="fixed inset-0 z-40" onClick={() => setMenuOpen(false)} />
            <div className="absolute right-0 top-8 w-52 rounded-xl bg-[var(--bg-elevated)] border border-white/[0.1] shadow-2xl py-1.5 z-50 text-xs">
              <button
                onClick={() => {
                  setMenuOpen(false);
                  playNextInQueue(track);
                  showToast("Se reproducirá a continuación");
                }}
                className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2.5"
              >
                <Radio className="w-3.5 h-3.5 text-zinc-400" />
                Reproducir a continuación
              </button>
              <button
                onClick={() => {
                  setMenuOpen(false);
                  addToQueue(track);
                  showToast(`Añadida a la cola: ${track.title}`);
                }}
                className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2.5"
              >
                <ListPlus className="w-3.5 h-3.5 text-zinc-400" />
                Añadir a la cola
              </button>
              {isDownloaded ? (
                <button
                  onClick={() => {
                    setMenuOpen(false);
                    void deleteTrack(track.id);
                  }}
                  className="w-full px-3 py-2 text-left text-red-300 hover:bg-white/[0.07] flex items-center gap-2.5"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  Eliminar descarga
                </button>
              ) : (
                <button
                  onClick={() => {
                    setMenuOpen(false);
                    void downloadTrack(track);
                  }}
                  className="w-full px-3 py-2 text-left text-emerald-300 hover:bg-white/[0.07] flex items-center gap-2.5"
                >
                  <ArrowDownToLine className="w-3.5 h-3.5" />
                  Descargar sin conexión
                </button>
              )}
              {track.artists.find((a) => a.id) && (
                <button
                  onClick={() => {
                    const art = track.artists.find((a) => a.id)!;
                    setMenuOpen(false);
                    navigate({ name: "artist", id: art.id!, label: art.name });
                  }}
                  className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2.5"
                >
                  <User className="w-3.5 h-3.5 text-zinc-400" />
                  Ir al artista
                </button>
              )}
              {track.album?.id && (
                <button
                  onClick={() => {
                    setMenuOpen(false);
                    navigate({
                      name: "album",
                      id: track.album!.id!,
                      title: track.album!.name,
                    });
                  }}
                  className="w-full px-3 py-2 text-left text-zinc-200 hover:bg-white/[0.07] flex items-center gap-2.5"
                >
                  <Disc className="w-3.5 h-3.5 text-zinc-400" />
                  Ir al álbum
                </button>
              )}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
