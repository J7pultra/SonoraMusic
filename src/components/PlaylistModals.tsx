import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { ListPlus, Pencil, X } from "lucide-react";
import { useLibraryStore } from "../store/useLibraryStore";
import { useUiStore } from "../store/useUiStore";

export function PlaylistModals() {
  const createPlaylistModal = useUiStore((s) => s.createPlaylistModal);
  const closeCreatePlaylistModal = useUiStore((s) => s.closeCreatePlaylistModal);
  const editPlaylistModal = useUiStore((s) => s.editPlaylistModal);
  const closeEditPlaylistModal = useUiStore((s) => s.closeEditPlaylistModal);
  const navigate = useUiStore((s) => s.navigate);
  const showToast = useUiStore((s) => s.showToast);

  const createPlaylist = useLibraryStore((s) => s.createPlaylist);
  const addTracksToPlaylist = useLibraryStore((s) => s.addTracksToPlaylist);
  const updatePlaylistDetails = useLibraryStore((s) => s.updatePlaylistDetails);

  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [isPublic, setIsPublic] = useState(false);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (createPlaylistModal) {
      setName("");
      setDescription("");
      setIsPublic(false);
      setSubmitting(false);
    }
  }, [createPlaylistModal]);

  useEffect(() => {
    if (editPlaylistModal) {
      setName(editPlaylistModal.name);
      setDescription(editPlaylistModal.description);
      setSubmitting(false);
    }
  }, [editPlaylistModal]);

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    try {
      const pending = createPlaylistModal?.pendingTrack ?? null;
      const created = await createPlaylist(trimmed, description.trim(), isPublic);
      closeCreatePlaylistModal();
      if (pending) {
        await addTracksToPlaylist(created.id, [pending], created.title);
      } else {
        navigate({ name: "playlist", id: created.id, title: created.title });
      }
    } catch {
      showToast("No se pudo crear la playlist");
    } finally {
      setSubmitting(false);
    }
  };

  const handleEdit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!editPlaylistModal) return;
    const trimmed = name.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    try {
      await updatePlaylistDetails(
        editPlaylistModal.playlistId,
        trimmed,
        description.trim(),
      );
      closeEditPlaylistModal();
    } catch {
      showToast("No se pudieron guardar los cambios");
    } finally {
      setSubmitting(false);
    }
  };

  const isOpen = Boolean(createPlaylistModal || editPlaylistModal);

  return (
    <AnimatePresence>
      {isOpen && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.16 }}
          onClick={() => {
            if (!submitting) {
              closeCreatePlaylistModal();
              closeEditPlaylistModal();
            }
          }}
          className="fixed inset-0 z-[120] bg-black/65 backdrop-blur-md flex items-center justify-center p-4"
        >
          <motion.form
            onSubmit={createPlaylistModal ? handleCreate : handleEdit}
            initial={{ opacity: 0, scale: 0.96, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 8 }}
            transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
            onClick={(e) => e.stopPropagation()}
            className="w-full max-w-sm rounded-2xl bg-[var(--bg-elevated)] border border-white/10 p-5 shadow-2xl space-y-4"
          >
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-2.5 text-sm font-semibold text-white">
                {createPlaylistModal ? (
                  <>
                    <ListPlus className="w-4 h-4 text-[var(--accent-text)]" />
                    <span>Nueva playlist</span>
                  </>
                ) : (
                  <>
                    <Pencil className="w-4 h-4 text-[var(--accent-text)]" />
                    <span>Editar detalles</span>
                  </>
                )}
              </div>
              <button
                type="button"
                disabled={submitting}
                onClick={() => {
                  closeCreatePlaylistModal();
                  closeEditPlaylistModal();
                }}
                className="p-1 rounded-lg text-zinc-400 hover:text-white hover:bg-white/[0.08] transition-colors"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="space-y-3">
              <input
                autoFocus
                type="text"
                maxLength={100}
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="Nombre de la playlist"
                className="w-full h-10 px-3 rounded-xl bg-white/[0.06] border border-white/[0.1] text-sm text-white placeholder:text-zinc-500 focus:outline-none focus:border-[var(--accent)]"
              />
              <textarea
                rows={2}
                maxLength={250}
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder="Descripción opcional"
                className="w-full px-3 py-2 rounded-xl bg-white/[0.06] border border-white/[0.1] text-xs text-zinc-200 placeholder:text-zinc-500 resize-none focus:outline-none focus:border-[var(--accent)]"
              />
              {createPlaylistModal && (
                <label className="flex items-center justify-between text-xs text-zinc-300 cursor-pointer select-none px-1">
                  <span>Hacer playlist pública</span>
                  <input
                    type="checkbox"
                    checked={isPublic}
                    onChange={(e) => setIsPublic(e.target.checked)}
                    className="accent-[var(--accent)] w-4 h-4"
                  />
                </label>
              )}
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                disabled={submitting}
                onClick={() => {
                  closeCreatePlaylistModal();
                  closeEditPlaylistModal();
                }}
                className="h-9 px-4 rounded-xl bg-white/[0.06] hover:bg-white/[0.12] text-xs font-medium text-zinc-200 transition-colors"
              >
                Cancelar
              </button>
              <button
                type="submit"
                disabled={!name.trim() || submitting}
                className="h-9 px-4 rounded-xl bg-[var(--accent)] hover:brightness-110 disabled:opacity-40 text-xs font-semibold text-white transition-all"
              >
                {submitting
                  ? "Guardando..."
                  : createPlaylistModal
                    ? "Crear"
                    : "Guardar"}
              </button>
            </div>
          </motion.form>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
