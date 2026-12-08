import { applePlayer } from "./applePlayer";
import type { MixMode } from "../types/music";

export const EQ_FREQUENCIES = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] as const;

export interface AudioEngineCallbacks {
  onTimeUpdate: (currentTime: number) => void;
  onDurationChange: (duration: number) => void;
  onEnded: () => void;
  onPlayingChange: (playing: boolean) => void;
  onPrefetchThreshold: () => void;
  onAutoMixTrigger: () => void;
  onMixSwap: () => void;
  onMixStateChange: (mixing: boolean) => void;
  onError: (msg: string, unavailable?: boolean) => void;
}

interface Deck {
  id: "A" | "B";
  audio: HTMLAudioElement;
  source: MediaElementAudioSourceNode | null;
  highPass: BiquadFilterNode | null;
  lowPass: BiquadFilterNode | null;
  eqFilters: BiquadFilterNode[];
  analyser: AnalyserNode | null;
  gain: GainNode | null;
  loadedVideoId: string | null;
  ready: boolean;
  retriedOnError: boolean;
}

const FRIENDLY_PLAYBACK_ERROR = "No se pudo reproducir esta canción";

function isBenignAbortError(err: unknown): boolean {
  return err instanceof DOMException && err.name === "AbortError";
}

interface ActiveMix {
  outgoing: Deck;
  incoming: Deck;
  durationSec: number;
  elapsedSec: number;
  lastFrameMs: number;
  swapped: boolean;
  isDjStyle: boolean;
  rafId: number | null;
}

function createDeck(id: "A" | "B"): Deck {
  const audio = new Audio();
  audio.crossOrigin = "anonymous";
  audio.preload = "auto";
  return {
    id,
    audio,
    source: null,
    highPass: null,
    lowPass: null,
    eqFilters: [],
    analyser: null,
    gain: null,
    loadedVideoId: null,
    ready: false,
    retriedOnError: false,
  };
}

class SonoraAudioEngine {
  private deckA: Deck;
  private deckB: Deck;
  private activeDeck: Deck;
  private standbyDeck: Deck;

  private ctx: AudioContext | null = null;
  private masterNormalization: DynamicsCompressorNode | null = null;
  private masterLimiter: DynamicsCompressorNode | null = null;
  private masterGain: GainNode | null = null;
  private callbacks: AudioEngineCallbacks | null = null;

  private streamBaseUrl = "";
  private volume = 0.85;
  private muted = false;
  private eqEnabled = false;
  private eqGains: number[] = new Array(10).fill(0);
  private normalizationEnabled = false;

  private mixMode: MixMode = "dj";
  private mixDurationSeconds = 8;

  private prefetchedForCurrent = false;
  private mixTriggeredForCurrent = false;
  private silenceStartMs: number | null = null;
  private activeMix: ActiveMix | null = null;
  private analyserBuf = new Float32Array(1024);

  constructor() {
    this.deckA = createDeck("A");
    this.deckB = createDeck("B");
    this.activeDeck = this.deckA;
    this.standbyDeck = this.deckB;

    this.bindDeckEvents(this.deckA);
    this.bindDeckEvents(this.deckB);
    this.installGestureUnlock();
  }

  private installGestureUnlock() {
    if (typeof window === "undefined") return;
    const unlock = () => {
      if (this.ctx && this.ctx.state === "suspended") {
        void this.ctx.resume();
      }
    };
    window.addEventListener("pointerdown", unlock, { passive: true });
    window.addEventListener("keydown", unlock, { passive: true });
  }

  private bindDeckEvents(deck: Deck) {
    deck.audio.addEventListener("canplay", () => {
      deck.ready = true;
    });

    deck.audio.addEventListener("timeupdate", () => {
      if (deck !== this.activeDeck) return;
      const ct = deck.audio.currentTime || 0;
      this.callbacks?.onTimeUpdate(ct);

      const dur = deck.audio.duration;
      if (!Number.isFinite(dur) || dur <= 0) return;

      const remaining = dur - ct;

      // Pre-load trigger at 18s remaining or 20% remaining (min 75% progress)
      if (
        !this.prefetchedForCurrent &&
        dur > 8 &&
        (remaining <= 18 || ct / dur >= 0.78)
      ) {
        this.prefetchedForCurrent = true;
        this.callbacks?.onPrefetchThreshold();
      }

      if (this.activeMix || this.mixTriggeredForCurrent || this.mixMode === "normal") {
        return;
      }

      const targetMixDur =
        this.mixMode === "smooth"
          ? Math.min(5, this.mixDurationSeconds)
          : this.mixDurationSeconds;

      // Smart silence trim in last 15 seconds (DJ mode)
      if (this.mixMode === "dj" && remaining <= 15 && remaining > 0.35 && dur > 20) {
        const rmsDb = this.measureDeckRmsDb(deck);
        const now = performance.now();
        if (rmsDb < -38) {
          if (this.silenceStartMs === null) {
            this.silenceStartMs = now;
          } else if (now - this.silenceStartMs >= 800) {
            this.mixTriggeredForCurrent = true;
            this.silenceStartMs = null;
            this.callbacks?.onAutoMixTrigger();
            return;
          }
        } else {
          this.silenceStartMs = null;
        }
      }

      if (remaining <= targetMixDur && dur > targetMixDur + 4) {
        this.mixTriggeredForCurrent = true;
        this.callbacks?.onAutoMixTrigger();
      }
    });

    const handleDuration = () => {
      if (deck !== this.activeDeck) return;
      const dur = deck.audio.duration;
      if (Number.isFinite(dur) && dur > 0) {
        this.callbacks?.onDurationChange(dur);
      } else if (dur === Infinity || Number.isNaN(dur)) {
        console.warn(
          `[audioEngine] Non-finite duration (${dur}) reported for ${deck.loadedVideoId ?? "unknown"}`,
        );
      }
    };

    deck.audio.addEventListener("loadedmetadata", handleDuration);
    deck.audio.addEventListener("durationchange", handleDuration);

    deck.audio.addEventListener("ended", () => {
      if (deck !== this.activeDeck) return;
      if (this.activeMix) return;
      this.callbacks?.onPlayingChange(false);
      this.callbacks?.onEnded();
    });

    deck.audio.addEventListener("play", () => {
      if (deck !== this.activeDeck) return;
      this.callbacks?.onPlayingChange(true);
    });

    deck.audio.addEventListener("pause", () => {
      if (deck !== this.activeDeck) return;
      if (this.activeMix && this.activeMix.outgoing === deck) return;
      this.callbacks?.onPlayingChange(false);
    });

    deck.audio.addEventListener("error", () => {
      if (deck !== this.activeDeck) return;
      if (!deck.audio.src || deck.audio.src === window.location.href) return;
      deck.ready = false;
      const src = deck.audio.src;
      void this.isTrackUnavailableError(src).then((unavail) => {
        if (deck !== this.activeDeck || deck.audio.src !== src) return;
        if (unavail) {
          this.callbacks?.onPlayingChange(false);
          this.callbacks?.onError("No disponible para reproducir", true);
          return;
        }
        if (!deck.retriedOnError) {
          deck.retriedOnError = true;
          deck.audio.src = src;
          deck.audio.load();
          void deck.audio.play().catch((err) => {
            if (!isBenignAbortError(err)) {
              this.callbacks?.onPlayingChange(false);
              this.callbacks?.onError(FRIENDLY_PLAYBACK_ERROR, false);
            }
          });
          return;
        }
        this.callbacks?.onPlayingChange(false);
        this.callbacks?.onError(FRIENDLY_PLAYBACK_ERROR, false);
      });
    });
  }

  private async isTrackUnavailableError(url: string): Promise<boolean> {
    try {
      const resp = await fetch(url, { method: "HEAD" });
      return (
        resp.status === 404 ||
        resp.headers.get("X-Sonora-Error") === "track_unavailable"
      );
    } catch {
      return false;
    }
  }

  public setCallbacks(callbacks: AudioEngineCallbacks) {
    this.callbacks = callbacks;
  }

  public setStreamBaseUrl(baseUrl: string) {
    this.streamBaseUrl = baseUrl.replace(/\/+$/, "");
  }

  public setMixSettings(mode: MixMode, durationSeconds: number) {
    this.mixMode = mode;
    this.mixDurationSeconds = Math.max(4, Math.min(12, durationSeconds || 8));
  }

  private ensureGraph() {
    if (this.ctx) {
      if (this.ctx.state === "suspended") {
        void this.ctx.resume();
      }
      return;
    }

    const ctx = new AudioContext();
    const norm = ctx.createDynamicsCompressor();
    this.applyNormalizationState(norm, this.normalizationEnabled);

    const limiter = ctx.createDynamicsCompressor();
    limiter.threshold.value = -2;
    limiter.knee.value = 6;
    limiter.ratio.value = 8;
    limiter.attack.value = 0.003;
    limiter.release.value = 0.15;

    const masterGain = ctx.createGain();
    masterGain.gain.value = this.computeLogGain();

    norm.connect(limiter);
    limiter.connect(masterGain);
    masterGain.connect(ctx.destination);

    this.ctx = ctx;
    this.masterNormalization = norm;
    this.masterLimiter = limiter;
    this.masterGain = masterGain;

    this.wireDeck(this.deckA, ctx, norm, 1);
    this.wireDeck(this.deckB, ctx, norm, 0);
  }

  private wireDeck(deck: Deck, ctx: AudioContext, destination: AudioNode, initialGain: number) {
    const source = ctx.createMediaElementSource(deck.audio);
    const highPass = ctx.createBiquadFilter();
    highPass.type = "highpass";
    highPass.frequency.value = 20;
    highPass.Q.value = 0.707;

    const lowPass = ctx.createBiquadFilter();
    lowPass.type = "lowpass";
    lowPass.frequency.value = 20000;
    lowPass.Q.value = 0.707;

    const eqFilters = EQ_FREQUENCIES.map((freq, idx) => {
      const f = ctx.createBiquadFilter();
      f.type = idx === 0 ? "lowshelf" : idx === EQ_FREQUENCIES.length - 1 ? "highshelf" : "peaking";
      f.frequency.value = freq;
      f.Q.value = 1.2;
      f.gain.value = this.eqEnabled ? this.eqGains[idx] ?? 0 : 0;
      return f;
    });

    const analyser = ctx.createAnalyser();
    analyser.fftSize = 1024;

    const gain = ctx.createGain();
    gain.gain.value = initialGain;

    source.connect(highPass);
    highPass.connect(lowPass);

    let prev: AudioNode = lowPass;
    for (const eq of eqFilters) {
      prev.connect(eq);
      prev = eq;
    }
    prev.connect(analyser);
    analyser.connect(gain);
    gain.connect(destination);

    deck.source = source;
    deck.highPass = highPass;
    deck.lowPass = lowPass;
    deck.eqFilters = eqFilters;
    deck.analyser = analyser;
    deck.gain = gain;
  }

  private applyNormalizationState(comp: DynamicsCompressorNode, enabled: boolean) {
    if (enabled) {
      comp.threshold.value = -18;
      comp.knee.value = 18;
      comp.ratio.value = 4;
      comp.attack.value = 0.005;
      comp.release.value = 0.15;
    } else {
      comp.threshold.value = 0;
      comp.knee.value = 0;
      comp.ratio.value = 1;
      comp.attack.value = 0.003;
      comp.release.value = 0.25;
    }
  }

  private computeLogGain(): number {
    if (this.muted || this.volume <= 0) return 0;
    const clamped = Math.max(0, Math.min(1, this.volume));
    return clamped * clamped;
  }

  private measureDeckRmsDb(deck: Deck): number {
    if (!deck.analyser) return 0;
    deck.analyser.getFloatTimeDomainData(this.analyserBuf);
    let sumSq = 0;
    for (let i = 0; i < this.analyserBuf.length; i++) {
      const s = this.analyserBuf[i];
      sumSq += s * s;
    }
    const rms = Math.sqrt(sumSq / this.analyserBuf.length);
    if (rms <= 1e-6) return -100;
    return 20 * Math.log10(rms);
  }

  private resetDeckFilters(deck: Deck, gainVal: number) {
    const t = this.ctx?.currentTime ?? 0;
    if (deck.highPass) {
      deck.highPass.frequency.cancelScheduledValues(t);
      deck.highPass.frequency.value = 20;
    }
    if (deck.lowPass) {
      deck.lowPass.frequency.cancelScheduledValues(t);
      deck.lowPass.frequency.value = 20000;
    }
    if (deck.gain) {
      deck.gain.gain.cancelScheduledValues(t);
      deck.gain.gain.value = gainVal;
    }
  }

  private releaseDeck(deck: Deck) {
    try {
      deck.audio.pause();
      deck.audio.removeAttribute("src");
      deck.audio.load();
    } catch {
      // ignore during buffer release
    }
    this.resetDeckFilters(deck, 0);
    deck.loadedVideoId = null;
    deck.ready = false;
  }

  private cancelActiveMix(snapToIncoming = false) {
    if (!this.activeMix) return;
    if (this.activeMix.rafId !== null) {
      cancelAnimationFrame(this.activeMix.rafId);
    }
    const { outgoing, incoming } = this.activeMix;
    this.activeMix = null;

    if (snapToIncoming) {
      this.releaseDeck(outgoing);
      this.resetDeckFilters(incoming, 1);
      this.activeDeck = incoming;
      this.standbyDeck = outgoing;
    } else {
      this.releaseDeck(incoming);
      this.resetDeckFilters(outgoing, 1);
      this.activeDeck = outgoing;
      this.standbyDeck = incoming;
    }

    this.callbacks?.onMixStateChange(false);
  }

  private streamUrlFor(sourceKey: string): string {
    const slashIdx = sourceKey.indexOf("/");
    if (slashIdx > 0) {
      const prefix = sourceKey.slice(0, slashIdx);
      const id = sourceKey.slice(slashIdx + 1);
      return `${this.streamBaseUrl}/${encodeURIComponent(prefix)}/${encodeURIComponent(id)}`;
    }
    return `${this.streamBaseUrl}/${encodeURIComponent(sourceKey)}`;
  }

  public preloadStandby(videoId: string) {
    if (!this.streamBaseUrl) return;
    this.ensureGraph();
    if (this.standbyDeck.loadedVideoId === videoId && this.standbyDeck.audio.src) {
      return;
    }
    this.standbyDeck.ready = false;
    this.standbyDeck.retriedOnError = false;
    this.standbyDeck.loadedVideoId = videoId;
    this.standbyDeck.audio.src = this.streamUrlFor(videoId);
    this.standbyDeck.audio.load();
  }

  public async loadAndPlay(videoId: string, startPosition = 0, autoPlay = true) {
    if (!this.streamBaseUrl) {
      throw new Error("Stream proxy URL not initialized yet");
    }
    this.ensureGraph();
    this.cancelActiveMix(false);

    this.prefetchedForCurrent = false;
    this.mixTriggeredForCurrent = false;
    this.silenceStartMs = null;

    // If standby deck already preloaded this exact videoId and startPosition === 0, swap cleanly!
    if (
      startPosition === 0 &&
      this.standbyDeck.loadedVideoId === videoId &&
      this.standbyDeck.audio.src
    ) {
      const prevActive = this.activeDeck;
      this.releaseDeck(prevActive);

      this.activeDeck = this.standbyDeck;
      this.standbyDeck = prevActive;
      this.resetDeckFilters(this.activeDeck, 1);
      this.activeDeck.audio.currentTime = 0;

      if (autoPlay) {
        await this.activeDeck.audio.play();
      }
      return;
    }

    const deck = this.activeDeck;
    this.releaseDeck(this.standbyDeck);
    this.resetDeckFilters(deck, 1);

    const url = this.streamUrlFor(videoId);
    if (deck.audio.src !== url || deck.audio.error !== null) {
      deck.ready = false;
      deck.retriedOnError = false;
      deck.loadedVideoId = videoId;
      deck.audio.src = url;
      deck.audio.load();
    } else {
      deck.retriedOnError = false;
    }

    if (startPosition > 0) {
      const seekTarget = startPosition;
      const onLoadedMeta = () => {
        deck.audio.currentTime = seekTarget;
        deck.audio.removeEventListener("loadedmetadata", onLoadedMeta);
      };
      deck.audio.addEventListener("loadedmetadata", onLoadedMeta);
    }

    if (autoPlay) {
      try {
        await deck.audio.play();
      } catch (err) {
        if (isBenignAbortError(err)) return;
        if (!deck.retriedOnError) {
          deck.retriedOnError = true;
          deck.audio.src = url;
          deck.audio.load();
          try {
            await deck.audio.play();
            return;
          } catch (retryErr) {
            if (isBenignAbortError(retryErr)) return;
          }
        }
        if (await this.isTrackUnavailableError(url)) {
          throw new Error("TRACK_UNAVAILABLE");
        }
        throw new Error(FRIENDLY_PLAYBACK_ERROR);
      }
    }
  }

  public async startMixTransition(nextVideoId: string, customDurationSec?: number) {
    if (!this.streamBaseUrl) {
      throw new Error("Stream proxy URL not initialized yet");
    }
    this.ensureGraph();

    if (this.activeMix) {
      this.cancelActiveMix(true);
    }

    const outgoing = this.activeDeck;
    const incoming = this.standbyDeck;

    const url = this.streamUrlFor(nextVideoId);
    if (incoming.loadedVideoId !== nextVideoId || incoming.audio.src !== url) {
      incoming.ready = false;
      incoming.loadedVideoId = nextVideoId;
      incoming.audio.src = url;
      incoming.audio.load();
    }

    incoming.audio.currentTime = 0;
    const isDjStyle = this.mixMode === "dj";
    const durationSec =
      customDurationSec ??
      (this.mixMode === "smooth"
        ? Math.min(5, this.mixDurationSeconds)
        : this.mixDurationSeconds);

    // Prepare incoming deck filters before starting playback
    this.resetDeckFilters(incoming, 0);
    if (isDjStyle && incoming.highPass) {
      incoming.highPass.frequency.value = 220;
    }

    await incoming.audio.play();

    // Trim leading dead silence on incoming track in DJ mode (up to 2s)
    if (isDjStyle && incoming.analyser) {
      await this.trimIncomingSilence(incoming);
    }

    this.prefetchedForCurrent = false;
    this.mixTriggeredForCurrent = false;
    this.silenceStartMs = null;

    const mix: ActiveMix = {
      outgoing,
      incoming,
      durationSec: Math.max(1.0, durationSec),
      elapsedSec: 0,
      lastFrameMs: performance.now(),
      swapped: false,
      isDjStyle,
      rafId: null,
    };

    this.activeMix = mix;
    this.callbacks?.onMixStateChange(true);

    const step = (nowMs: number) => {
      if (this.activeMix !== mix) return;

      const dt = Math.max(0, (nowMs - mix.lastFrameMs) / 1000);
      mix.lastFrameMs = nowMs;

      if (!mix.incoming.audio.paused || !mix.outgoing.audio.paused) {
        mix.elapsedSec += dt;
      }

      const progress = Math.min(1, mix.elapsedSec / mix.durationSec);

      // Equal-power volume curves
      const angle = progress * (Math.PI / 2);
      const outGain = Math.cos(angle);
      const inGain = Math.sin(angle);

      if (mix.outgoing.gain) mix.outgoing.gain.gain.value = outGain;
      if (mix.incoming.gain) mix.incoming.gain.gain.value = inGain;

      if (mix.isDjStyle) {
        if (progress < 0.45) {
          // Phase 1: Incoming high-passed at 220 Hz, outgoing full-range
          if (mix.incoming.highPass) mix.incoming.highPass.frequency.value = 220;
          if (mix.incoming.lowPass) mix.incoming.lowPass.frequency.value = 20000;
          if (mix.outgoing.highPass) mix.outgoing.highPass.frequency.value = 20;
          if (mix.outgoing.lowPass) mix.outgoing.lowPass.frequency.value = 20000;
        } else if (progress <= 0.6) {
          // Phase 2: Bass Swap (45% -> 60%)
          const p = (progress - 0.45) / 0.15;
          if (mix.incoming.highPass) {
            mix.incoming.highPass.frequency.value = 220 - p * (220 - 20);
          }
          if (mix.outgoing.highPass) {
            mix.outgoing.highPass.frequency.value = 20 + p * (320 - 20);
          }
        } else {
          // Phase 3: Atmospheric low-pass fade-out on outgoing (60% -> 100%)
          const p = (progress - 0.6) / 0.4;
          if (mix.incoming.highPass) mix.incoming.highPass.frequency.value = 20;
          if (mix.outgoing.highPass) mix.outgoing.highPass.frequency.value = 320;
          if (mix.outgoing.lowPass) {
            mix.outgoing.lowPass.frequency.value = 18000 - p * (18000 - 1200);
          }
        }
      }

      // Swap active deck metadata exactly at the 50% Bass Swap point
      if (!mix.swapped && progress >= 0.5) {
        mix.swapped = true;
        this.activeDeck = mix.incoming;
        this.standbyDeck = mix.outgoing;
        this.callbacks?.onMixSwap();
        if (Number.isFinite(mix.incoming.audio.duration)) {
          this.callbacks?.onDurationChange(mix.incoming.audio.duration);
        }
        this.callbacks?.onTimeUpdate(mix.incoming.audio.currentTime || 0);
      }

      if (progress >= 1) {
        this.activeMix = null;
        this.releaseDeck(mix.outgoing);
        this.resetDeckFilters(mix.incoming, 1);
        this.activeDeck = mix.incoming;
        this.standbyDeck = mix.outgoing;
        this.callbacks?.onMixStateChange(false);
        return;
      }

      mix.rafId = requestAnimationFrame(step);
    };

    mix.rafId = requestAnimationFrame(step);
  }

  private async trimIncomingSilence(deck: Deck) {
    // Sample initial RMS briefly; if dead silence (< -42 dB), advance in 0.2s steps up to 1.8s
    for (let step = 0; step < 6; step++) {
      await new Promise((r) => setTimeout(r, 35));
      if (deck.audio.paused) break;
      const db = this.measureDeckRmsDb(deck);
      if (db >= -42) break;
      const dur = deck.audio.duration;
      if (Number.isFinite(dur) && deck.audio.currentTime + 0.25 < dur - 5) {
        deck.audio.currentTime += 0.25;
      } else {
        break;
      }
    }
  }

  public async play() {
    this.ensureGraph();
    if (this.activeMix) {
      await Promise.all([
        this.activeMix.incoming.audio.play().catch(() => {}),
        this.activeMix.outgoing.audio.play().catch(() => {}),
      ]);
      this.callbacks?.onPlayingChange(true);
      return;
    }
    if (this.activeDeck.audio.src) {
      await this.activeDeck.audio.play();
    }
  }

  public pause() {
    if (this.activeMix) {
      this.activeMix.incoming.audio.pause();
      this.activeMix.outgoing.audio.pause();
      this.callbacks?.onPlayingChange(false);
      return;
    }
    this.activeDeck.audio.pause();
  }

  public seek(seconds: number, fallbackDuration = 0) {
    if (!Number.isFinite(seconds)) return;
    if (this.activeMix) {
      this.cancelActiveMix(this.activeMix.swapped);
    }
    const deck = this.activeDeck;
    const rawDur = deck.audio.duration;
    const effectiveDur =
      Number.isFinite(rawDur) && rawDur > 0 ? rawDur : fallbackDuration;
    const clamped =
      effectiveDur > 0
        ? Math.max(0, Math.min(Math.max(0, effectiveDur - 0.1), seconds))
        : Math.max(0, seconds);

    deck.audio.currentTime = clamped;
    this.callbacks?.onTimeUpdate(clamped);

    if (effectiveDur > 0 && effectiveDur - clamped > 20) {
      this.mixTriggeredForCurrent = false;
      this.prefetchedForCurrent = false;
    }
  }

  public setVolume(vol: number) {
    this.volume = Math.max(0, Math.min(1, vol));
    if (this.masterGain && this.ctx) {
      this.masterGain.gain.setTargetAtTime(this.computeLogGain(), this.ctx.currentTime, 0.015);
    }
    this.deckA.audio.volume = 1;
    this.deckB.audio.volume = 1;
  }

  public setMuted(muted: boolean) {
    this.muted = muted;
    if (this.masterGain && this.ctx) {
      this.masterGain.gain.setTargetAtTime(this.computeLogGain(), this.ctx.currentTime, 0.015);
    }
  }

  public setEqualizer(enabled: boolean, gains: number[]) {
    this.eqEnabled = enabled;
    this.eqGains = [...gains];
    for (const deck of [this.deckA, this.deckB]) {
      deck.eqFilters.forEach((f, idx) => {
        f.gain.value = enabled ? gains[idx] ?? 0 : 0;
      });
    }
  }

  public setNormalization(enabled: boolean) {
    this.normalizationEnabled = enabled;
    if (this.masterNormalization) {
      this.applyNormalizationState(this.masterNormalization, enabled);
    }
  }

  public getPreciseCurrentTime(): number {
    if (applePlayer.isActive()) {
      return applePlayer.getCurrentTime();
    }
    return this.activeDeck.audio.currentTime || 0;
  }

  public getCurrentTime(): number {
    return this.getPreciseCurrentTime();
  }

  public getDuration(): number {
    return Number.isFinite(this.activeDeck.audio.duration)
      ? this.activeDeck.audio.duration
      : 0;
  }

  public isMixing(): boolean {
    return this.activeMix !== null;
  }

  public isGraphInitialized(): boolean {
    return this.masterLimiter !== null;
  }

  public stopPlayback() {
    this.cancelActiveMix();
    this.prefetchedForCurrent = false;
    this.mixTriggeredForCurrent = false;
    this.silenceStartMs = null;
    for (const deck of [this.deckA, this.deckB]) {
      this.releaseDeck(deck);
    }
    this.callbacks?.onPlayingChange(false);
    this.callbacks?.onMixStateChange(false);
  }

  public shutdown() {
    this.cancelActiveMix();
    for (const deck of [this.deckA, this.deckB]) {
      this.releaseDeck(deck);
    }
    if (this.ctx) {
      void this.ctx.close().catch(() => {});
      this.ctx = null;
    }
  }
}

export const audioEngine = new SonoraAudioEngine();
