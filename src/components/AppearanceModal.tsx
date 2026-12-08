import { AnimatePresence, motion } from "framer-motion";
import { Moon, Sun, X } from "lucide-react";
import { useThemeStore } from "../store/useThemeStore";

export function AppearanceModal() {
  const open = useThemeStore((s) => s.appearancePromptOpen);
  const colorMode = useThemeStore((s) => s.colorMode);
  const chooseColorMode = useThemeStore((s) => s.chooseColorMode);
  const closeAppearancePrompt = useThemeStore((s) => s.closeAppearancePrompt);

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4"
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.96, y: 10 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 10 }}
            transition={{ duration: 0.2 }}
            className="w-full max-w-md rounded-2xl bg-[var(--bg-elevated)] border border-white/10 p-6 shadow-2xl space-y-5 text-white"
          >
            <div className="flex items-start justify-between gap-3">
              <div>
                <h2 className="text-lg font-bold text-white">Elige tu apariencia</h2>
                <p className="text-xs text-zinc-400 mt-0.5">
                  Puedes cambiarlo cuando quieras desde Ajustes.
                </p>
              </div>
              <button
                onClick={closeAppearancePrompt}
                className="p-1.5 rounded-lg text-zinc-400 hover:text-white hover:bg-white/10 transition-colors"
                title="Cerrar"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            <div className="grid grid-cols-2 gap-3.5">
              {/* Modo Claro */}
              <button
                type="button"
                onClick={() => chooseColorMode("light")}
                className={`group text-left rounded-2xl p-4 border transition-all flex flex-col gap-3 ${
                  colorMode === "light"
                    ? "border-[var(--accent)] ring-2 ring-[var(--accent-soft)] bg-white text-[#1d1d1f]"
                    : "border-black/15 bg-white hover:bg-[#fafafa] text-[#1d1d1f]"
                }`}
              >
                <div className="w-full h-16 rounded-xl bg-[#f5f5f7] border border-black/10 p-2.5 flex flex-col justify-between">
                  <div className="flex items-center justify-between">
                    <div className="w-8 h-2 rounded-full bg-[#1d1d1f]/80" />
                    <div className="w-3 h-3 rounded-full bg-[var(--accent)]" />
                  </div>
                  <div className="space-y-1">
                    <div className="w-16 h-1.5 rounded-full bg-[#1d1d1f]/30" />
                    <div className="w-11 h-1.5 rounded-full bg-[#1d1d1f]/15" />
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <Sun className="w-4 h-4 text-[var(--accent)] shrink-0" />
                  <div>
                    <div className="text-xs font-bold text-[#1d1d1f]">Modo Claro</div>
                    <div className="text-[11px] text-[#6e6e73]">Fondo blanco limpio</div>
                  </div>
                </div>
              </button>

              {/* Modo Oscuro */}
              <button
                type="button"
                data-keep-dark="true"
                onClick={() => chooseColorMode("dark")}
                className={`group text-left rounded-2xl p-4 border transition-all flex flex-col gap-3 ${
                  colorMode === "dark"
                    ? "border-[var(--accent)] ring-2 ring-[var(--accent-soft)] bg-[#09090b] text-white"
                    : "border-white/15 bg-[#09090b] hover:bg-[#111115] text-white"
                }`}
              >
                <div className="w-full h-16 rounded-xl bg-[#141418] border border-white/10 p-2.5 flex flex-col justify-between">
                  <div className="flex items-center justify-between">
                    <div className="w-8 h-2 rounded-full bg-white/85" />
                    <div className="w-3 h-3 rounded-full bg-[var(--accent)]" />
                  </div>
                  <div className="space-y-1">
                    <div className="w-16 h-1.5 rounded-full bg-white/30" />
                    <div className="w-11 h-1.5 rounded-full bg-white/15" />
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <Moon className="w-4 h-4 text-[var(--accent-text)] shrink-0" />
                  <div>
                    <div className="text-xs font-bold text-white">Modo Oscuro</div>
                    <div className="text-[11px] text-zinc-400">Negro con letras blancas</div>
                  </div>
                </div>
              </button>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
