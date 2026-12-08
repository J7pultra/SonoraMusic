import { useEffect, useState } from "react";
import { AudioLines, ChevronDown, Crown, HardDrive, Keyboard, LogOut, MessageSquare, Moon, Sliders, Sun, Trash2, User, WifiOff } from "lucide-react";
import { EQ_FREQUENCIES } from "../lib/audioEngine";
import { api, events } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { useOfflineStore } from "../store/useOfflineStore";
import { usePlayerStore } from "../store/usePlayerStore";
import { useThemeStore } from "../store/useThemeStore";
import { useUiStore } from "../store/useUiStore";
import type {
  AppConfig,
  AudioQuality,
  CacheStats,
  DynamicIslandMode,
  HardwareProfile,
  MixMode,
  PerformanceMode,
  ProviderKind,
  ThemePreference,
} from "../types/music";

const PLATFORM_CARDS: Array<{ id: ProviderKind; label: string; dot: string }> = [
  { id: "youtube", label: "YouTube Music", dot: "#f43f5e" },
  { id: "spotify", label: "Spotify", dot: "#1ed760" },
  { id: "apple", label: "Apple Music", dot: "#fa2d48" },
  { id: "soundcloud", label: "SoundCloud", dot: "#ff5500" },
];

const EQ_PRESETS: Record<string, number[]> = {
  Plano: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  "Bass Boost": [6, 5, 4, 2, 0, 0, 0, 1, 2, 2],
  Vocal: [-2, -1, 0, 2, 4, 5, 4, 2, 0, -1],
  Electrónica: [5, 4, 2, 0, -1, 1, 2, 4, 5, 5],
};

function formatBytes(bytes: number): string {
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function SettingsView() {
  const {
    activeProvider,
    allStatuses,
    authStatus,
    startLogin,
    switchProvider,
    logout,
    setPlatformSwitcherOpen,
  } = useLibraryStore();
  const { config, updateConfig } = usePlayerStore();
  const {
    tracks: offlineTracks,
    totalSizeBytes: offlineBytes,
    offlineModeEnabled,
    setOfflineModeEnabled,
    clearAll: clearAllOffline,
  } = useOfflineStore();
  const { showToast } = useUiStore();
  const hardwareProfile = useThemeStore((s) => s.hardwareProfile);
  const setHardwareProfile = useThemeStore((s) => s.setHardwareProfile);
  const effectivePerf = useThemeStore((s) => s.effectivePerf());
  const colorMode = useThemeStore((s) => s.colorMode);
  const chooseColorMode = useThemeStore((s) => s.chooseColorMode);

  const [draft, setDraft] = useState<AppConfig | null>(config);
  const [localHw, setLocalHw] = useState<HardwareProfile | null>(hardwareProfile);
  const [cacheStats, setCacheStats] = useState<CacheStats | null>(null);
  const [clearingCache, setClearingCache] = useState(false);
  const [confirmClearOffline, setConfirmClearOffline] = useState(false);
  const [discordStatus, setDiscordStatus] = useState<"connected" | "waiting" | "disabled">("waiting");
  const [showAdvancedDiscord, setShowAdvancedDiscord] = useState(false);
  const [showAdvancedSpotify, setShowAdvancedSpotify] = useState(false);

  useEffect(() => {
    if (config) setDraft(config);
  }, [config]);

  useEffect(() => {
    void api.getCacheStats().then(setCacheStats).catch(() => {});
    void api.getDiscordStatus().then(setDiscordStatus).catch(() => {});
    if (!hardwareProfile) {
      void api
        .getHardwareProfile()
        .then((hw) => {
          setLocalHw(hw);
          setHardwareProfile(hw);
        })
        .catch(() => {});
    } else {
      setLocalHw(hardwareProfile);
    }
    const unlistenPromise = events.onDiscordStatus(setDiscordStatus);
    return () => {
      void unlistenPromise.then((u) => u());
    };
  }, [hardwareProfile, setHardwareProfile]);

  if (!draft) {
    return (
      <div className="p-8 text-sm text-zinc-400">Cargando configuración...</div>
    );
  }

  const commitConfig = async (next: AppConfig) => {
    setDraft(next);
    try {
      await updateConfig(next);
    } catch (e) {
      showToast(e instanceof Error ? e.message : "Error guardando ajuste");
    }
  };

  const handleClearCache = async () => {
    setClearingCache(true);
    try {
      const stats = await api.clearAudioCache();
      setCacheStats(stats);
      showToast("Caché de audio vaciada");
    } finally {
      setClearingCache(false);
    }
  };

  return (
    <div className="px-8 py-6 max-w-3xl space-y-6 pb-16">
      <h1 className="text-3xl font-bold tracking-tight text-white">Ajustes</h1>

      {/* Cuentas y Plataformas */}
      <section className="rounded-2xl bg-white/[0.04] border border-white/[0.08] p-5 space-y-4">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-sm font-semibold text-white">
            <User className="w-4 h-4 text-[var(--accent-text)]" />
            Cuentas y Plataformas ({PLATFORM_CARDS.find((p) => p.id === activeProvider)?.label})
          </div>
          <button
            onClick={() => setPlatformSwitcherOpen(true)}
            className="text-xs font-medium text-[var(--accent-text)] hover:underline"
          >
            Cambiar de plataforma
          </button>
        </div>

        {authStatus.authenticated ? (
          <div className="flex items-center justify-between gap-4">
            <div className="flex items-center gap-3 min-w-0">
              {authStatus.account?.avatarUrl ? (
                <img
                  src={authStatus.account.avatarUrl}
                  alt={authStatus.account.name}
                  className="w-11 h-11 rounded-full object-cover"
                />
              ) : (
                <div className="w-11 h-11 rounded-full bg-zinc-800 flex items-center justify-center">
                  <User className="w-5 h-5 text-zinc-400" />
                </div>
              )}
              <div className="min-w-0">
                <div className="text-sm font-semibold text-white flex items-center gap-2 truncate">
                  {authStatus.account?.name ?? "Cuenta conectada"}
                  {authStatus.account?.isPremium && (
                    <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-semibold bg-amber-500/15 text-amber-300 border border-amber-500/25">
                      <Crown className="w-3 h-3" />
                      {authStatus.account.planLabel ?? "Premium"}
                    </span>
                  )}
                </div>
                <div className="text-xs text-zinc-400 truncate">
                  {authStatus.account?.handle ?? "Sesión activa"}
                </div>
              </div>
            </div>

            <div className="flex items-center gap-2 shrink-0">
              <button
                onClick={() => {
                  void api.refreshAccount().then((acc) => {
                    useLibraryStore.setState({ authStatus: acc });
                    showToast("Cuenta actualizada");
                  });
                }}
                className="px-3 py-1.5 rounded-lg bg-white/[0.07] hover:bg-white/[0.12] text-xs font-medium text-zinc-200 transition-colors"
              >
                Actualizar
              </button>
              <button
                onClick={() => void logout(activeProvider)}
                className="px-3 py-1.5 rounded-lg bg-red-500/15 hover:bg-red-500/25 text-xs font-medium text-red-300 flex items-center gap-1.5 transition-colors"
              >
                <LogOut className="w-3.5 h-3.5" />
                Cerrar sesión
              </button>
            </div>
          </div>
        ) : (
          <div className="flex items-center justify-between">
            <span className="text-xs text-zinc-400">
              No hay sesión activa en {PLATFORM_CARDS.find((p) => p.id === activeProvider)?.label}.
            </span>
            <button
              onClick={() => void startLogin(activeProvider)}
              className="px-4 py-2 rounded-xl bg-[var(--accent)] hover:brightness-110 text-white text-xs font-semibold transition-all"
            >
              Conectar {PLATFORM_CARDS.find((p) => p.id === activeProvider)?.label}
            </button>
          </div>
        )}

        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2 pt-2 border-t border-white/[0.06]">
          {PLATFORM_CARDS.map((p) => {
            const st =
              p.id === "spotify"
                ? allStatuses.spotify
                : p.id === "apple"
                  ? allStatuses.apple
                  : p.id === "soundcloud"
                    ? allStatuses.soundcloud
                    : allStatuses.youtube;
            const isActive = activeProvider === p.id;
            return (
              <div
                key={p.id}
                className={`rounded-xl px-3 py-2.5 border flex items-center justify-between gap-2 ${
                  isActive
                    ? "bg-white/[0.08] border-[var(--accent)]/50"
                    : "bg-white/[0.025] border-white/[0.07]"
                }`}
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5 text-xs font-semibold text-white">
                    <span
                      className="w-2 h-2 rounded-full shrink-0"
                      style={{ backgroundColor: p.dot }}
                    />
                    <span className="truncate">{p.label}</span>
                  </div>
                  <div className="text-[11px] text-zinc-400 truncate">
                    {st.authenticated
                      ? st.account?.name ?? "Conectada"
                      : "Sin conectar"}
                  </div>
                </div>
                <button
                  onClick={() => {
                    if (st.authenticated && !isActive) {
                      void switchProvider(p.id);
                    } else if (!st.authenticated) {
                      void startLogin(p.id);
                    } else {
                      void logout(p.id);
                    }
                  }}
                  className="px-2.5 py-1 rounded-lg bg-white/[0.08] hover:bg-white/[0.15] text-[11px] font-medium text-zinc-200 shrink-0 transition-colors"
                >
                  {isActive && st.authenticated
                    ? "Salir"
                    : st.authenticated
                      ? "Usar"
                      : "Conectar"}
                </button>
              </div>
            );
          })}
        </div>

        <div className="pt-1 border-t border-white/[0.06]">
          <button
            type="button"
            onClick={() => setShowAdvancedSpotify((v) => !v)}
            className="flex items-center gap-1.5 text-xs text-zinc-400 hover:text-zinc-200 transition-colors"
          >
            <ChevronDown
              className={`w-3.5 h-3.5 transition-transform ${
                showAdvancedSpotify ? "rotate-180" : ""
              }`}
            />
            Avanzado
          </button>

          {showAdvancedSpotify && (
            <div className="mt-2.5 space-y-1.5 pl-5">
              <label className="text-xs text-zinc-400 block">
                Spotify Client ID personalizado (opcional — vacío usa Sesión Web Nativa sin límites compartidos)
              </label>
              <div className="flex gap-2">
                <input
                  type="text"
                  placeholder="Opcional: vacío por defecto (Sesión Web Nativa)"
                  value={draft.spotifyClientId ?? ""}
                  onChange={(e) =>
                    setDraft({ ...draft, spotifyClientId: e.target.value })
                  }
                  className="flex-1 h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.08] text-xs text-zinc-200 font-mono outline-none focus:border-white/25"
                />
                <button
                  onClick={() =>
                    void commitConfig(draft).then(() =>
                      showToast("Spotify Client ID actualizado"),
                    )
                  }
                  className="px-3.5 h-9 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] text-xs font-medium text-zinc-200 transition-colors"
                >
                  Guardar
                </button>
              </div>
            </div>
          )}
        </div>
      </section>

      {/* Audio y Caché */}
      <section className="rounded-2xl bg-white/[0.04] border border-white/[0.08] p-5 space-y-5">
        <div className="flex items-center gap-2 text-sm font-semibold text-white">
          <HardDrive className="w-4 h-4 text-[var(--accent-text)]" />
          Audio y Caché
        </div>

        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-sm text-zinc-200">Calidad de transmisión</div>
            <div className="text-xs text-zinc-400">
              Alta selecciona automáticamente AAC/Opus 256kbps si tu cuenta es Premium
            </div>
          </div>
          <select
            value={draft.audioQuality}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                audioQuality: e.target.value as AudioQuality,
              })
            }
            className="h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.1] text-xs text-zinc-100 outline-none"
          >
            <option value="high">Alta (256kbps Premium)</option>
            <option value="medium">Media (160kbps Opus)</option>
            <option value="low">Ahorro de datos (128kbps)</option>
          </select>
        </div>

        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-sm text-zinc-200">Normalización de volumen</div>
            <div className="text-xs text-zinc-400">
              Equilibra dinámicamente el nivel entre canciones
            </div>
          </div>
          <input
            type="checkbox"
            checked={draft.normalizationEnabled}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                normalizationEnabled: e.target.checked,
              })
            }
            className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
          />
        </div>

        <div className="flex items-center justify-between gap-4 pt-2 border-t border-white/[0.06]">
          <div>
            <div className="text-sm text-zinc-200">
              Sincronizar historial con Google
            </div>
            <div className="text-xs text-zinc-400">
              Aplica automáticamente en cuentas YouTube Music Premium para nutrir también el algoritmo de tu cuenta
            </div>
          </div>
          <input
            type="checkbox"
            checked={draft.syncPlaybackHistory ?? true}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                syncPlaybackHistory: e.target.checked,
              })
            }
            className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
          />
        </div>

        {/* AutoMix / DJ Mix Settings */}
        <div className="pt-2 border-t border-white/[0.06] space-y-4">
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm text-zinc-200 flex items-center gap-2">
                <AudioLines className="w-4 h-4 text-[var(--accent-text)]" />
                Transición entre canciones (AutoMix)
              </div>
              <div className="text-xs text-zinc-400">
                El Modo Mix DJ usa doble deck, recorte de silencios y Bass Swap
              </div>
            </div>
            <select
              value={draft.mixMode ?? "dj"}
              onChange={(e) =>
                void commitConfig({
                  ...draft,
                  mixMode: e.target.value as MixMode,
                })
              }
              className="h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.1] text-xs text-zinc-100 outline-none"
            >
              <option value="dj">Modo Mix DJ (Bass Swap)</option>
              <option value="smooth">Suave (Crossfade)</option>
              <option value="normal">Normal (Gapless)</option>
            </select>
          </div>

          {(draft.mixMode ?? "dj") !== "normal" && (
            <div className="space-y-1.5">
              <div className="flex justify-between text-xs text-zinc-300">
                <span>Duración de mezcla</span>
                <span className="tabular-nums font-medium">
                  {draft.mixDurationSeconds ?? 8}s
                </span>
              </div>
              <input
                type="range"
                min={4}
                max={12}
                step={1}
                value={draft.mixDurationSeconds ?? 8}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    mixDurationSeconds: parseInt(e.target.value, 10),
                  })
                }
                onMouseUp={() => void commitConfig(draft)}
                className="w-full accent-[var(--accent)] cursor-pointer"
              />
            </div>
          )}
        </div>

        <div className="pt-2 border-t border-white/[0.06] space-y-4">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <Sliders className="w-4 h-4 text-zinc-400" />
              <span className="text-sm text-zinc-200">Ecualizador de 10 bandas</span>
            </div>
            <input
              type="checkbox"
              checked={draft.equalizerEnabled}
              onChange={(e) =>
                void commitConfig({
                  ...draft,
                  equalizerEnabled: e.target.checked,
                })
              }
              className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
            />
          </div>

          {draft.equalizerEnabled && (
            <div className="space-y-3 bg-black/25 rounded-xl p-4 border border-white/[0.06]">
              <div className="flex items-center gap-2 flex-wrap">
                {Object.entries(EQ_PRESETS).map(([name, gains]) => (
                  <button
                    key={name}
                    onClick={() =>
                      void commitConfig({
                        ...draft,
                        equalizerGains: gains,
                      })
                    }
                    className="px-2.5 py-1 rounded-lg bg-white/[0.07] hover:bg-white/[0.13] text-[11px] text-zinc-200 transition-colors"
                  >
                    {name}
                  </button>
                ))}
              </div>
              <div className="grid grid-cols-10 gap-2 pt-2">
                {EQ_FREQUENCIES.map((freq, idx) => (
                  <div key={freq} className="flex flex-col items-center gap-1.5">
                    <span className="text-[10px] text-zinc-400 tabular-nums">
                      {(draft.equalizerGains[idx] ?? 0) > 0
                        ? `+${draft.equalizerGains[idx]}`
                        : draft.equalizerGains[idx] ?? 0}
                    </span>
                    <input
                      type="range"
                      min={-12}
                      max={12}
                      step={1}
                      value={draft.equalizerGains[idx] ?? 0}
                      onChange={(e) => {
                        const nextGains = [...draft.equalizerGains];
                        nextGains[idx] = parseFloat(e.target.value);
                        void commitConfig({
                          ...draft,
                          equalizerGains: nextGains,
                        });
                      }}
                      className="h-24 accent-[var(--accent)] cursor-pointer"
                      style={{ writingMode: "vertical-lr", direction: "rtl" }}
                    />
                    <span className="text-[10px] text-zinc-500">
                      {freq >= 1000 ? `${freq / 1000}k` : freq}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>

        {/* Storage: Offline Downloads + Temporary Cache */}
        <div className="pt-2 border-t border-white/[0.06] space-y-4">
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm text-zinc-200 flex items-center gap-2">
                <WifiOff className="w-4 h-4 text-amber-400" />
                Modo sin conexión
              </div>
              <div className="text-xs text-zinc-400">
                Fuerza la reproducción únicamente desde tus descargas locales sin tráfico de red
              </div>
            </div>
            <input
              type="checkbox"
              checked={offlineModeEnabled}
              onChange={(e) => {
                const next = e.target.checked;
                setOfflineModeEnabled(next);
                setDraft({ ...draft, offlineModeEnabled: next });
              }}
              className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
            />
          </div>

          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm text-zinc-200">
                Descargas offline: {formatBytes(offlineBytes)}
              </div>
              <div className="text-xs text-zinc-400">
                {offlineTracks.length} {offlineTracks.length === 1 ? "canción guardada" : "canciones guardadas"} (protegidas contra limpieza automática)
              </div>
            </div>
            {confirmClearOffline ? (
              <div className="flex items-center gap-2">
                <button
                  onClick={() => {
                    setConfirmClearOffline(false);
                    void clearAllOffline();
                  }}
                  className="px-3 py-1.5 rounded-lg bg-red-500/25 hover:bg-red-500/35 text-xs font-semibold text-red-200 transition-colors"
                >
                  Confirmar
                </button>
                <button
                  onClick={() => setConfirmClearOffline(false)}
                  className="px-2.5 py-1.5 rounded-lg bg-white/[0.07] text-xs text-zinc-300"
                >
                  Cancelar
                </button>
              </div>
            ) : (
              <button
                onClick={() => setConfirmClearOffline(true)}
                disabled={offlineTracks.length === 0}
                className="px-3 py-1.5 rounded-lg bg-red-500/15 hover:bg-red-500/25 text-xs font-medium text-red-300 flex items-center gap-1.5 transition-colors disabled:opacity-40"
              >
                <Trash2 className="w-3.5 h-3.5" />
                Eliminar todas las descargas
              </button>
            )}
          </div>

          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm text-zinc-200">
                Caché temporal (máx. {draft.cacheMaxMb} MB)
              </div>
              <div className="text-xs text-zinc-400">
                Uso actual:{" "}
                {cacheStats
                  ? `${formatBytes(cacheStats.totalBytes)} (${cacheStats.fileCount} canciones)`
                  : "Calculando..."}
              </div>
            </div>
            <button
              onClick={() => void handleClearCache()}
              disabled={clearingCache}
              className="px-3 py-1.5 rounded-lg bg-white/[0.07] hover:bg-white/[0.13] text-xs font-medium text-zinc-200 flex items-center gap-1.5 transition-colors disabled:opacity-50"
            >
              <Trash2 className="w-3.5 h-3.5" />
              Limpiar caché
            </button>
          </div>
          <input
            type="range"
            min={100}
            max={2000}
            step={50}
            value={draft.cacheMaxMb}
            onChange={(e) => {
              const val = parseInt(e.target.value, 10);
              setDraft({ ...draft, cacheMaxMb: val });
            }}
            onMouseUp={() => void commitConfig(draft)}
            className="w-full accent-[var(--accent)] cursor-pointer"
          />
        </div>
      </section>

      {/* Discord & Windows */}
      <section className="rounded-2xl bg-white/[0.04] border border-white/[0.08] p-5 space-y-5">
        <div className="flex items-center gap-2 text-sm font-semibold text-white">
          <MessageSquare className="w-4 h-4 text-[var(--accent-text)]" />
          Integraciones y Sistema Windows
        </div>

        <div className="flex items-center justify-between gap-4">
          <div className="space-y-1">
            <div className="text-sm text-zinc-200 flex items-center gap-2.5">
              <span>Mostrar en Discord</span>
              <span
                className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full text-[10px] font-medium border ${
                  !draft.discordEnabled || discordStatus === "disabled"
                    ? "bg-white/[0.05] border-white/[0.08] text-zinc-400"
                    : discordStatus === "connected"
                    ? "bg-emerald-500/15 border-emerald-500/30 text-emerald-300"
                    : "bg-amber-500/15 border-amber-500/30 text-amber-300"
                }`}
              >
                <span
                  className={`w-1.5 h-1.5 rounded-full ${
                    !draft.discordEnabled || discordStatus === "disabled"
                      ? "bg-zinc-500"
                      : discordStatus === "connected"
                      ? "bg-emerald-400"
                      : "bg-amber-400 animate-pulse"
                  }`}
                />
                {!draft.discordEnabled || discordStatus === "disabled"
                  ? "Desactivado"
                  : discordStatus === "connected"
                  ? "Conectado a Discord"
                  : "Esperando a Discord..."}
              </span>
            </div>
            <div className="text-xs text-zinc-400">
              Funciona automáticamente al abrir Discord (carátula, barra de tiempo y botón)
            </div>
          </div>
          <input
            type="checkbox"
            checked={draft.discordEnabled}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                discordEnabled: e.target.checked,
              })
            }
            className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
          />
        </div>

        <div>
          <button
            type="button"
            onClick={() => setShowAdvancedDiscord((v) => !v)}
            className="flex items-center gap-1.5 text-xs text-zinc-400 hover:text-zinc-200 transition-colors"
          >
            <ChevronDown
              className={`w-3.5 h-3.5 transition-transform ${
                showAdvancedDiscord ? "rotate-180" : ""
              }`}
            />
            Avanzado (opcional)
          </button>

          {showAdvancedDiscord && (
            <div className="mt-2.5 space-y-1.5 pl-5">
              <label className="text-xs text-zinc-400 block">
                Application ID personalizado (por defecto automático integrado)
              </label>
              <div className="flex gap-2">
                <input
                  type="text"
                  value={draft.discordClientId}
                  onChange={(e) =>
                    setDraft({ ...draft, discordClientId: e.target.value })
                  }
                  className="flex-1 h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.08] text-xs text-zinc-200 font-mono outline-none focus:border-white/25"
                />
                <button
                  onClick={() => void commitConfig(draft).then(() => showToast("Client ID actualizado"))}
                  className="px-3.5 h-9 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] text-xs font-medium text-zinc-200 transition-colors"
                >
                  Guardar
                </button>
              </div>
            </div>
          )}
        </div>

        <div className="space-y-3 pt-2 border-t border-white/[0.06]">
          <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
            <div>
              <div className="text-sm text-zinc-200">Rendimiento visual</div>
              <div className="text-xs text-zinc-400">
                Ajusta animaciones y efectos según tu hardware
              </div>
            </div>

            <div className="inline-flex rounded-xl bg-[var(--bg-control)] border border-white/[0.08] p-1 shrink-0">
              {(
                [
                  { id: "auto", label: "Automático (Recomendado)" },
                  { id: "normal", label: "Normal" },
                  { id: "light", label: "Ligero" },
                ] as const
              ).map((opt) => {
                const selected = (draft.performanceMode ?? "auto") === opt.id;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    onClick={() => {
                      const nextMode: PerformanceMode = opt.id;
                      setDraft({ ...draft, performanceMode: nextMode });
                      void api
                        .setPerformanceMode(nextMode)
                        .then((saved) => {
                          setDraft(saved);
                          usePlayerStore.setState({ config: saved });
                        })
                        .catch((e) =>
                          showToast(
                            e instanceof Error ? e.message : "Error cambiando perfil",
                          ),
                        );
                    }}
                    className={`px-3 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                      selected
                        ? "bg-[var(--accent)] text-white shadow"
                        : "text-zinc-400 hover:text-zinc-100"
                    }`}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
          </div>

          {localHw && (
            <div className="rounded-xl bg-white/[0.03] border border-white/[0.07] px-3.5 py-2.5 space-y-1">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="font-semibold text-zinc-200">
                  Perfil aplicado:{" "}
                  <span className="text-[var(--accent-text)]">
                    {effectivePerf === "light" ? "Ligero" : "Normal"}
                  </span>
                </span>
                <span className="text-[11px] text-zinc-500 tabular-nums">
                  {localHw.score}/100
                </span>
              </div>
              <div className="text-[11px] text-zinc-400 truncate">
                {localHw.cpuName} ({localHw.physicalCores} núcleos) • {localHw.gpuName} •{" "}
                {Math.round(localHw.totalRamGb)} GB RAM
              </div>
              {(draft.performanceMode ?? "auto") === "auto" &&
                localHw.recommendedMode === "light" &&
                localHw.triggerReasons.length > 0 && (
                  <div className="text-[11px] text-amber-300/90 pt-0.5">
                    Activado automáticamente por {localHw.triggerReasons[0].toLowerCase()}.
                  </div>
                )}
            </div>
          )}
        </div>

        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 pt-2 border-t border-white/[0.06]">
          <div>
            <div className="text-sm text-zinc-200">Modo de color</div>
            <div className="text-xs text-zinc-400">
              Cambia entre apariencia oscura y clara cuando quieras
            </div>
          </div>

          <div className="inline-flex rounded-xl bg-[var(--bg-control)] border border-white/[0.08] p-1 shrink-0">
            <button
              type="button"
              onClick={() => chooseColorMode("dark")}
              className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                colorMode === "dark"
                  ? "bg-[var(--accent)] text-white shadow"
                  : "text-zinc-400 hover:text-zinc-100"
              }`}
            >
              <Moon className="w-3.5 h-3.5" />
              Oscuro
            </button>
            <button
              type="button"
              onClick={() => chooseColorMode("light")}
              className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                colorMode === "light"
                  ? "bg-[var(--accent)] text-white shadow"
                  : "text-zinc-400 hover:text-zinc-100"
              }`}
            >
              <Sun className="w-3.5 h-3.5" />
              Claro
            </button>
          </div>
        </div>

        <div className="flex items-center justify-between gap-4 pt-2 border-t border-white/[0.06]">
          <div>
            <div className="text-sm text-zinc-200">Apariencia y tema dinámico</div>
            <div className="text-xs text-zinc-400">
              Cambia automáticamente según la plataforma activa o elige un estilo manual
            </div>
          </div>
          <select
            value={draft.themePreference ?? "auto"}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                themePreference: e.target.value as ThemePreference,
              })
            }
            className="h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.1] text-xs text-zinc-100 outline-none"
          >
            <option value="auto">Automático según plataforma</option>
            <option value="youtube">Carmesí (YouTube Music)</option>
            <option value="spotify">Esmeralda (Spotify)</option>
            <option value="apple">Rubí (Apple Music)</option>
            <option value="soundcloud">Naranja (SoundCloud)</option>
          </select>
        </div>

        <div className="flex items-center justify-between gap-4 pt-2 border-t border-white/[0.06]">
          <div>
            <div className="text-sm text-zinc-200">Isla Dinámica superior</div>
            <div className="text-xs text-zinc-400">
              Cápsula flotante arriba centrada que se expande al pasar el cursor
            </div>
          </div>
          <select
            value={draft.dynamicIslandMode ?? "on_background"}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                dynamicIslandMode: e.target.value as DynamicIslandMode,
              })
            }
            className="h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.1] text-xs text-zinc-100 outline-none"
          >
            <option value="on_background">Al cambiar de app o minimizar (Recomendado)</option>
            <option value="on_minimize">Solo al minimizar</option>
            <option value="always">Siempre visible</option>
            <option value="off">Desactivada</option>
          </select>
        </div>

        {(draft.dynamicIslandMode ?? "on_background") !== "off" && (
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm text-zinc-200">Fijar abierta como barra superior</div>
              <div className="text-xs text-zinc-400">
                Mantiene la Isla Dinámica expandida arriba como barra de tareas musical
              </div>
            </div>
            <input
              type="checkbox"
              checked={Boolean(draft.dynamicIslandPinned)}
              onChange={(e) =>
                void commitConfig({
                  ...draft,
                  dynamicIslandPinned: e.target.checked,
                })
              }
              className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
            />
          </div>
        )}

        <div className="flex items-center justify-between gap-4 pt-2 border-t border-white/[0.06]">
          <div>
            <div className="text-sm text-zinc-200">Mantener reproduciendo en segundo plano al cerrar</div>
            <div className="text-xs text-zinc-400">
              Apagado por defecto: pulsar ✕ detiene el audio y cierra toda la app limpiamente
            </div>
          </div>
          <input
            type="checkbox"
            checked={Boolean(draft.closeToTray)}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                closeToTray: e.target.checked,
                minimizeToTray: e.target.checked,
              })
            }
            className="w-4 h-4 cursor-pointer"
          />
        </div>

        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="text-sm text-zinc-200">Iniciar minimizado en segundo plano</div>
            <div className="text-xs text-zinc-400">
              Arranca oculto en la bandeja del sistema
            </div>
          </div>
          <input
            type="checkbox"
            checked={draft.startMinimized}
            onChange={(e) =>
              void commitConfig({
                ...draft,
                startMinimized: e.target.checked,
              })
            }
            className="w-4 h-4 accent-[var(--accent)] cursor-pointer"
          />
        </div>

        <div className="pt-2 border-t border-white/[0.06] space-y-1.5">
          <div className="flex items-center gap-2 text-sm text-zinc-200">
            <Keyboard className="w-4 h-4 text-zinc-400" />
            Atajo Global (Spotlight)
          </div>
          <div className="flex gap-2">
            <input
              type="text"
              value={draft.globalShortcut}
              onChange={(e) =>
                setDraft({ ...draft, globalShortcut: e.target.value })
              }
              className="flex-1 h-9 px-3 rounded-lg bg-[var(--bg-control)] border border-white/[0.08] text-xs text-zinc-200 font-mono outline-none focus:border-white/25"
            />
            <button
              onClick={() => void commitConfig(draft).then(() => showToast("Atajo global actualizado"))}
              className="px-3.5 h-9 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] text-xs font-medium text-zinc-200 transition-colors"
            >
              Aplicar
            </button>
          </div>
        </div>

        <div className="pt-2 border-t border-white/[0.06] flex items-center justify-between gap-4">
          <div>
            <div className="text-sm text-zinc-200">Actualizaciones automáticas</div>
            <div className="text-xs text-zinc-400">
              Busca nuevas versiones publicadas en GitHub Releases
            </div>
          </div>
          <button
            onClick={async () => {
              try {
                const info = await api.checkForUpdates();
                if (info.available) {
                  window.dispatchEvent(
                    new CustomEvent("sonora:update_available", { detail: info }),
                  );
                } else {
                  showToast(`Sonora v${info.currentVersion} está actualizado`);
                }
              } catch (e) {
                showToast(e instanceof Error ? e.message : "No se pudo verificar actualizaciones");
              }
            }}
            className="px-3.5 h-9 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] text-xs font-medium text-zinc-200 transition-colors shrink-0"
          >
            Buscar actualizaciones
          </button>
        </div>
      </section>
    </div>
  );
}
