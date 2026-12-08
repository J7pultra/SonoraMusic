import { api } from "./tauri";
import type { AppleTokensPayload } from "../types/music";

interface MusicKitInstance {
  musicUserToken: string;
  volume: number;
  isPlaying: boolean;
  currentPlaybackTime: number;
  currentPlaybackDuration: number;
  playbackState: number;
  setQueue: (options: Record<string, unknown>) => Promise<unknown>;
  play: () => Promise<void>;
  pause: () => void;
  stop: () => void;
  seekToTime: (time: number) => Promise<void>;
  addEventListener: (event: string, listener: (ev: Record<string, unknown>) => void) => void;
}

interface MusicKitGlobal {
  configure: (config: Record<string, unknown>) => Promise<MusicKitInstance> | MusicKitInstance;
  getInstance: () => MusicKitInstance;
  PlaybackStates?: Record<string, number>;
}

declare global {
  interface Window {
    MusicKit?: MusicKitGlobal;
  }
}

export interface ApplePlayerCallbacks {
  onTimeUpdate: (seconds: number) => void;
  onDurationChange: (seconds: number) => void;
  onPlayingChange: (playing: boolean) => void;
  onEnded: () => void;
  onError: (msg: string) => void;
}

const MUSICKIT_SCRIPT_URL = "https://js-cdn.music.apple.com/musickit/v3/musickit.js";

class AppleMusicPlayer {
  private scriptPromise: Promise<void> | null = null;
  private instance: MusicKitInstance | null = null;
  private configuredKey: string | null = null;
  private callbacks: ApplePlayerCallbacks | null = null;
  private active = false;
  private suppressEnded = false;
  private volume = 0.85;
  private muted = false;
  private cachedTokens: AppleTokensPayload | null = null;

  public setCallbacks(cb: ApplePlayerCallbacks) {
    this.callbacks = cb;
  }

  public isActive(): boolean {
    return this.active;
  }

  private async ensureScriptLoaded(): Promise<void> {
    if (window.MusicKit) return;
    if (this.scriptPromise) return this.scriptPromise;

    this.scriptPromise = new Promise<void>((resolve, reject) => {
      const existing = document.querySelector<HTMLScriptElement>(
        `script[src="${MUSICKIT_SCRIPT_URL}"]`,
      );
      if (existing) {
        if (window.MusicKit) {
          resolve();
          return;
        }
        existing.addEventListener("load", () => resolve(), { once: true });
        existing.addEventListener(
          "error",
          () => reject(new Error("No se pudo cargar MusicKit JS")),
          { once: true },
        );
        return;
      }

      const handleLoaded = () => {
        if (window.MusicKit) {
          resolve();
        } else {
          // MusicKit dispatches 'musickitloaded' once ready on document
          const timer = window.setTimeout(() => {
            if (window.MusicKit) resolve();
            else reject(new Error("MusicKit no se inicializó a tiempo"));
          }, 5000);
          document.addEventListener(
            "musickitloaded",
            () => {
              window.clearTimeout(timer);
              resolve();
            },
            { once: true },
          );
        }
      };

      const script = document.createElement("script");
      script.src = MUSICKIT_SCRIPT_URL;
      script.async = true;
      script.onload = handleLoaded;
      script.onerror = () => {
        this.scriptPromise = null;
        reject(new Error("No se pudo descargar MusicKit JS desde Apple"));
      };
      document.head.appendChild(script);
    });

    return this.scriptPromise;
  }

  private async ensureInstance(): Promise<MusicKitInstance | null> {
    const tokens = await api.getAppleTokens().catch(() => null);
    this.cachedTokens = tokens;
    if (!tokens || !tokens.isPremium || !tokens.developerToken || !tokens.mediaUserToken) {
      return null;
    }

    const emeSupported = await this.hasWidevineSupport();
    if (!emeSupported) {
      return null;
    }

    await this.ensureScriptLoaded();
    const mk = window.MusicKit;
    if (!mk) return null;

    const key = `${tokens.developerToken.slice(0, 16)}:${tokens.storefront}`;
    if (!this.instance || this.configuredKey !== key) {
      const configured = await mk.configure({
        developerToken: tokens.developerToken,
        storefrontId: tokens.storefront || "us",
        app: {
          name: "Sonora",
          build: "0.2.0",
        },
      });
      this.instance = configured ?? mk.getInstance();
      this.configuredKey = key;
      this.bindInstanceEvents(this.instance);
    }

    this.instance.musicUserToken = tokens.mediaUserToken;
    this.instance.volume = this.muted ? 0 : this.volume;
    return this.instance;
  }

  private async hasWidevineSupport(): Promise<boolean> {
    if (typeof navigator === "undefined" || !navigator.requestMediaKeySystemAccess) {
      return false;
    }
    try {
      await navigator.requestMediaKeySystemAccess("com.widevine.alpha", [
        {
          initDataTypes: ["cenc"],
          audioCapabilities: [{ contentType: 'audio/mp4; codecs="mp4a.40.2"' }],
        },
      ]);
      return true;
    } catch {
      return false;
    }
  }

  private bindInstanceEvents(inst: MusicKitInstance) {
    inst.addEventListener("playbackTimeDidChange", (ev) => {
      if (!this.active) return;
      const time = Number(ev.currentPlaybackTime ?? inst.currentPlaybackTime ?? 0);
      if (Number.isFinite(time)) {
        this.callbacks?.onTimeUpdate(time);
      }
    });

    inst.addEventListener("playbackDurationDidChange", (ev) => {
      if (!this.active) return;
      const dur = Number(ev.duration ?? inst.currentPlaybackDuration ?? 0);
      if (Number.isFinite(dur) && dur > 0) {
        this.callbacks?.onDurationChange(dur);
      }
    });

    inst.addEventListener("playbackStateDidChange", (ev) => {
      if (!this.active) return;
      const state = Number(ev.state ?? inst.playbackState ?? 0);
      // MusicKit v3 PlaybackStates: 2 = playing, 3 = paused, 4 = stopped, 5 = ended, 9/10 = completed
      if (state === 2) {
        this.callbacks?.onPlayingChange(true);
        const dur = inst.currentPlaybackDuration;
        if (Number.isFinite(dur) && dur > 0) {
          this.callbacks?.onDurationChange(dur);
        }
      } else if (state === 3 || state === 4) {
        this.callbacks?.onPlayingChange(false);
      } else if (state === 5 || state === 9 || state === 10) {
        this.callbacks?.onPlayingChange(false);
        if (!this.suppressEnded) {
          this.callbacks?.onEnded();
        }
      }
    });

    inst.addEventListener("mediaPlaybackError", (ev) => {
      if (!this.active) return;
      const msg =
        (typeof ev.errorMessage === "string" && ev.errorMessage) ||
        "Error de reproducción DRM en Apple Music";
      this.callbacks?.onError(msg);
    });
  }

  /**
   * Attempts native 256k AAC playback via MusicKit JS (DRM).
   * Returns `true` if MusicKit took over playback, or `false` if unavailable
   * (e.g. Free account / Widevine unavailable / 30s preview), so caller can seamlessly fall back.
   */
  public async playTrack(
    trackId: string,
    startPosition = 0,
    autoPlay = true,
  ): Promise<boolean> {
    try {
      const inst = await this.ensureInstance();
      if (!inst) return false;

      this.suppressEnded = true;
      try {
        if (inst.isPlaying) inst.stop();
      } catch {
        // ignore previous stop failure
      }

      this.active = true;
      if (trackId.startsWith("i.")) {
        await inst.setQueue({ librarySong: trackId, startPlaying: false });
      } else {
        await inst.setQueue({ song: trackId, startPlaying: false });
      }

      // Detect Free/unsubscribed 30-second preview returned instead of full DRM track
      const loadedDuration = inst.currentPlaybackDuration;
      if (Number.isFinite(loadedDuration) && loadedDuration > 0 && loadedDuration <= 31.5) {
        this.stop();
        return false;
      }

      if (startPosition > 0) {
        await inst.seekToTime(startPosition).catch(() => {});
      }

      this.suppressEnded = false;
      if (autoPlay) {
        await inst.play();
      }
      return true;
    } catch {
      this.suppressEnded = false;
      this.active = false;
      return false;
    }
  }

  public async resume(): Promise<void> {
    if (!this.active || !this.instance) return;
    await this.instance.play();
  }

  public pause(): void {
    if (!this.active || !this.instance) return;
    this.instance.pause();
  }

  public stop(): void {
    this.suppressEnded = true;
    const wasActive = this.active;
    this.active = false;
    if (wasActive && this.instance) {
      try {
        this.instance.stop();
      } catch {
        // ignore
      }
    }
    this.suppressEnded = false;
  }

  public seek(seconds: number): void {
    if (!this.active || !this.instance || !Number.isFinite(seconds)) return;
    const clamped = Math.max(0, seconds);
    void this.instance.seekToTime(clamped).catch(() => {});
    this.callbacks?.onTimeUpdate(clamped);
  }

  public setVolume(vol: number): void {
    this.volume = Math.max(0, Math.min(1, vol));
    if (this.instance) {
      this.instance.volume = this.muted ? 0 : this.volume;
    }
  }

  public setMuted(muted: boolean): void {
    this.muted = muted;
    if (this.instance) {
      this.instance.volume = this.muted ? 0 : this.volume;
    }
  }

  public getCurrentTime(): number {
    if (!this.active || !this.instance) return 0;
    return Number.isFinite(this.instance.currentPlaybackTime)
      ? this.instance.currentPlaybackTime
      : 0;
  }

  public getDuration(): number {
    if (!this.active || !this.instance) return 0;
    return Number.isFinite(this.instance.currentPlaybackDuration)
      ? this.instance.currentPlaybackDuration
      : 0;
  }

  public canPlayDrmStream(): boolean {
    return Boolean(this.cachedTokens?.isPremium);
  }

  public shutdown(): void {
    this.stop();
    this.cachedTokens = null;
  }
}

export const applePlayer = new AppleMusicPlayer();
