import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { Heart, RefreshCw } from "lucide-react";
import { MediaCard } from "../components/MediaCard";
import { MotionStaggerItem } from "../components/MotionStagger";
import { TrackRow } from "../components/TrackRow";
import { useLibraryStore } from "../store/useLibraryStore";
import { useUiStore } from "../store/useUiStore";

type LibraryTab = "playlists" | "albums" | "artists" | "history";

export function LibraryView() {
  const { library, libraryLoading, authStatus, fetchLibrary, startLogin } =
    useLibraryStore();
  const { navigate } = useUiStore();
  const [tab, setTab] = useState<LibraryTab>("playlists");

  useEffect(() => {
    if (authStatus.authenticated && !library && !libraryLoading) {
      void fetchLibrary();
    }
  }, [authStatus.authenticated, library, libraryLoading, fetchLibrary]);

  if (!authStatus.authenticated) {
    return (
      <div className="h-full flex flex-col items-center justify-center p-8 text-center space-y-4">
        <div className="text-lg font-semibold text-white">
          Conecta tu cuenta para ver tu biblioteca
        </div>
        <p className="text-sm text-zinc-400 max-w-md">
          Accede a tus playlists, canciones favoritas, álbumes e historial reciente.
        </p>
        <button
          onClick={() => void startLogin()}
          className="px-5 py-2.5 rounded-xl bg-[var(--accent)] hover:brightness-110 text-white font-semibold text-sm transition-all"
        >
          Conectar con Google
        </button>
      </div>
    );
  }

  return (
    <div className="px-8 py-6 space-y-6 pb-14">
      <div className="flex items-center justify-between">
        <h1 className="text-3xl font-bold tracking-tight text-white">Biblioteca</h1>
        <button
          onClick={() => void fetchLibrary()}
          disabled={libraryLoading}
          className="p-2 rounded-xl bg-white/[0.06] hover:bg-white/[0.12] border border-white/[0.07] text-zinc-300 transition-colors"
          title="Sincronizar"
        >
          <RefreshCw className={`w-4 h-4 ${libraryLoading ? "animate-spin" : ""}`} />
        </button>
      </div>

      {/* Segmented Control */}
      <div className="inline-flex items-center gap-1 p-1 rounded-xl bg-white/[0.05] border border-white/[0.07]">
        {(
          [
            { id: "playlists", label: "Playlists" },
            { id: "albums", label: "Álbumes" },
            { id: "artists", label: "Artistas" },
            { id: "history", label: "Historial" },
          ] as const
        ).map((t) => {
          const active = tab === t.id;
          return (
            <motion.button
              key={t.id}
              whileTap={{ scale: 0.96 }}
              onClick={() => setTab(t.id)}
              className={`relative px-4 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                active ? "text-white" : "text-zinc-300 hover:text-white"
              }`}
            >
              {active && (
                <motion.div
                  layoutId="library-tab-pill"
                  transition={{ type: "spring", stiffness: 450, damping: 35 }}
                  className="absolute inset-0 rounded-lg bg-[var(--accent)] shadow pointer-events-none"
                />
              )}
              <span className="relative z-10">{t.label}</span>
            </motion.button>
          );
        })}
      </div>

      <AnimatePresence mode="wait" initial={false}>
        {libraryLoading && !library ? (
          <motion.div
            key="library-skeleton"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.16 }}
            className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5"
          >
            <div className="col-span-2 h-[180px] rounded-2xl bg-white/[0.06] animate-pulse" />
            {Array.from({ length: 8 }).map((_, i) => (
              <div key={i} className="aspect-square rounded-2xl bg-white/[0.05] animate-pulse" />
            ))}
          </motion.div>
        ) : (
          <motion.div
            key={tab}
            initial={{ opacity: 0, y: 8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
          >
            {tab === "playlists" && (
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                <div
                  onClick={() =>
                    navigate({
                      name: "playlist",
                      id: "VLLM",
                      title: "Canciones que te gustan",
                    })
                  }
                  className="col-span-2 p-5 rounded-2xl bg-gradient-to-br from-[var(--accent)]/85 via-rose-800/70 to-[#141418] border border-white/[0.12] cursor-pointer hover:brightness-110 active:scale-[0.99] transition-all flex flex-col justify-between min-h-[180px] shadow-xl"
                >
                  <div className="w-10 h-10 rounded-xl bg-white/15 flex items-center justify-center">
                    <Heart className="w-5 h-5 text-white fill-white" />
                  </div>
                  <div>
                    <div className="text-xl font-bold text-white">Favoritas</div>
                    <div className="text-xs text-rose-100/80 mt-1">
                      Tus canciones marcadas con Me gusta
                    </div>
                  </div>
                </div>

                {(library?.playlists ?? []).map((item, i) => (
                  <MotionStaggerItem key={`${item.id}-${i}`} index={i}>
                    <MediaCard item={item} />
                  </MotionStaggerItem>
                ))}
              </div>
            )}

            {tab === "albums" && (
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {(library?.likedAlbums ?? []).length === 0 ? (
                  <div className="col-span-full py-12 text-sm text-zinc-500">
                    No tienes álbumes guardados en tu biblioteca todavía.
                  </div>
                ) : (
                  (library?.likedAlbums ?? []).map((item, i) => (
                    <MotionStaggerItem key={`${item.id}-${i}`} index={i}>
                      <MediaCard item={item} />
                    </MotionStaggerItem>
                  ))
                )}
              </div>
            )}

            {tab === "artists" && (
              <div className="grid grid-cols-2 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 gap-5">
                {(library?.artists ?? []).length === 0 ? (
                  <div className="col-span-full py-12 text-sm text-zinc-500">
                    No tienes artistas guardados todavía.
                  </div>
                ) : (
                  (library?.artists ?? []).map((item, i) => (
                    <MotionStaggerItem key={`${item.id}-${i}`} index={i}>
                      <MediaCard item={item} />
                    </MotionStaggerItem>
                  ))
                )}
              </div>
            )}

            {tab === "history" && (
              <div className="space-y-0.5">
                {(library?.history ?? []).length === 0 ? (
                  <div className="py-12 text-sm text-zinc-500">
                    Tu historial de reproducción está vacío.
                  </div>
                ) : (
                  (library?.history ?? []).map((track, idx) => (
                    <MotionStaggerItem key={`${track.id}-${idx}`} index={idx}>
                      <TrackRow
                        track={track}
                        index={idx}
                        list={library?.history ?? []}
                      />
                    </MotionStaggerItem>
                  ))
                )}
              </div>
            )}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
