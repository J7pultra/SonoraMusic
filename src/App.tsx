import { lazy, Suspense, useEffect, useRef } from "react";
import { AnimatePresence, MotionConfig, motion } from "framer-motion";
import { ContextMenu } from "./components/ContextMenu";
import { AudioVersionModal } from "./components/AudioVersionModal";
import { IslandSyncBridge } from "./components/IslandSyncBridge";
import { PlaylistModals } from "./components/PlaylistModals";
import { RightPanel } from "./components/RightPanel";
import { Sidebar } from "./components/Sidebar";
import { TopTransportBar } from "./components/TopTransportBar";
import { AppearanceModal } from "./components/AppearanceModal";
import { UpdateModal } from "./components/UpdateModal";
import { useLibraryStore } from "./store/useLibraryStore";
import { useOfflineStore } from "./store/useOfflineStore";
import { usePlayerStore } from "./store/usePlayerStore";
import { useThemeStore } from "./store/useThemeStore";
import { useUiStore } from "./store/useUiStore";
import { HomeView } from "./views/HomeView";
import { OnboardingView } from "./views/OnboardingView";

const QuickSearchOverlay = lazy(() =>
  import("./components/QuickSearchOverlay").then((m) => ({
    default: m.QuickSearchOverlay,
  })),
);
const ArtistView = lazy(() =>
  import("./views/ArtistView").then((m) => ({ default: m.ArtistView })),
);
const DownloadsView = lazy(() =>
  import("./views/DownloadsView").then((m) => ({ default: m.DownloadsView })),
);
const LibraryView = lazy(() =>
  import("./views/LibraryView").then((m) => ({ default: m.LibraryView })),
);
const LyricsFullscreenView = lazy(() =>
  import("./views/LyricsFullscreenView").then((m) => ({
    default: m.LyricsFullscreenView,
  })),
);
const PlaylistView = lazy(() =>
  import("./views/PlaylistView").then((m) => ({ default: m.PlaylistView })),
);
const SearchView = lazy(() =>
  import("./views/SearchView").then((m) => ({ default: m.SearchView })),
);
const SettingsView = lazy(() =>
  import("./views/SettingsView").then((m) => ({ default: m.SettingsView })),
);

function MainApp() {
  const {
    authStatus,
    authChecked,
    guestMode,
    platformSwitcherOpen,
    setPlatformSwitcherOpen,
    initAuth,
  } = useLibraryStore();
  const { initOffline, isOnline, offlineModeEnabled, tracks: offlineTracks } =
    useOfflineStore();
  const { initPlayer } = usePlayerStore();
  const isLightPerf = useThemeStore((s) => s.effectivePerf() === "light");
  const { currentRoute, navigate, toast } = useUiStore();
  const mainScrollRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    document.documentElement.setAttribute(
      "data-auth",
      authStatus.authenticated ? "true" : "false",
    );
  }, [authStatus.authenticated]);

  useEffect(() => {
    void initAuth();
    void initOffline();
    void initPlayer();
  }, [initAuth, initOffline, initPlayer]);

  // If offline at startup with downloaded tracks, open straight into Downloads without blocking
  const effectivelyOffline = !isOnline || offlineModeEnabled;
  useEffect(() => {
    if (effectivelyOffline && offlineTracks.length > 0 && currentRoute().name === "home") {
      navigate({ name: "downloads" });
    }
  }, [effectivelyOffline, offlineTracks.length]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k" && !e.shiftKey) {
        e.preventDefault();
        navigate({ name: "search" });
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [navigate]);

  const route = currentRoute();
  const viewKey = (() => {
    switch (route.name) {
      case "playlist":
      case "album":
      case "artist":
        return `${route.name}:${route.id}`;
      case "search":
        return `search:${route.initialQuery ?? ""}`;
      default:
        return route.name;
    }
  })();

  if (!authChecked) {
    return (
      <div className="h-screen w-screen flex flex-col bg-[var(--bg-base)]">
        <TopTransportBar minimal />
        <div className="flex-1 flex items-center justify-center">
          <div className="w-7 h-7 rounded-full border-2 border-[var(--accent)] border-t-transparent animate-spin" />
        </div>
      </div>
    );
  }

  if (!authStatus.authenticated && !guestMode && !(effectivelyOffline && offlineTracks.length > 0)) {
    return (
      <div className="h-screen w-screen flex flex-col bg-[var(--bg-base)]">
        <TopTransportBar minimal />
        <div className="flex-1 min-h-0">
          <OnboardingView />
        </div>
      </div>
    );
  }

  if (platformSwitcherOpen) {
    return (
      <div className="h-screen w-screen flex flex-col bg-[var(--bg-base)]">
        <TopTransportBar />
        <div className="flex-1 min-h-0">
          <OnboardingView
            onClose={() => setPlatformSwitcherOpen(false)}
          />
        </div>
      </div>
    );
  }

  const renderMainContent = () => {
    switch (route.name) {
      case "home":
        return <HomeView />;
      case "search":
        return <SearchView initialQuery={route.initialQuery} />;
      case "library":
        return <LibraryView />;
      case "downloads":
        return <DownloadsView />;
      case "playlist":
        return (
          <PlaylistView
            mode="playlist"
            id={route.id}
            initialTitle={route.title}
          />
        );
      case "album":
        return (
          <PlaylistView
            mode="album"
            id={route.id}
            initialTitle={route.title}
          />
        );
      case "artist":
        return <ArtistView id={route.id} label={route.label} />;
      case "lyrics":
        return <LyricsFullscreenView />;
      case "settings":
        return <SettingsView />;
    }
  };

  return (
    <div className="relative h-screen w-screen flex flex-col bg-[var(--bg-base)] text-zinc-100 overflow-hidden">
      <div
        className="pointer-events-none fixed inset-0 z-0 transition-all duration-500"
        style={{ background: "var(--ambient-glow)" }}
      />
      <IslandSyncBridge />
      <TopTransportBar />

      <div className="relative z-10 flex-1 min-h-0 flex overflow-hidden">
        <Sidebar />
        <main
          ref={mainScrollRef}
          className="flex-1 min-w-0 h-full overflow-y-auto sonora-scroll bg-transparent"
        >
          <AnimatePresence
            mode="wait"
            initial={false}
            onExitComplete={() => {
              if (mainScrollRef.current) {
                mainScrollRef.current.scrollTop = 0;
              }
            }}
          >
            <motion.div
              key={viewKey}
              initial={isLightPerf ? { opacity: 0 } : { opacity: 0, y: 12, scale: 0.992 }}
              animate={isLightPerf ? { opacity: 1 } : { opacity: 1, y: 0, scale: 1 }}
              exit={isLightPerf ? { opacity: 0 } : { opacity: 0, y: -6, scale: 0.995 }}
              transition={
                isLightPerf
                  ? { duration: 0.12 }
                  : { duration: 0.2, ease: [0.22, 1, 0.36, 1] }
              }
              className={route.name === "lyrics" ? "h-full" : "min-h-full"}
            >
              <Suspense fallback={<div className="min-h-full" />}>
                {renderMainContent()}
              </Suspense>
            </motion.div>
          </AnimatePresence>
        </main>
        <RightPanel />
      </div>

      <ContextMenu />
      <PlaylistModals />
      <AudioVersionModal />

      <AnimatePresence>
        {toast && (
          <motion.div
            key={toast}
            initial={{ opacity: 0, y: 12, scale: 0.95 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 8, scale: 0.96 }}
            transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
            className="fixed bottom-6 left-1/2 -translate-x-1/2 px-4 py-2 rounded-full bg-[var(--bg-elevated)] border border-white/[0.12] text-xs font-medium text-zinc-100 shadow-2xl z-50 pointer-events-none"
          >
            {toast}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export function App() {
  const isOverlay =
    typeof window !== "undefined" && window.location.hash.startsWith("#/overlay");

  return (
    <MotionConfig reducedMotion="user">
      {isOverlay ? (
        <Suspense fallback={null}>
          <QuickSearchOverlay />
        </Suspense>
      ) : (
        <>
          <MainApp />
          <AppearanceModal />
          <UpdateModal />
        </>
      )}
    </MotionConfig>
  );
}

export default App;
