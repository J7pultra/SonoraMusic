import { create } from "zustand";
import { emitTo } from "@tauri-apps/api/event";
import type {
  EffectivePerfMode,
  HardwareProfile,
  PerformanceMode,
  ProviderKind,
  ThemeKind,
  ThemePreference,
} from "../types/music";

export type ColorMode = "light" | "dark";

const COLOR_MODE_STORAGE_KEY = "sonora:color_mode";

function loadSavedColorMode(): ColorMode | null {
  try {
    const v = localStorage.getItem(COLOR_MODE_STORAGE_KEY);
    if (v === "light" || v === "dark") return v;
  } catch {
    // ignore
  }
  return null;
}

export function applyDomColorMode(mode: ColorMode) {
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-color-mode", mode);
  }
}

interface ThemeState {
  activeProvider: ProviderKind;
  preference: ThemePreference;
  performanceMode: PerformanceMode;
  hardwareProfile: HardwareProfile | null;
  colorMode: ColorMode;
  appearancePromptOpen: boolean;
  resolvedTheme: () => ThemeKind;
  effectivePerf: () => EffectivePerfMode;
  applyFromConfig: (
    provider: ProviderKind,
    preference: ThemePreference,
    perfMode?: PerformanceMode,
  ) => void;
  setHardwareProfile: (profile: HardwareProfile) => void;
  setTheme: (theme: ThemeKind) => void;
  chooseColorMode: (mode: ColorMode) => void;
  openAppearancePrompt: () => void;
  closeAppearancePrompt: () => void;
}

function resolveThemeName(provider: ProviderKind, preference: ThemePreference): ThemeKind {
  return preference === "auto" ? provider : preference;
}

export function resolveEffectivePerf(
  mode: PerformanceMode,
  profile: HardwareProfile | null,
): EffectivePerfMode {
  if (mode === "normal" || mode === "light") return mode;
  return profile?.recommendedMode ?? "normal";
}

export function applyDomTheme(theme: ThemeKind) {
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-theme", theme);
  }
}

export function applyDomPerf(perf: EffectivePerfMode) {
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-perf", perf);
  }
}

export function broadcastThemeToSecondaryWindows(theme: ThemeKind) {
  void emitTo("island", "theme:changed", theme).catch(() => {});
  void emitTo("overlay", "theme:changed", theme).catch(() => {});
}

export function broadcastPerfToSecondaryWindows(perf: EffectivePerfMode) {
  void emitTo("island", "perf:changed", perf).catch(() => {});
  void emitTo("overlay", "perf:changed", perf).catch(() => {});
}

export const useThemeStore = create<ThemeState>((set, get) => ({
  activeProvider: "youtube",
  preference: "auto",
  performanceMode: "auto",
  hardwareProfile: null,
  colorMode: loadSavedColorMode() ?? "dark",
  appearancePromptOpen: false,

  resolvedTheme: () => resolveThemeName(get().activeProvider, get().preference),

  effectivePerf: () => resolveEffectivePerf(get().performanceMode, get().hardwareProfile),

  applyFromConfig: (provider, preference, perfMode) => {
    const resolved = resolveThemeName(provider, preference);
    const nextPerfMode = perfMode ?? get().performanceMode;
    const effPerf = resolveEffectivePerf(nextPerfMode, get().hardwareProfile);
    const saved = loadSavedColorMode();
    const nextColorMode: ColorMode = saved ?? "dark";
    set({
      activeProvider: provider,
      preference,
      performanceMode: nextPerfMode,
      colorMode: nextColorMode,
    });
    applyDomTheme(resolved);
    applyDomColorMode(nextColorMode);
    applyDomPerf(effPerf);
    broadcastThemeToSecondaryWindows(resolved);
    broadcastPerfToSecondaryWindows(effPerf);
  },

  setHardwareProfile: (profile) => {
    const effPerf = resolveEffectivePerf(get().performanceMode, profile);
    set({ hardwareProfile: profile });
    applyDomPerf(effPerf);
    broadcastPerfToSecondaryWindows(effPerf);
  },

  setTheme: (theme) => {
    applyDomTheme(theme);
    broadcastThemeToSecondaryWindows(theme);
  },

  chooseColorMode: (mode) => {
    try {
      localStorage.setItem(COLOR_MODE_STORAGE_KEY, mode);
    } catch {
      // ignore
    }
    applyDomColorMode(mode);
    set({ colorMode: mode, appearancePromptOpen: false });
  },

  openAppearancePrompt: () => {
    set({ appearancePromptOpen: true });
  },

  closeAppearancePrompt: () => {
    set({ appearancePromptOpen: false });
  },
}));
