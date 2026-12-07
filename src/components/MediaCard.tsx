import { Play } from "lucide-react";
import { TrackCover } from "./TrackCover";
import { api } from "../lib/tauri";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import { mediaItemToTrack, type MediaItem } from "../types/music";

interface MediaCardProps {
  item: MediaItem;
  compact?: boolean;
}

export function MediaCard({ item, compact = false }: MediaCardProps) {
  const { navigate, showToast, openMediaContextMenu } = useUiStore();
  const { playTrack } = usePlayerStore();
  const isArtist = item.itemType === "artist";

  const handleOpen = () => {
    if (item.itemType === "track") {
      const tr = mediaItemToTrack(item);
      if (tr) void playTrack(tr);
      return;
    }
    if (item.itemType === "artist" && item.browseId) {
      navigate({ name: "artist", id: item.browseId, label: item.title });
      return;
    }
    if (item.itemType === "album" && item.browseId) {
      navigate({ name: "album", id: item.browseId, title: item.title });
      return;
    }
    const targetId = item.browseId ?? item.playlistId ?? item.id;
    navigate({ name: "playlist", id: targetId, title: item.title });
  };

  const handleQuickPlay = async (e: React.MouseEvent) => {
    e.stopPropagation();
    if (item.itemType === "track") {
      const tr = mediaItemToTrack(item);
      if (tr) void playTrack(tr);
      return;
    }
    try {
      if (item.itemType === "album" && item.browseId) {
        const album = await api.getAlbum(item.browseId);
        if (album.tracks[0]) {
          void playTrack(album.tracks[0], album.tracks, 0, album.audioPlaylistId);
        }
        return;
      }
      if (item.itemType === "artist" && item.browseId) {
        const artist = await api.getArtist(item.browseId);
        if (artist.topSongs[0]) {
          void playTrack(artist.topSongs[0], artist.topSongs, 0, artist.radioPlaylistId);
        }
        return;
      }
      const pid = item.browseId ?? item.playlistId;
      if (pid) {
        const pl = await api.getPlaylist(pid);
        if (pl.tracks[0]) {
          void playTrack(pl.tracks[0], pl.tracks, 0, pid);
        }
      }
    } catch {
      showToast("No se pudo iniciar la reproducción");
    }
  };

  if (compact) {
    return (
      <div
        onClick={handleOpen}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          openMediaContextMenu(e.clientX, e.clientY, item);
        }}
        className="group flex items-center gap-3 p-2 rounded-xl bg-white/[0.04] hover:bg-white/[0.09] active:scale-[0.98] border border-white/[0.07] cursor-pointer transition-all duration-200"
      >
        <div className="relative w-12 h-12 rounded-lg overflow-hidden shrink-0 bg-zinc-800 shadow">
          <TrackCover
            src={item.thumbnailUrl}
            videoId={item.videoId}
            alt={item.title}
            className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
            iconClassName="w-4 h-4"
          />
          <button
            onClick={handleQuickPlay}
            className="absolute inset-0 bg-black/50 opacity-0 group-hover:opacity-100 flex items-center justify-center transition-opacity duration-200"
            title="Reproducir"
          >
            <Play className="w-4 h-4 text-white fill-white ml-0.5 translate-y-1 group-hover:translate-y-0 transition-transform duration-200" />
          </button>
        </div>
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-semibold text-zinc-100 truncate">
            {item.title}
          </div>
          {item.subtitle && (
            <div className="text-[11px] text-zinc-400 truncate mt-0.5">
              {item.subtitle}
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div
      onClick={handleOpen}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        openMediaContextMenu(e.clientX, e.clientY, item);
      }}
      className="group cursor-pointer flex flex-col active:scale-[0.98] transition-transform duration-150"
    >
      <div
        className={`relative mb-2.5 aspect-square w-full overflow-hidden bg-zinc-900 border border-white/[0.08] shadow-lg transition-all duration-200 group-hover:shadow-2xl ${
          isArtist ? "rounded-full" : "rounded-[14px]"
        }`}
      >
        <TrackCover
          src={item.thumbnailUrl}
          videoId={item.videoId}
          alt={item.title}
          className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-105"
          iconClassName="w-8 h-8"
        />
        <div className="absolute inset-0 bg-gradient-to-t from-black/55 via-transparent to-transparent opacity-0 group-hover:opacity-100 transition-opacity duration-200" />
        <button
          onClick={handleQuickPlay}
          className={`absolute bottom-2.5 w-9 h-9 rounded-full bg-white/20 hover:bg-[var(--accent)] border border-white/25 text-white flex items-center justify-center shadow-xl opacity-0 translate-y-2 group-hover:opacity-100 group-hover:translate-y-0 transition-all duration-200 ${
            isArtist ? "left-1/2 -translate-x-1/2" : "left-2.5"
          }`}
          title="Reproducir"
        >
          <Play className="w-4 h-4 fill-white ml-0.5" />
        </button>
      </div>
      <div className={`text-[13px] font-medium text-zinc-100 truncate ${isArtist ? "text-center" : ""}`}>
        {item.title}
      </div>
      <div className={`text-[11px] text-zinc-400 truncate mt-0.5 ${isArtist ? "text-center" : ""}`}>
        {item.subtitle || (isArtist ? "Artista" : item.itemType)}
      </div>
    </div>
  );
}
