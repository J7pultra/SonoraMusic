import { useState } from "react";
import { motion } from "framer-motion";
import { Check, Crown, Disc3, Loader2, Sparkles } from "lucide-react";
import { useLibraryStore } from "../store/useLibraryStore";
import type { AuthStatus, ProviderKind } from "../types/music";

interface PlatformMeta {
  id: ProviderKind;
  name: string;
  tagline: string;
  accentHex: string;
  glowRgba: string;
  buttonText: string;
  connectedLabel: string;
}

const PLATFORMS: PlatformMeta[] = [
  {
    id: "youtube",
    name: "YouTube Music",
    tagline: "Inicia sesión con tu cuenta de Google, sea Premium o gratuita.",
    accentHex: "#f43f5e",
    glowRgba: "rgba(244, 63, 94, 0.24)",
    buttonText: "Conectar con Google",
    connectedLabel: "Entrar con YouTube Music",
  },
  {
    id: "spotify",
    name: "Spotify",
    tagline: "Inicia sesión con tu cuenta de Spotify, sea Premium o gratuita.",
    accentHex: "#1ed760",
    glowRgba: "rgba(30, 215, 96, 0.22)",
    buttonText: "Conectar con Spotify",
    connectedLabel: "Entrar con Spotify",
  },
  {
    id: "apple",
    name: "Apple Music",
    tagline: "Inicia sesión con tu cuenta de Apple, con o sin suscripción.",
    accentHex: "#fa243c",
    glowRgba: "rgba(255, 255, 255, 0.22)",
    buttonText: "Conectar con Apple",
    connectedLabel: "Entrar con Apple Music",
  },
  {
    id: "soundcloud",
    name: "SoundCloud",
    tagline: "Inicia sesión con tu cuenta de SoundCloud, sea Go+ o gratuita.",
    accentHex: "#ff5500",
    glowRgba: "rgba(255, 85, 0, 0.24)",
    buttonText: "Conectar con SoundCloud",
    connectedLabel: "Entrar con SoundCloud",
  },
];

function ProviderLogo({ id, color }: { id: ProviderKind; color: string }) {
  if (id === "spotify") {
    return (
      <svg viewBox="0 0 24 24" className="w-6 h-6" fill={color} aria-hidden="true">
        <path d="M12 0C5.4 0 0 5.4 0 12s5.4 12 12 12 12-5.4 12-12S18.66 0 12 0zm5.521 17.34c-.24.359-.66.48-1.021.24-2.82-1.74-6.36-2.101-10.561-1.141-.418.122-.779-.179-.899-.539-.12-.421.18-.78.54-.9 4.56-1.021 8.52-.6 11.64 1.32.42.18.479.659.301 1.02zm1.44-3.3c-.301.42-.841.6-1.262.3-3.239-1.98-8.159-2.58-11.939-1.38-.479.12-1.02-.12-1.14-.6-.12-.48.12-1.021.6-1.141C9.6 9.9 15 10.561 18.72 12.84c.361.181.54.78.241 1.2zm.12-3.36C15.24 8.4 8.82 8.16 5.16 9.301c-.6.179-1.2-.181-1.38-.721-.18-.601.18-1.2.72-1.381 4.26-1.26 11.28-1.02 15.721 1.621.539.3.719 1.02.419 1.56-.299.421-1.02.599-1.559.3z" />
      </svg>
    );
  }
  if (id === "apple") {
    return (
      <svg viewBox="0 0 24 24" className="w-6 h-6" fill={color} aria-hidden="true">
        <path d="M23.994 6.124a9.23 9.23 0 0 0-.24-2.19c-.317-1.31-1.062-2.31-2.18-3.043a5.022 5.022 0 0 0-1.877-.726 10.496 10.496 0 0 0-1.564-.15c-.04-.003-.083-.01-.124-.013H5.986c-.152.01-.303.017-.455.026-.747.043-1.49.123-2.193.401-1.336.53-2.3 1.452-2.865 2.78-.192.448-.292.925-.363 1.408-.056.392-.088.785-.1 1.18 0 .032-.007.062-.01.093v12.223c.01.14.017.283.027.424.05.815.154 1.624.497 2.373.65 1.42 1.738 2.353 3.234 2.801.42.127.856.187 1.293.228.555.053 1.11.06 1.667.06h11.03c.525 0 1.048-.034 1.57-.1.823-.106 1.597-.35 2.296-.81a5.046 5.046 0 0 0 1.88-2.207c.186-.42.293-.87.37-1.324.113-.675.138-1.358.137-2.04-.002-3.8 0-7.595-.003-11.393zm-6.423 3.99v5.712c0 .417-.058.827-.244 1.206-.29.59-.76.962-1.388 1.14-.35.1-.706.157-1.07.173-.95.045-1.773-.6-1.943-1.536a1.88 1.88 0 0 1 1.038-2.022c.323-.16.67-.25 1.018-.324.378-.082.758-.153 1.134-.24.274-.063.457-.23.51-.516a.904.904 0 0 0 .02-.193c0-1.815 0-3.63-.002-5.443a.725.725 0 0 0-.026-.185c-.04-.15-.15-.243-.304-.234-.16.01-.318.035-.475.066l-5.73 1.146a.744.744 0 0 0-.148.046c-.18.08-.266.22-.272.423-.004.104 0 .208 0 .312v7.72c0 .394-.048.78-.216 1.14-.273.588-.734.974-1.352 1.16-.362.11-.732.167-1.11.183-.94.04-1.755-.594-1.926-1.522-.182-.987.386-1.883 1.385-2.18.305-.09.618-.152.93-.217.295-.062.59-.12.882-.192.283-.07.46-.244.513-.534a.93.93 0 0 0 .018-.188V8.055c0-.13.005-.26.028-.388.062-.348.273-.567.614-.65.417-.102.838-.19 1.258-.275l5.908-1.186c.308-.062.616-.122.927-.174.406-.068.732.176.762.59.01.142.008.285.008.427v3.724z" />
      </svg>
    );
  }
  if (id === "soundcloud") {
    return (
      <svg viewBox="0 0 24 24" className="w-6 h-6" fill={color} aria-hidden="true">
        <path d="M11.56 8.87V17h8.76c1.55 0 2.81-1.26 2.81-2.81 0-1.46-1.12-2.66-2.55-2.8-.27-2.69-2.54-4.79-5.3-4.79-1.57 0-2.98.68-3.96 1.76-.04.04-.06.09-.06.15zm-1.41.48c-.28 0-.5.22-.5.5V16.5c0 .28.22.5.5.5s.5-.22.5-.5V9.85c0-.28-.22-.5-.5-.5zm-2.12 1.45c-.28 0-.5.22-.5.5v5.2c0 .28.22.5.5.5s.5-.22.5-.5v-5.2c0-.28-.22-.5-.5-.5zm-2.13 1.07c-.28 0-.5.22-.5.5v4.13c0 .28.22.5.5.5s.5-.22.5-.5v-4.13c0-.28-.22-.5-.5-.5zm-2.12.71c-.28 0-.5.22-.5.5v3.42c0 .28.22.5.5.5s.5-.22.5-.5v-3.42c0-.28-.22-.5-.5-.5zm-2.13 1.24c-.28 0-.5.22-.5.5v2.18c0 .28.22.5.5.5s.5-.22.5-.5v-2.18c0-.28-.22-.5-.5-.5z" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 24 24" className="w-6 h-6" fill="none" aria-hidden="true">
      <circle cx="12" cy="12" r="10.5" fill={color} />
      <circle cx="12" cy="12" r="6.5" stroke="#09090b" strokeWidth="1.25" opacity="0.5" />
      <polygon points="10.2,8.4 16.4,12 10.2,15.6" fill="#09090b" />
    </svg>
  );
}

interface OnboardingViewProps {
  onClose?: () => void;
}

export function OnboardingView({ onClose }: OnboardingViewProps) {
  const {
    allStatuses,
    loginInProgress,
    loginProvider,
    syncingLibrary,
    startLogin,
    switchProvider,
  } = useLibraryStore();

  const [hovered, setHovered] = useState<ProviderKind | null>(null);
  const [switching, setSwitching] = useState<ProviderKind | null>(null);

  const activeHover = PLATFORMS.find((p) => p.id === hovered);
  const bgGlow = activeHover?.glowRgba ?? "var(--ambient-glow)";

  const getStatusFor = (id: ProviderKind): AuthStatus => {
    if (id === "spotify") return allStatuses.spotify;
    if (id === "apple") return allStatuses.apple;
    if (id === "soundcloud") return allStatuses.soundcloud;
    return allStatuses.youtube;
  };

  const handleSelectPlatform = async (platform: PlatformMeta) => {
    const status = getStatusFor(platform.id);
    if (status.authenticated) {
      setSwitching(platform.id);
      try {
        await switchProvider(platform.id);
        onClose?.();
      } finally {
        setSwitching(null);
      }
      return;
    }
    await startLogin(platform.id);
  };

  return (
    <div className="h-full w-full flex flex-col items-center justify-center px-6 py-8 relative overflow-y-auto select-none">
      {/* Dynamic subtle ambient aura reacting to hovered platform */}
      <div
        className="pointer-events-none fixed inset-0 transition-all duration-500"
        style={{
          background: `radial-gradient(circle at 50% 28%, ${bgGlow}, transparent 58%)`,
        }}
      />

      <motion.div
        initial={{ opacity: 0, y: 12 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.28, ease: [0.22, 1, 0.36, 1] }}
        className="relative z-10 w-full max-w-4xl space-y-8"
      >
        {/* Header */}
        <div className="text-center space-y-3">
          <div className="inline-flex items-center gap-2 px-3 py-1 rounded-full bg-white/[0.06] border border-white/[0.1] text-xs font-medium text-zinc-300">
            <Disc3 className="w-3.5 h-3.5 text-[var(--accent-text)]" />
            Sonora Multi-Plataforma
          </div>
          <h1 className="text-3xl sm:text-4xl font-bold tracking-tight text-white">
            Elige dónde vive tu música
          </h1>
        </div>

        {/* Syncing feedback banner */}
        {(syncingLibrary || loginInProgress) && (
          <div className="max-w-md mx-auto flex items-center justify-center gap-2.5 px-4 py-2.5 rounded-full bg-white/[0.08] border border-white/[0.14] text-xs font-medium text-white shadow-lg">
            <Loader2 className="w-3.5 h-3.5 animate-spin text-[var(--accent-text)]" />
            <span>
              {syncingLibrary
                ? "Sincronizando tus playlists y biblioteca..."
                : `Esperando inicio de sesión en ${PLATFORMS.find((p) => p.id === loginProvider)?.name ?? "tu cuenta"}...`}
            </span>
          </div>
        )}

        {/* 4 Platform Cards (2x2 Grid) */}
        <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
          {PLATFORMS.map((p) => {
            const st = getStatusFor(p.id);
            const isConnected = st.authenticated;
            const isBusy =
              (loginInProgress && loginProvider === p.id) || switching === p.id;
            const isActive = allStatuses.activeProvider === p.id && isConnected;

            return (
              <motion.button
                key={p.id}
                type="button"
                onMouseEnter={() => setHovered(p.id)}
                onMouseLeave={() => setHovered(null)}
                onClick={() => void handleSelectPlatform(p)}
                disabled={loginInProgress || switching !== null}
                whileHover={{ y: -4 }}
                whileTap={{ scale: 0.985 }}
                className="group relative text-left rounded-2xl p-6 bg-white/[0.045] hover:bg-white/[0.075] border border-white/[0.09] hover:border-white/[0.22] transition-all flex flex-col justify-between min-h-[252px] disabled:opacity-60 shadow-xl"
                style={
                  hovered === p.id || isActive
                    ? {
                      boxShadow: `0 18px 44px -18px ${p.glowRgba}`,
                      borderColor:
                        p.id === "apple"
                          ? "rgba(255, 255, 255, 0.55)"
                          : `${p.accentHex}55`,
                    }
                    : undefined
                }
              >
                <div className="space-y-4">
                  <div className="w-11 h-11 rounded-xl bg-white/[0.06] border border-white/[0.08] flex items-center justify-center">
                    <ProviderLogo id={p.id} color={p.accentHex} />
                  </div>

                  <div className="space-y-1.5">
                    <div className="flex items-center gap-2">
                      <h2 className="text-lg font-bold text-white">{p.name}</h2>
                      {isConnected && (
                        <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-md text-[10px] font-medium bg-white/[0.1] text-white">
                          <Check className="w-2.5 h-2.5" style={{ color: p.accentHex }} />
                          Lista
                        </span>
                      )}
                    </div>
                    <p className="text-xs leading-relaxed text-zinc-400">{p.tagline}</p>
                  </div>

                  {isConnected && st.account && (
                    <div className="flex items-center gap-2 pt-1 text-xs text-zinc-300">
                      {st.account.avatarUrl ? (
                        <img
                          src={st.account.avatarUrl}
                          alt={st.account.name}
                          className="w-5 h-5 rounded-full object-cover"
                        />
                      ) : null}
                      <span className="truncate font-medium">{st.account.name}</span>
                      {st.account.isPremium && (
                        <Crown className="w-3 h-3 text-amber-400 shrink-0" />
                      )}
                    </div>
                  )}
                </div>

                <div className="pt-5">
                  <div
                    className="w-full py-2.5 px-4 rounded-xl text-xs font-semibold text-center flex items-center justify-center gap-2 transition-all"
                    style={{
                      backgroundColor: isConnected
                        ? "rgba(255,255,255,0.12)"
                        : p.id === "apple"
                          ? "#ffffff"
                          : p.accentHex,
                      color: isConnected
                        ? "#ffffff"
                        : p.id === "apple"
                          ? "#fa243c"
                          : p.id === "spotify"
                            ? "#051b0c"
                            : "#ffffff",
                    }}
                  >
                    {isBusy ? (
                      <>
                        <Loader2 className="w-3.5 h-3.5 animate-spin" />
                        Conectando...
                      </>
                    ) : isConnected ? (
                      <>
                        <Sparkles className="w-3.5 h-3.5" />
                        {p.connectedLabel}
                      </>
                    ) : (
                      p.buttonText
                    )}
                  </div>
                </div>
              </motion.button>
            );
          })}
        </div>

        {/* Close action */}
        {onClose && (
          <div className="flex items-center justify-center pt-1">
            <button
              onClick={onClose}
              className="px-4 py-2 rounded-xl text-xs font-medium text-zinc-400 hover:text-white transition-colors"
            >
              Volver
            </button>
          </div>
        )}
      </motion.div>
    </div>
  );
}
