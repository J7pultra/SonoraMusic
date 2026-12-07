import { useEffect, useState } from "react";
import { Play, Radio, Shuffle } from "lucide-react";
import { MediaCard } from "../components/MediaCard";
import { MotionStaggerItem } from "../components/MotionStagger";
import { TrackRow } from "../components/TrackRow";
import { api } from "../lib/tauri";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import type { ArtistProfile } from "../types/music";

export function ArtistView({ id, label }: { id: string; label?: string }) {
  const [artist, setArtist] = useState<ArtistProfile | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const { playTrack } = usePlayerStore();
  const { navigate } = useUiStore();

  useEffect(() => {
    let active = true;
    setLoading(true);
    setError(null);
    void api
      .getArtist(id)
      .then((data) => {
        if (active) setArtist(data);
      })
      .catch((e) => {
        if (active) setError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [id]);

  if (loading) {
    return (
      <div className="p-8 space-y-6">
        <div className="h-64 rounded-2xl bg-white/[0.05] animate-pulse" />
        <div className="space-y-2">
          {Array.from({ length: 5 }).map((_, i) => (
            <div key={i} className="h-12 rounded-xl bg-white/[0.04] animate-pulse" />
          ))}
        </div>
      </div>
    );
  }

  if (error || !artist) {
    return (
      <div className="p-8 text-sm text-red-300">
        Error cargando el perfil del artista: {error ?? "Desconocido"}
      </div>
    );
  }

  const playTopSongs = (shuffled = false) => {
    if (artist.topSongs.length === 0) return;
    const list = shuffled
      ? [...artist.topSongs].sort(() => Math.random() - 0.5)
      : artist.topSongs;
    void playTrack(list[0], list, 0, artist.radioPlaylistId);
  };

  return (
    <div className="pb-14">
      <div className="relative h-72 w-full overflow-hidden bg-zinc-900">
        {artist.thumbnailUrl && (
          <img
            src={artist.thumbnailUrl}
            alt={artist.name}
            className="w-full h-full object-cover object-center opacity-55"
          />
        )}
        <div className="absolute inset-0 bg-gradient-to-t from-[var(--bg-base)] via-[var(--bg-base)]/45 to-transparent" />
        <div className="absolute inset-x-0 bottom-0 px-8 pb-6 space-y-3">
          {artist.subscribers && (
            <div className="text-xs font-medium text-zinc-300">
              {artist.subscribers}
            </div>
          )}
          <h1 className="text-4xl lg:text-5xl font-bold tracking-tight text-white">
            {artist.name || label}
          </h1>
          <div className="flex items-center gap-3 pt-1">
            <button
              onClick={() => playTopSongs(false)}
              disabled={artist.topSongs.length === 0}
              className="h-10 px-6 rounded-xl bg-[var(--accent)] hover:brightness-110 text-white font-semibold text-sm flex items-center gap-2 shadow-lg shadow-[var(--accent)]/25 transition-all disabled:opacity-40"
            >
              <Play className="w-4 h-4 fill-white" />
              Reproducir
            </button>
            <button
              onClick={() => playTopSongs(true)}
              disabled={artist.topSongs.length === 0}
              className="h-10 px-5 rounded-xl bg-white/[0.12] hover:bg-white/[0.18] border border-white/[0.1] text-white font-medium text-sm flex items-center gap-2 transition-colors disabled:opacity-40"
            >
              <Shuffle className="w-4 h-4" />
              Aleatorio
            </button>
            {artist.radioPlaylistId && (
              <button
                onClick={() =>
                  void playTrack(
                    artist.topSongs[0],
                    undefined,
                    0,
                    artist.radioPlaylistId,
                  )
                }
                disabled={artist.topSongs.length === 0}
                className="h-10 px-5 rounded-xl bg-white/[0.08] hover:bg-white/[0.14] border border-white/[0.08] text-zinc-200 font-medium text-sm flex items-center gap-2 transition-colors disabled:opacity-40"
              >
                <Radio className="w-4 h-4" />
                Estación
              </button>
            )}
          </div>
        </div>
      </div>

      <div className="px-8 pt-6 space-y-8">
        {artist.topSongs.length > 0 && (
          <section className="space-y-3">
            <div className="flex items-center justify-between border-b border-white/[0.06] pb-2">
              <h2 className="text-lg font-bold text-white">Top Canciones</h2>
              {artist.songsBrowseId && (
                <button
                  onClick={() =>
                    navigate({
                      name: "playlist",
                      id: artist.songsBrowseId!,
                      title: `Canciones de ${artist.name}`,
                    })
                  }
                  className="text-xs font-semibold text-[var(--accent-text)] hover:underline"
                >
                  Ver todas
                </button>
              )}
            </div>
            <div className="space-y-0.5">
              {artist.topSongs.map((track, idx) => (
                <MotionStaggerItem key={`${track.id}-${idx}`} index={idx}>
                  <TrackRow
                    track={track}
                    index={idx}
                    list={artist.topSongs}
                    playlistId={artist.radioPlaylistId}
                  />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        )}

        {artist.albums.length > 0 && (
          <section className="space-y-3">
            <h2 className="text-lg font-bold text-white border-b border-white/[0.06] pb-2">
              Álbumes
            </h2>
            <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
              {artist.albums.map((item, idx) => (
                <MotionStaggerItem key={`${item.id}-${idx}`} index={idx}>
                  <MediaCard item={item} />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        )}

        {artist.singles.length > 0 && (
          <section className="space-y-3">
            <h2 className="text-lg font-bold text-white border-b border-white/[0.06] pb-2">
              Sencillos y EPs
            </h2>
            <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
              {artist.singles.map((item, idx) => (
                <MotionStaggerItem key={`${item.id}-${idx}`} index={idx}>
                  <MediaCard item={item} />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        )}

        {artist.relatedArtists.length > 0 && (
          <section className="space-y-3">
            <h2 className="text-lg font-bold text-white border-b border-white/[0.06] pb-2">
              Artistas similares
            </h2>
            <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
              {artist.relatedArtists.map((item, idx) => (
                <MotionStaggerItem key={`${item.id}-${idx}`} index={idx}>
                  <MediaCard item={item} />
                </MotionStaggerItem>
              ))}
            </div>
          </section>
        )}

        {artist.description && (
          <section className="max-w-3xl space-y-2 pt-2">
            <h2 className="text-lg font-bold text-white">Acerca de</h2>
            <p className="text-xs leading-relaxed text-zinc-400">
              {artist.description}
            </p>
          </section>
        )}
      </div>
    </div>
  );
}
