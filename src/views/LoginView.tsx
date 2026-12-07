import { Crown, Disc3, ShieldCheck, Sparkles } from "lucide-react";
import { useLibraryStore } from "../store/useLibraryStore";

interface LoginViewProps {
  onExploreGuest: () => void;
}

export function LoginView({ onExploreGuest }: LoginViewProps) {
  const { startLogin, loginInProgress } = useLibraryStore();

  return (
    <div className="relative h-full w-full flex items-center justify-center p-8 bg-[var(--bg-base)] overflow-hidden">
      <div
        className="pointer-events-none absolute -top-24 left-1/2 -translate-x-1/2 w-[620px] h-[340px] opacity-25 blur-3xl"
        style={{
          background:
            "radial-gradient(circle, rgba(250,36,60,0.65) 0%, rgba(168,85,247,0.25) 55%, transparent 75%)",
        }}
      />

      <div className="relative w-full max-w-md rounded-3xl bg-white/[0.045] backdrop-blur-2xl border border-white/[0.1] p-8 shadow-2xl space-y-6">
        <div className="flex flex-col items-center text-center space-y-3">
          <div className="w-14 h-14 rounded-2xl bg-gradient-to-br from-[var(--accent)] to-rose-700 flex items-center justify-center shadow-lg shadow-[var(--accent)]/25">
            <Disc3 className="w-7 h-7 text-white" />
          </div>
          <h1 className="text-2xl font-bold tracking-tight text-white">
            Sonora
          </h1>
          <p className="text-sm text-zinc-400 leading-relaxed">
            Reproductor nativo de YouTube Music. Conecta tu cuenta para escuchar
            en máxima calidad con tu biblioteca sincronizada.
          </p>
        </div>

        <div className="space-y-2.5 text-xs text-zinc-300 bg-black/30 rounded-2xl p-4 border border-white/[0.06]">
          <div className="flex items-center gap-2.5">
            <Crown className="w-4 h-4 text-amber-400 shrink-0" />
            <span>Audio de alta fidelidad (AAC / Opus 256kbps) y caché en disco</span>
          </div>
          <div className="flex items-center gap-2.5">
            <Sparkles className="w-4 h-4 text-[var(--accent-text)] shrink-0" />
            <span>Favoritas, mixes personalizados, álbumes e historial</span>
          </div>
          <div className="flex items-center gap-2.5">
            <ShieldCheck className="w-4 h-4 text-sky-400 shrink-0" />
            <span>Sesión guardada de forma segura tras el primer acceso</span>
          </div>
        </div>

        <div className="space-y-2.5">
          <button
            onClick={() => void startLogin()}
            disabled={loginInProgress}
            className="w-full h-11 rounded-xl bg-[var(--accent)] hover:bg-[var(--accent-hover)] active:scale-[0.99] text-white font-semibold text-sm flex items-center justify-center gap-2 shadow-lg shadow-[var(--accent)]/25 transition-all disabled:opacity-60"
          >
            {loginInProgress ? (
              <>
                <span className="w-4 h-4 rounded-full border-2 border-white border-t-transparent animate-spin" />
                Esperando confirmación...
              </>
            ) : (
              "Conectar con Google"
            )}
          </button>

          <button
            onClick={onExploreGuest}
            className="w-full h-10 rounded-xl bg-white/[0.06] hover:bg-white/[0.1] text-zinc-300 font-medium text-xs transition-colors"
          >
            Explorar sin iniciar sesión
          </button>
        </div>
      </div>
    </div>
  );
}
