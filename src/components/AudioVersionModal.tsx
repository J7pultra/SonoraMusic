import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { AudioLines, Loader2, Music2, X } from "lucide-react";
import { api } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useUiStore } from "../store/useUiStore";
import { formatTime, normalizeProviderKind, type AudioVersionCandidate } from "../types/music";

export function AudioVersionModal() {
  const track = useUiStore((s) => s.audioVersionModal);
  const closeAudioVersionModal = useUiStore((s) => s.closeAudioVersionModal);
  const showToast = useUiStore((s) => s.showToast);

  const activeProvider = useLibraryStore((s) => s.activeProvider);
  const playTrack = usePlayerStore((s) => s.playTrack);
  const queue = usePlayerStore((s) => s.queue);
  const currentIndex = usePlayerStore((s) => s.currentIndex);

  const [candidates, setCandidates] = useState<AudioVersionCandidate[]>([]);
  const [loading, setLoading] = useState(false);
  const [applying, setApplying] = useState(false);

  useEffect(() => {
    if (!track) return;
    let active = true;
    setLoading(true);
    setCandidates([]);
    const prov = track.provider
      ? normalizeProviderKind(track.provider)
      : activeProvider;

    void api
      .getAudioCandidates(track.id, prov)
      .then((res) => {
        if (active) setCandidates(res);
      })
      .catch(() => {
        if (active) setCandidates([]);
      })
      .finally(() => {
        if (active) setLoading(false);
      });

    return () => {
      active = false;
    };
  }, [track, activeProvider]);

  const handleSelect = async (cand: AudioVersionCandidate) => {
    if (!track || applying) return;
    setApplying(true);
    try {
      const prov = track.provider
        ? normalizeProviderKind(track.provider)
        : activeProvider;
      await api.setAudioMatchOverride(track.id, cand, prov);
      closeAudioVersionModal();
      showToast("Versión de audio actualizada");
      const sameQueue = queue.length > 0 && currentIndex !== null ? queue : [track];
      const idx = sameQueue.findIndex((t) => t.id === track.id);
      void playTrack(track, sameQueue, idx >= 0 ? idx : 0);
    } catch {
      showToast("No se pudo cambiar la versión de audio");
    } finally {
      setApplying(false);
    }
  };

  return (
    <AnimatePresence>
      {track && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.16 }}
          onClick={() => !applying && closeAudioVersionModal()}
          className="fixed inset-0 z-[125] bg-black/65 backdrop-blur-md flex items-center justify-center p-4"
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.96, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 8 }}
            transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
            onClick={(e) => e.stopPropagation()}
            className="w-full max-w-md rounded-2xl bg-[var(--bg-elevated)] border border-white/10 p-5 shadow-2xl space-y-4"
          >
            <div className="flex items-center justify-between gap-3">
              <div className="min-w-0 flex items-center gap-2.5">
                <AudioLines className="w-4 h-4 text-[var(--accent-text)] shrink-0" />
                <div className="min-w-0">
                  <div className="text-sm font-semibold text-white truncate">
                    Cambiar versión de audio
                  </div>
                  <div className="text-[11px] text-zinc-400 truncate">
                    {track.title}
                  </div>
                </div>
              </div>
              <button
                type="button"
                disabled={applying}
                onClick={closeAudioVersionModal}
                className="p-1 rounded-lg text-zinc-400 hover:text-white hover:bg-white/[0.08] transition-colors shrink-0"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            {loading ? (
              <div className="py-10 flex items-center justify-center gap-2 text-xs text-zinc-400">
                <Loader2 className="w-4 h-4 animate-spin text-[var(--accent-text)]" />
                <span>Buscando versiones...</span>
              </div>
            ) : candidates.length === 0 ? (
              <div className="py-8 text-center text-xs text-zinc-400">
                No se encontraron versiones alternativas para esta canción.
              </div>
            ) : (
              <div className="space-y-1.5 max-h-72 overflow-y-auto sonora-scroll pr-0.5">
                {candidates.map((cand) => (
                  <button
                    key={`${cand.source}:${cand.resolvedId}`}
                    type="button"
                    disabled={applying}
                    onClick={() => void handleSelect(cand)}
                    className="w-full flex items-center gap-3 p-2 rounded-xl bg-white/[0.03] hover:bg-white/[0.09] border border-white/[0.06] text-left transition-colors disabled:opacity-50"
                  >
                    {cand.thumbnailUrl ? (
                      <img
                        src={cand.thumbnailUrl}
                        alt={cand.title}
                        className="w-10 h-10 rounded-lg object-cover bg-zinc-800 shrink-0"
                      />
                    ) : (
                      <div className="w-10 h-10 rounded-lg bg-white/[0.06] flex items-center justify-center shrink-0">
                        <Music2 className="w-4 h-4 text-zinc-400" />
                      </div>
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="text-xs font-medium text-white truncate">
                        {cand.title}
                      </div>
                      <div className="text-[11px] text-zinc-400 truncate">
                        {cand.artist || "Artista"}
                      </div>
                    </div>
                    {cand.durationSecs != null && cand.durationSecs > 0 && (
                      <span className="text-[11px] text-zinc-400 tabular-nums shrink-0">
                        {formatTime(cand.durationSecs)}
                      </span>
                    )}
                  </button>
                ))}
              </div>
            )}
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
