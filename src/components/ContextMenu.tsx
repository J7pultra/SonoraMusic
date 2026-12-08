import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import {
  ArrowDownToLine,
  AudioLines,
  ChevronRight,
  Disc,
  Heart,
  Link2,
  ListMusic,
  ListPlus,
  Play,
  Plus,
  Radio,
  Shuffle,
  ThumbsDown,
  Trash2,
  User,
} from "lucide-react";
import { api } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { useOfflineStore } from "../store/useOfflineStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import {
  mediaItemToTrack,
  normalizeProviderKind,
  type MediaItem,
  type ProviderKind,
  type Track,
} from "../types/music";

function providerDisplayName(p: ProviderKind): string {
  if (p === "spotify") return "Spotify";
  if (p === "apple") return "Apple Music";
  if (p === "soundcloud") return "SoundCloud";
  return "YouTube Music";
}

function buildShareUrl(
  provider: ProviderKind,
  kind: "track" | "artist" | "album" | "playlist",
  id: string,
): string {
  if (provider === "spotify") {
    const clean = id.replace(/^spotify:(track|artist|album|playlist):/, "");
    return `https://open.spotify.com/${kind}/${clean}`;
  }
  if (provider === "apple") {
    return `https://music.apple.com/${kind === "track" ? "song" : kind}/${id}`;
  }
  if (provider === "soundcloud") {
    return `https://soundcloud.com/${kind === "artist" ? "users" : kind === "playlist" ? "playlists" : "tracks"}/${id}`;
  }
  if (kind === "track") return `https://music.youtube.com/watch?v=${id}`;
  if (kind === "artist") return `https://music.youtube.com/channel/${id}`;
  if (kind === "album") return `https://music.youtube.com/browse/${id}`;
  return `https://music.youtube.com/playlist?list=${id.replace(/^VL/, "")}`;
}

function MenuRow({
  icon,
  label,
  tone = "default",
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  tone?: "default" | "danger" | "accent" | "success";
  onClick: () => void;
}) {
  const colorClass =
    tone === "danger"
      ? "text-red-300 hover:bg-red-500/15"
      : tone === "accent"
      ? "text-[var(--accent-text)] hover:bg-white/[0.08]"
      : tone === "success"
      ? "text-emerald-300 hover:bg-emerald-500/15"
      : "text-zinc-200 hover:bg-white/[0.08]";

  return (
    <button
      type="button"
      onClick={onClick}
      className={`w-full px-3 py-2 text-left text-xs flex items-center gap-2.5 rounded-lg transition-colors ${colorClass}`}
    >
      <span className="shrink-0 opacity-85">{icon}</span>
      <span className="truncate font-medium">{label}</span>
    </button>
  );
}

export function ContextMenu() {
  const contextMenu = useUiStore((s) => s.contextMenu);
  const closeContextMenu = useUiStore((s) => s.closeContextMenu);
  const navigate = useUiStore((s) => s.navigate);
  const showToast = useUiStore((s) => s.showToast);
  const openCreatePlaylistModal = useUiStore((s) => s.openCreatePlaylistModal);
  const openAudioVersionModal = useUiStore((s) => s.openAudioVersionModal);

  const playTrack = usePlayerStore((s) => s.playTrack);
  const playNextInQueue = usePlayerStore((s) => s.playNextInQueue);
  const addToQueue = usePlayerStore((s) => s.addToQueue);
  const shuffle = usePlayerStore((s) => s.shuffle);
  const toggleShuffle = usePlayerStore((s) => s.toggleShuffle);

  const activeProvider = useLibraryStore((s) => s.activeProvider);
  const library = useLibraryStore((s) => s.library);
  const isPlaylistEditable = useLibraryStore((s) => s.isPlaylistEditable);
  const addTracksToPlaylist = useLibraryStore((s) => s.addTracksToPlaylist);
  const removeTracksFromPlaylist = useLibraryStore((s) => s.removeTracksFromPlaylist);
  const isTrackLiked = useLibraryStore((s) => s.isTrackLiked);
  const toggleLike = useLibraryStore((s) => s.toggleLike);
  const removeTrackFromHome = useLibraryStore((s) => s.removeTrackFromHome);
  const markTasteSignal = useLibraryStore((s) => s.markTasteSignal);

  const downloadedIds = useOfflineStore((s) => s.downloadedIds);
  const downloadTrack = useOfflineStore((s) => s.downloadTrack);
  const deleteTrack = useOfflineStore((s) => s.deleteTrack);
  const downloadPlaylist = useOfflineStore((s) => s.downloadPlaylist);

  const menuRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number }>({ left: 0, top: 0 });
  const [playlistSubOpen, setPlaylistSubOpen] = useState(false);

  useEffect(() => {
    setPlaylistSubOpen(false);
  }, [contextMenu]);

  useLayoutEffect(() => {
    if (!contextMenu) return;
    const pad = 10;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const rect = menuRef.current?.getBoundingClientRect();
    const mw = rect?.width ?? 232;
    const mh = rect?.height ?? 290;

    let left = contextMenu.x;
    let top = contextMenu.y;
    if (left + mw + pad > vw) {
      left = Math.max(pad, vw - mw - pad);
    }
    if (top + mh + pad > vh) {
      top = Math.max(pad, vh - mh - pad);
    }
    setPos({ left, top });
  }, [contextMenu]);

  useEffect(() => {
    if (!contextMenu) return;

    const handlePointerDown = (e: PointerEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        closeContextMenu();
      }
    };
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        closeContextMenu();
      }
    };
    const handleScroll = () => closeContextMenu();
    const handleBlur = () => closeContextMenu();

    window.addEventListener("pointerdown", handlePointerDown, true);
    window.addEventListener("keydown", handleKey, true);
    window.addEventListener("scroll", handleScroll, true);
    window.addEventListener("blur", handleBlur);
    return () => {
      window.removeEventListener("pointerdown", handlePointerDown, true);
      window.removeEventListener("keydown", handleKey, true);
      window.removeEventListener("scroll", handleScroll, true);
      window.removeEventListener("blur", handleBlur);
    };
  }, [contextMenu, closeContextMenu]);

  const copyText = async (text: string, feedback: string) => {
    closeContextMenu();
    try {
      await navigator.clipboard.writeText(text);
      showToast(feedback);
    } catch {
      showToast("No se pudo copiar el enlace");
    }
  };

  const renderTrackOptions = (
    track: Track,
    list?: Track[],
    index?: number,
    playlistId?: string | null,
  ) => {
    const liked = isTrackLiked(track);
    const isDownloaded = downloadedIds.has(track.id);
    const firstArtistWithId = track.artists.find((a) => Boolean(a.id));
    const trackProv = track.provider ? normalizeProviderKind(track.provider) : activeProvider;
    const canEditSpotifyPlaylists = activeProvider === "spotify" && trackProv === "spotify";
    const editableIds = new Set(library?.editablePlaylistIds ?? []);
    const editablePlaylists = canEditSpotifyPlaylists
      ? (library?.playlists ?? []).filter((p) => {
          const pid = p.playlistId ?? p.browseId ?? p.id;
          return editableIds.has(pid) || editableIds.has(p.id);
        })
      : [];
    const canRemoveFromCurrentPlaylist =
      canEditSpotifyPlaylists && Boolean(playlistId) && isPlaylistEditable(playlistId);

    return (
      <>
        <MenuRow
          icon={<Play className="w-3.5 h-3.5 fill-current" />}
          label="Reproducir ahora"
          onClick={() => {
            closeContextMenu();
            void playTrack(track, list, index, playlistId);
          }}
        />
        <MenuRow
          icon={<Radio className="w-3.5 h-3.5" />}
          label="Reproducir a continuación"
          onClick={() => {
            closeContextMenu();
            playNextInQueue(track);
            showToast("Se reproducirá a continuación");
          }}
        />
        <MenuRow
          icon={<ListPlus className="w-3.5 h-3.5" />}
          label="Añadir a la cola"
          onClick={() => {
            closeContextMenu();
            addToQueue(track);
            showToast(`Añadida a la cola: ${track.title}`);
          }}
        />

        {canEditSpotifyPlaylists && (
          <div className="relative">
            <button
              type="button"
              onClick={() => setPlaylistSubOpen((v) => !v)}
              className="w-full px-3 py-2 text-left text-xs flex items-center justify-between gap-2 rounded-lg text-zinc-200 hover:bg-white/[0.08] transition-colors"
            >
              <span className="flex items-center gap-2.5 truncate">
                <ListMusic className="w-3.5 h-3.5 shrink-0 opacity-85" />
                <span className="truncate font-medium">Agregar a playlist</span>
              </span>
              <ChevronRight
                className={`w-3.5 h-3.5 opacity-60 transition-transform ${
                  playlistSubOpen ? "rotate-90" : ""
                }`}
              />
            </button>

            {playlistSubOpen && (
              <div className="mt-1 ml-2 pl-2 border-l border-white/[0.08] max-h-44 overflow-y-auto sonora-scroll space-y-0.5">
                <MenuRow
                  icon={<Plus className="w-3.5 h-3.5" />}
                  label="Nueva playlist"
                  tone="accent"
                  onClick={() => openCreatePlaylistModal(track)}
                />
                {editablePlaylists.map((pl) => {
                  const pid = pl.playlistId ?? pl.browseId ?? pl.id;
                  return (
                    <MenuRow
                      key={pid}
                      icon={<ListMusic className="w-3.5 h-3.5" />}
                      label={pl.title}
                      onClick={() => {
                        closeContextMenu();
                        void addTracksToPlaylist(pid, [track], pl.title).catch(() => {
                          showToast("No se pudo agregar a la playlist");
                        });
                      }}
                    />
                  );
                })}
              </div>
            )}
          </div>
        )}

        {canRemoveFromCurrentPlaylist && playlistId && (
          <MenuRow
            icon={<Trash2 className="w-3.5 h-3.5" />}
            label="Quitar de esta playlist"
            tone="danger"
            onClick={() => {
              closeContextMenu();
              void removeTracksFromPlaylist(playlistId, [track.id]);
            }}
          />
        )}

        <div className="my-1 border-t border-white/[0.08]" />

        <MenuRow
          icon={<Heart className={`w-3.5 h-3.5 ${liked ? "fill-[var(--accent-text)]" : ""}`} />}
          label={liked ? "Quitar de Favoritas" : "Añadir a Favoritas"}
          tone={liked ? "accent" : "default"}
          onClick={() => {
            closeContextMenu();
            void toggleLike(track);
          }}
        />
        <MenuRow
          icon={<ThumbsDown className="w-3.5 h-3.5" />}
          label="Mostrar menos como esto"
          onClick={() => {
            closeContextMenu();
            removeTrackFromHome(track.id);
            void api.tasteRecordSignal({
              kind: "not_interested",
              trackId: track.id,
              title: track.title,
              artistId: track.artists[0]?.id ?? null,
              artistName: track.artists.map((a) => a.name).join(", ") || "Artista",
              thumbnailUrl: track.thumbnailUrl,
              durationSeconds: track.durationSeconds,
              provider: track.provider ?? null,
            });
            markTasteSignal(true);
            showToast("Anotado, mostraremos menos canciones así");
          }}
        />
        {isDownloaded ? (
          <MenuRow
            icon={<Trash2 className="w-3.5 h-3.5" />}
            label="Eliminar descarga"
            tone="danger"
            onClick={() => {
              closeContextMenu();
              void deleteTrack(track.id);
            }}
          />
        ) : (
          <MenuRow
            icon={<ArrowDownToLine className="w-3.5 h-3.5" />}
            label="Descargar sin conexión"
            tone="success"
            onClick={() => {
              closeContextMenu();
              void downloadTrack(track);
            }}
          />
        )}

        <div className="my-1 border-t border-white/[0.08]" />

        {trackProv !== "youtube" && (
          <MenuRow
            icon={<AudioLines className="w-3.5 h-3.5" />}
            label="Cambiar versión de audio"
            onClick={() => openAudioVersionModal(track)}
          />
        )}

        {firstArtistWithId && (
          <MenuRow
            icon={<User className="w-3.5 h-3.5" />}
            label="Ir al artista"
            onClick={() => {
              closeContextMenu();
              navigate({
                name: "artist",
                id: firstArtistWithId.id!,
                label: firstArtistWithId.name,
              });
            }}
          />
        )}
        {track.album?.id && (
          <MenuRow
            icon={<Disc className="w-3.5 h-3.5" />}
            label="Ir al álbum"
            onClick={() => {
              closeContextMenu();
              navigate({
                name: "album",
                id: track.album!.id!,
                title: track.album!.name,
              });
            }}
          />
        )}
        <MenuRow
          icon={<Link2 className="w-3.5 h-3.5" />}
          label={`Copiar enlace de ${providerDisplayName(
            track.provider ? normalizeProviderKind(track.provider) : activeProvider,
          )}`}
          onClick={() => {
            const prov = track.provider
              ? normalizeProviderKind(track.provider)
              : activeProvider;
            void copyText(
              buildShareUrl(prov, "track", track.id),
              "Enlace de canción copiado",
            );
          }}
        />
      </>
    );
  };

  const resolveMediaTracks = async (item: MediaItem) => {
    if (item.itemType === "album" && item.browseId) {
      const album = await api.getAlbum(item.browseId);
      return {
        id: item.browseId,
        title: album.title || item.title,
        subtitle: album.artists.map((a) => a.name).join(", ") || item.subtitle,
        thumbnailUrl: album.thumbnailUrl || item.thumbnailUrl,
        tracks: album.tracks,
        playlistId: album.audioPlaylistId,
      };
    }
    const pid = item.browseId ?? item.playlistId ?? item.id;
    const pl = await api.getPlaylist(pid);
    return {
      id: pid,
      title: pl.title || item.title,
      subtitle: pl.author || item.subtitle,
      thumbnailUrl: pl.thumbnailUrl || item.thumbnailUrl,
      tracks: pl.tracks,
      playlistId: pid,
    };
  };

  const renderMediaOptions = (item: MediaItem) => {
    if (item.itemType === "track") {
      const tr = mediaItemToTrack(item);
      if (tr) return renderTrackOptions(tr);
    }

    if (item.itemType === "artist" && item.browseId) {
      return (
        <>
          <MenuRow
            icon={<User className="w-3.5 h-3.5" />}
            label="Ir al artista"
            onClick={() => {
              closeContextMenu();
              navigate({ name: "artist", id: item.browseId!, label: item.title });
            }}
          />
          <MenuRow
            icon={<Play className="w-3.5 h-3.5 fill-current" />}
            label="Reproducir radio / top canciones"
            onClick={async () => {
              closeContextMenu();
              try {
                const artist = await api.getArtist(item.browseId!);
                if (artist.topSongs[0]) {
                  void playTrack(
                    artist.topSongs[0],
                    artist.topSongs,
                    0,
                    artist.radioPlaylistId,
                  );
                }
              } catch {
                showToast("No se pudo iniciar la reproducción");
              }
            }}
          />
          <MenuRow
            icon={<Link2 className="w-3.5 h-3.5" />}
            label={`Copiar enlace de ${providerDisplayName(activeProvider)}`}
            onClick={() =>
              void copyText(
                buildShareUrl(activeProvider, "artist", item.browseId ?? item.id),
                "Enlace del artista copiado",
              )
            }
          />
        </>
      );
    }

    return (
      <>
        <MenuRow
          icon={<Play className="w-3.5 h-3.5 fill-current" />}
          label="Reproducir"
          onClick={async () => {
            closeContextMenu();
            try {
              const data = await resolveMediaTracks(item);
              if (data.tracks[0]) {
                void playTrack(data.tracks[0], data.tracks, 0, data.playlistId);
              } else {
                showToast("No se encontraron canciones");
              }
            } catch {
              showToast("No se pudo iniciar la reproducción");
            }
          }}
        />
        <MenuRow
          icon={<Shuffle className="w-3.5 h-3.5" />}
          label="Reproducir en aleatorio"
          onClick={async () => {
            closeContextMenu();
            try {
              const data = await resolveMediaTracks(item);
              if (data.tracks.length > 0) {
                if (!shuffle) {
                  toggleShuffle();
                }
                const randIdx = Math.floor(Math.random() * data.tracks.length);
                void playTrack(data.tracks[randIdx], data.tracks, randIdx, data.playlistId);
              } else {
                showToast("No se encontraron canciones");
              }
            } catch {
              showToast("No se pudo iniciar la reproducción aleatoria");
            }
          }}
        />
        <MenuRow
          icon={<ArrowDownToLine className="w-3.5 h-3.5" />}
          label="Descargar todo sin conexión"
          tone="success"
          onClick={async () => {
            closeContextMenu();
            try {
              const data = await resolveMediaTracks(item);
              if (data.tracks.length === 0) {
                showToast("La lista no tiene canciones para descargar");
                return;
              }
              await downloadPlaylist(
                {
                  id: data.id,
                  title: data.title,
                  subtitle: data.subtitle,
                  thumbnailUrl: data.thumbnailUrl,
                },
                data.tracks,
              );
            } catch {
              showToast("No se pudo iniciar la descarga");
            }
          }}
        />
        <div className="my-1 border-t border-white/[0.08]" />
        <MenuRow
          icon={<Link2 className="w-3.5 h-3.5" />}
          label={`Copiar enlace de ${providerDisplayName(activeProvider)}`}
          onClick={() => {
            const listId = item.playlistId ?? item.browseId ?? item.id;
            const url =
              item.itemType === "album"
                ? buildShareUrl(activeProvider, "album", item.browseId ?? item.id)
                : buildShareUrl(activeProvider, "playlist", listId);
            void copyText(url, "Enlace copiado");
          }}
        />
      </>
    );
  };

  return (
    <AnimatePresence>
      {contextMenu && (
        <motion.div
          key={`${contextMenu.kind}-${contextMenu.x}-${contextMenu.y}`}
          ref={menuRef}
          initial={{ scale: 0.95, opacity: 0, y: -4 }}
          animate={{ scale: 1, opacity: 1, y: 0 }}
          exit={{ scale: 0.95, opacity: 0, y: -4 }}
          transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
          style={{ left: pos.left, top: pos.top }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
          }}
          className="fixed z-[100] w-[232px] p-1.5 rounded-xl bg-[var(--bg-elevated)] border border-white/10 shadow-[0_18px_48px_rgba(0,0,0,0.72)] origin-top-left"
        >
          {contextMenu.kind === "track"
            ? renderTrackOptions(
                contextMenu.track,
                contextMenu.list,
                contextMenu.index,
                contextMenu.playlistId,
              )
            : renderMediaOptions(contextMenu.item)}
        </motion.div>
      )}
    </AnimatePresence>
  );
}
