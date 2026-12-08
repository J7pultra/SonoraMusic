import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { ArrowDownToLine, Loader2, Sparkles, X } from "lucide-react";
import { api, events } from "../lib/tauri";
import type { UpdateInfo, UpdateProgress } from "../types/music";

function formatBytes(bytes: number): string {
  if (!bytes || bytes <= 0) return "0 MB";
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function UpdateModal() {
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const unlistenAvail = events.onUpdateAvailable((info) => {
      if (info.available) {
        setUpdateInfo(info);
        setError(null);
      }
    });
    const unlistenProg = events.onUpdateProgress((p) => {
      setProgress(p);
    });
    const handleCustom = (ev: Event) => {
      const info = (ev as CustomEvent<UpdateInfo>).detail;
      if (info?.available) {
        setUpdateInfo(info);
        setError(null);
      }
    };
    window.addEventListener("sonora:update_available", handleCustom);
    return () => {
      window.removeEventListener("sonora:update_available", handleCustom);
      void unlistenAvail.then((fn) => fn());
      void unlistenProg.then((fn) => fn());
    };
  }, []);

  const handleInstall = async () => {
    if (!updateInfo || installing) return;
    setInstalling(true);
    setError(null);
    setProgress({
      stage: "downloading",
      downloadedBytes: 0,
      totalBytes: updateInfo.assetSize,
      percent: 0,
    });
    try {
      await api.downloadAndInstallUpdate(updateInfo);
    } catch (e) {
      setInstalling(false);
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <AnimatePresence>
      {updateInfo && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 backdrop-blur-sm p-4"
        >
          <motion.div
            initial={{ opacity: 0, scale: 0.96, y: 8 }}
            animate={{ opacity: 1, scale: 1, y: 0 }}
            exit={{ opacity: 0, scale: 0.96, y: 8 }}
            className="w-full max-w-md rounded-2xl bg-[var(--bg-elevated)] border border-white/10 p-6 shadow-2xl space-y-4 text-zinc-100"
          >
            <div className="flex items-start justify-between gap-3">
              <div className="flex items-center gap-2.5">
                <div className="w-9 h-9 rounded-xl bg-[var(--accent-soft)] border border-[var(--accent-border)] flex items-center justify-center">
                  <Sparkles className="w-4 h-4 text-[var(--accent-text)]" />
                </div>
                <div>
                  <h2 className="text-base font-bold text-white">
                    Nueva actualización disponible
                  </h2>
                  <p className="text-xs text-zinc-400">
                    v{updateInfo.currentVersion} → v{updateInfo.latestVersion}
                    {updateInfo.assetSize > 0
                      ? ` · ${formatBytes(updateInfo.assetSize)}`
                      : ""}
                  </p>
                </div>
              </div>
              {!installing && (
                <button
                  onClick={() => setUpdateInfo(null)}
                  className="p-1.5 rounded-lg text-zinc-400 hover:text-white hover:bg-white/10 transition-colors"
                  title="Cerrar"
                >
                  <X className="w-4 h-4" />
                </button>
              )}
            </div>

            {updateInfo.releaseNotes && (
              <div className="max-h-40 overflow-y-auto rounded-xl bg-black/30 border border-white/[0.06] p-3 text-xs text-zinc-300 whitespace-pre-wrap leading-relaxed">
                {updateInfo.releaseNotes}
              </div>
            )}

            {installing && progress && (
              <div className="space-y-1.5">
                <div className="flex items-center justify-between text-xs text-zinc-300">
                  <span>
                    {progress.stage === "verifying"
                      ? "Verificando integridad..."
                      : progress.stage === "installing"
                        ? "Instalando actualización..."
                        : `Descargando (${formatBytes(progress.downloadedBytes)} / ${formatBytes(progress.totalBytes)})`}
                  </span>
                  <span>{Math.round(progress.percent)}%</span>
                </div>
                <div className="h-2 rounded-full bg-white/10 overflow-hidden">
                  <div
                    className="h-full bg-[var(--accent)] transition-all duration-200"
                    style={{ width: `${Math.min(100, Math.max(0, progress.percent))}%` }}
                  />
                </div>
              </div>
            )}

            {error && (
              <div className="rounded-xl bg-red-500/15 border border-red-500/30 px-3 py-2 text-xs text-red-200">
                {error}
              </div>
            )}

            <div className="flex items-center justify-end gap-2.5 pt-1">
              {!installing && (
                <button
                  onClick={() => setUpdateInfo(null)}
                  className="px-4 py-2 rounded-xl text-xs font-medium text-zinc-300 hover:text-white hover:bg-white/10 transition-colors"
                >
                  Más tarde
                </button>
              )}
              <button
                onClick={() => void handleInstall()}
                disabled={installing}
                className="px-4 py-2 rounded-xl bg-[var(--accent)] hover:bg-[var(--accent-hover)] text-white text-xs font-semibold flex items-center gap-2 transition-colors disabled:opacity-60"
              >
                {installing ? (
                  <>
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    Actualizando...
                  </>
                ) : (
                  <>
                    <ArrowDownToLine className="w-3.5 h-3.5" />
                    Actualizar ahora
                  </>
                )}
              </button>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
