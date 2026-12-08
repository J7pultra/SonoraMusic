import { useEffect, useState } from "react";
import { motion } from "framer-motion";
import {
  ArrowDownToLine,
  CheckCircle2,
  Compass,
  Heart,
  History,
  Library,
  ListMusic,
  Loader2,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Sparkles,
} from "lucide-react";
import { api, events } from "../lib/tauri";
import { useLibraryStore } from "../store/useLibraryStore";
import { useOfflineStore } from "../store/useOfflineStore";
import { useUiStore } from "../store/useUiStore";
import type { UpdateInfo } from "../types/music";
import { TrackCover } from "./TrackCover";

export function Sidebar() {
  const { sidebarCollapsed, toggleSidebar, currentRoute, navigate, openCreatePlaylistModal } =
    useUiStore();
  const { library, authStatus, activeProvider } = useLibraryStore();
  const offlineCount = useOfflineStore((s) => s.tracks.length);
  const activeQueueCount = useOfflineStore((s) => s.queueCount);
  const [quickQuery, setQuickQuery] = useState("");
  const [appVersion, setAppVersion] = useState<string>("");
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [upToDate, setUpToDate] = useState(false);
  const route = currentRoute();

  const runUpdateCheck = async () => {
    if (checkingUpdate) return;
    setCheckingUpdate(true);
    try {
      const info = await api.checkForUpdates();
      if (info.currentVersion) {
        setAppVersion(info.currentVersion);
      }
      if (info.available) {
        setUpdateInfo(info);
        setUpToDate(false);
      } else {
        setUpdateInfo(null);
        setUpToDate(true);
      }
    } catch {
      setUpToDate(false);
    } finally {
      setCheckingUpdate(false);
    }
  };

  useEffect(() => {
    void api
      .getAppVersion()
      .then((v) => setAppVersion(v))
      .catch(() => {});
    void runUpdateCheck();

    const unlisten = events.onUpdateAvailable((info) => {
      if (info.currentVersion) {
        setAppVersion(info.currentVersion);
      }
      if (info.available) {
        setUpdateInfo(info);
        setUpToDate(false);
      }
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const navItems = [
    { id: "home" as const, label: "Escuchar ahora", icon: Sparkles },
    { id: "search" as const, label: "Explorar", icon: Compass },
    { id: "library" as const, label: "Biblioteca", icon: Library },
    { id: "downloads" as const, label: "Descargas", icon: ArrowDownToLine },
  ];

  const playlists = library?.playlists ?? [];

  const handleQuickSearch = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = quickQuery.trim();
    navigate({ name: "search", initialQuery: trimmed || undefined });
  };

  return (
    <aside
      className={`h-full shrink-0 flex flex-col bg-[var(--bg-surface)]/90 border-r border-white/[0.07] transition-all duration-200 ${
        sidebarCollapsed ? "w-[68px]" : "w-[228px]"
      }`}
    >
      {/* Inline Apple Music style Search Box */}
      <div className="p-3 space-y-2.5">
        <div className="flex items-center justify-between">
          {!sidebarCollapsed && (
            <span className="text-[11px] font-semibold uppercase tracking-wider text-zinc-500 px-1">
              Sonora
            </span>
          )}
          <button
            onClick={toggleSidebar}
            className={`p-1.5 rounded-lg text-zinc-400 hover:text-white hover:bg-white/[0.07] transition-colors ${
              sidebarCollapsed ? "mx-auto" : ""
            }`}
            title={sidebarCollapsed ? "Expandir barra lateral" : "Colapsar barra lateral"}
          >
            {sidebarCollapsed ? (
              <PanelLeftOpen className="w-4 h-4" />
            ) : (
              <PanelLeftClose className="w-4 h-4" />
            )}
          </button>
        </div>

        {!sidebarCollapsed ? (
          <form onSubmit={handleQuickSearch} className="relative">
            <Search className="absolute left-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-zinc-400 pointer-events-none" />
            <input
              type="text"
              value={quickQuery}
              onChange={(e) => setQuickQuery(e.target.value)}
              placeholder="Buscar..."
              className="w-full h-8 pl-8 pr-2.5 rounded-lg bg-white/[0.06] border border-white/[0.08] focus:border-[var(--accent)]/60 text-xs text-white placeholder-zinc-500 outline-none transition-colors"
            />
          </form>
        ) : (
          <button
            onClick={() => navigate({ name: "search" })}
            title="Buscar (Ctrl+K)"
            className="w-full h-8 rounded-lg bg-white/[0.06] hover:bg-white/[0.1] flex items-center justify-center text-zinc-300"
          >
            <Search className="w-4 h-4" />
          </button>
        )}

        {/* Primary Sections */}
        <div className="space-y-0.5 pt-1">
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = route.name === item.id;
            return (
              <motion.button
                key={item.id}
                whileTap={{ scale: 0.97 }}
                onClick={() => navigate({ name: item.id })}
                title={item.label}
                className={`relative w-full flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-[13px] font-medium transition-colors ${
                  active
                    ? "text-white"
                    : "text-zinc-400 hover:text-zinc-100 hover:bg-white/[0.05]"
                } ${sidebarCollapsed ? "justify-center px-0" : ""}`}
              >
                {active && (
                  <motion.div
                    layoutId="sidebar-active-indicator"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-lg bg-white/[0.1] border border-white/[0.06] pointer-events-none"
                  />
                )}
                <Icon
                  className={`relative z-10 w-4 h-4 shrink-0 transition-colors ${
                    active ? "text-[var(--accent-text)]" : "text-zinc-400"
                  }`}
                />
                {!sidebarCollapsed && (
                  <span className="relative z-10 truncate flex-1 text-left">
                    {item.label}
                  </span>
                )}
                {item.id === "downloads" && activeQueueCount > 0 && (
                  <span
                    className={`relative z-10 w-2 h-2 rounded-full bg-emerald-400 animate-pulse shrink-0 ${
                      sidebarCollapsed ? "absolute top-1.5 right-2" : ""
                    }`}
                  />
                )}
                {item.id === "downloads" && !sidebarCollapsed && activeQueueCount === 0 && offlineCount > 0 && (
                  <span className="relative z-10 text-[10px] px-1.5 py-0.5 rounded-full bg-white/[0.08] text-zinc-400 tabular-nums">
                    {offlineCount}
                  </span>
                )}
              </motion.button>
            );
          })}
        </div>
      </div>

      <div className="mx-3 border-t border-white/[0.06]" />

      {/* Playlists & Personal Shortcuts */}
      <div className="flex-1 min-h-0 flex flex-col px-3 py-2.5">
        {!sidebarCollapsed && (
          <div className="px-1 pb-2 flex items-center justify-between">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-zinc-500">
              Playlists
            </span>
            {authStatus.authenticated && activeProvider === "spotify" && (
              <button
                type="button"
                onClick={() => openCreatePlaylistModal(null)}
                title="Nueva playlist"
                className="p-1 rounded-md text-zinc-400 hover:text-white hover:bg-white/[0.08] transition-colors"
              >
                <Plus className="w-3.5 h-3.5" />
              </button>
            )}
          </div>
        )}

        <div className="flex-1 overflow-y-auto sonora-scroll space-y-0.5 pr-0.5">
          {authStatus.authenticated && (
            <>
              <motion.button
                whileTap={{ scale: 0.97 }}
                onClick={() =>
                  navigate({
                    name: "playlist",
                    id: "VLLM",
                    title: "Canciones que te gustan",
                  })
                }
                title="Favoritas"
                className={`relative w-full flex items-center gap-2.5 p-1.5 rounded-lg transition-colors text-left ${
                  route.name === "playlist" && route.id === "VLLM"
                    ? "text-white"
                    : "text-zinc-300 hover:bg-white/[0.05]"
                } ${sidebarCollapsed ? "justify-center" : ""}`}
              >
                {route.name === "playlist" && route.id === "VLLM" && (
                  <motion.div
                    layoutId="sidebar-active-indicator"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-lg bg-white/[0.1] border border-white/[0.06] pointer-events-none"
                  />
                )}
                <div className="relative z-10 w-7 h-7 rounded-md bg-gradient-to-br from-[var(--accent)] to-rose-700 flex items-center justify-center shrink-0 shadow">
                  <Heart className="w-3.5 h-3.5 text-white fill-white" />
                </div>
                {!sidebarCollapsed && (
                  <span className="relative z-10 text-xs font-medium truncate">
                    Favoritas
                  </span>
                )}
              </motion.button>

              <motion.button
                whileTap={{ scale: 0.97 }}
                onClick={() =>
                  navigate({
                    name: "playlist",
                    id: "FEmusic_history",
                    title: "Historial reciente",
                  })
                }
                title="Recientes"
                className={`relative w-full flex items-center gap-2.5 p-1.5 rounded-lg transition-colors text-left ${
                  route.name === "playlist" && route.id === "FEmusic_history"
                    ? "text-white"
                    : "text-zinc-300 hover:bg-white/[0.05]"
                } ${sidebarCollapsed ? "justify-center" : ""}`}
              >
                {route.name === "playlist" && route.id === "FEmusic_history" && (
                  <motion.div
                    layoutId="sidebar-active-indicator"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-lg bg-white/[0.1] border border-white/[0.06] pointer-events-none"
                  />
                )}
                <div className="relative z-10 w-7 h-7 rounded-md bg-white/[0.07] flex items-center justify-center shrink-0">
                  <History className="w-3.5 h-3.5 text-zinc-300" />
                </div>
                {!sidebarCollapsed && (
                  <span className="relative z-10 text-xs font-medium truncate">
                    Recientes
                  </span>
                )}
              </motion.button>
            </>
          )}

          {playlists.map((pl) => {
            const targetId = pl.browseId ?? pl.playlistId ?? pl.id;
            const active = route.name === "playlist" && route.id === targetId;
            return (
              <motion.button
                key={targetId}
                whileTap={{ scale: 0.97 }}
                onClick={() =>
                  navigate({ name: "playlist", id: targetId, title: pl.title })
                }
                title={pl.title}
                className={`relative w-full flex items-center gap-2.5 p-1.5 rounded-lg transition-colors text-left ${
                  active
                    ? "text-white"
                    : "text-zinc-300 hover:bg-white/[0.05]"
                } ${sidebarCollapsed ? "justify-center" : ""}`}
              >
                {active && (
                  <motion.div
                    layoutId="sidebar-active-indicator"
                    transition={{ type: "spring", stiffness: 450, damping: 35 }}
                    className="absolute inset-0 rounded-lg bg-white/[0.1] border border-white/[0.06] pointer-events-none"
                  />
                )}
                {pl.thumbnailUrl ? (
                  <TrackCover
                    src={pl.thumbnailUrl}
                    videoId={pl.videoId}
                    alt={pl.title}
                    className="relative z-10 w-7 h-7 rounded-md object-cover shrink-0 bg-zinc-800"
                    iconClassName="w-3.5 h-3.5"
                  />
                ) : (
                  <div className="relative z-10 w-7 h-7 rounded-md bg-white/[0.07] flex items-center justify-center shrink-0">
                    <ListMusic className="w-3.5 h-3.5 text-zinc-400" />
                  </div>
                )}
                {!sidebarCollapsed && (
                  <span className="relative z-10 text-xs font-medium truncate">
                    {pl.title}
                  </span>
                )}
              </motion.button>
            );
          })}
        </div>
      </div>

      {/* Bottom Settings */}
      <div className="p-3 border-t border-white/[0.06]">
        <motion.button
          whileTap={{ scale: 0.97 }}
          onClick={() => navigate({ name: "settings" })}
          title="Ajustes"
          className={`relative w-full flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs font-medium transition-colors ${
            route.name === "settings"
              ? "text-white"
              : "text-zinc-400 hover:text-white hover:bg-white/[0.05]"
          } ${sidebarCollapsed ? "justify-center px-0" : ""}`}
        >
          {route.name === "settings" && (
            <motion.div
              layoutId="sidebar-active-indicator"
              transition={{ type: "spring", stiffness: 450, damping: 35 }}
              className="absolute inset-0 rounded-lg bg-white/[0.1] border border-white/[0.06] pointer-events-none"
            />
          )}
          <Settings
            className={`relative z-10 w-4 h-4 shrink-0 transition-colors ${
              route.name === "settings" ? "text-[var(--accent-text)]" : ""
            }`}
          />
          {!sidebarCollapsed && <span className="relative z-10">Ajustes</span>}
        </motion.button>

        {/* Version & GitHub Auto-Update Badge */}
        {!sidebarCollapsed ? (
          <button
            type="button"
            onClick={() => {
              if (updateInfo?.available) {
                window.dispatchEvent(
                  new CustomEvent("sonora:update_available", { detail: updateInfo }),
                );
              } else {
                void runUpdateCheck();
              }
            }}
            title={
              updateInfo?.available
                ? `Actualizar a v${updateInfo.latestVersion} desde GitHub Releases`
                : "Comprobar actualizaciones en GitHub Releases"
            }
            className={`mt-1.5 w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg text-[11px] transition-colors border ${
              updateInfo?.available
                ? "bg-[var(--accent-soft)] border-[var(--accent-border)] text-[var(--accent-text)] hover:brightness-110"
                : "bg-white/[0.025] border-white/[0.06] text-zinc-400 hover:text-zinc-200 hover:bg-white/[0.05]"
            }`}
          >
            <span className="font-mono font-medium tabular-nums truncate">
              {appVersion ? `v${appVersion}` : "v..."}
            </span>
            {checkingUpdate ? (
              <span className="inline-flex items-center gap-1 text-[10px] text-zinc-400 shrink-0">
                <Loader2 className="w-3 h-3 animate-spin" />
                <span>Buscando</span>
              </span>
            ) : updateInfo?.available ? (
              <span className="inline-flex items-center gap-1 text-[10px] font-semibold shrink-0">
                <span className="w-1.5 h-1.5 rounded-full bg-[var(--accent)] animate-pulse" />
                <span>v{updateInfo.latestVersion}</span>
              </span>
            ) : upToDate ? (
              <span className="inline-flex items-center gap-1 text-[10px] text-emerald-400/90 shrink-0">
                <CheckCircle2 className="w-3 h-3" />
                <span>Al día</span>
              </span>
            ) : (
              <span className="inline-flex items-center gap-1 text-[10px] text-zinc-400 shrink-0">
                <RefreshCw className="w-3 h-3" />
                <span>Verificar</span>
              </span>
            )}
          </button>
        ) : (
          <button
            type="button"
            onClick={() => {
              if (updateInfo?.available) {
                window.dispatchEvent(
                  new CustomEvent("sonora:update_available", { detail: updateInfo }),
                );
              } else {
                void runUpdateCheck();
              }
            }}
            title={
              updateInfo?.available
                ? `Sonora v${appVersion} — Nueva v${updateInfo.latestVersion} disponible`
                : upToDate
                  ? `Sonora v${appVersion} — Última versión`
                  : `Sonora v${appVersion || "..."} — Comprobar actualizaciones`
            }
            className={`mt-1.5 w-full py-1 rounded-md text-[10px] font-mono tabular-nums flex items-center justify-center transition-colors ${
              updateInfo?.available
                ? "text-[var(--accent-text)] bg-[var(--accent-soft)]"
                : "text-zinc-500 hover:text-zinc-300 hover:bg-white/[0.05]"
            }`}
          >
            {updateInfo?.available ? (
              <span className="w-2 h-2 rounded-full bg-[var(--accent)] animate-pulse" />
            ) : (
              <span>{appVersion ? `v${appVersion}` : "..."}</span>
            )}
          </button>
        )}
      </div>
    </aside>
  );
}
