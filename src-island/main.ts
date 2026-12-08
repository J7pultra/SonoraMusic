import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import "./island.css";

interface TrackArtist {
  name: string;
}

interface SyncTrack {
  id: string;
  title: string;
  artists: TrackArtist[];
  durationSeconds: number | null;
  thumbnailUrl: string;
}

interface IslandSyncState {
  track: SyncTrack | null;
  isPlaying: boolean;
  currentTime: number;
  duration: number;
  volume: number;
  muted: boolean;
  isLiked: boolean;
  mixMode: "normal" | "smooth" | "dj";
  isMixing: boolean;
}

interface IslandSnapshot {
  visible: boolean;
  hovered: boolean;
  pinned: boolean;
}

function formatTime(sec: number): string {
  if (!Number.isFinite(sec) || sec < 0) return "0:00";
  const total = Math.floor(sec);
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

function normalizeTheme(raw?: string | null): "youtube" | "spotify" | "apple" | "soundcloud" {
  const k = (raw ?? "").trim().toLowerCase();
  if (k === "spotify") return "spotify";
  if (k === "apple" || k === "applemusic" || k === "apple_music") return "apple";
  if (k === "soundcloud" || k === "sound_cloud") return "soundcloud";
  return "youtube";
}

const ICONS = {
  music: `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>`,
  prev: `<svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor"><polygon points="19 20 9 12 19 4 19 20"/><line x1="5" y1="19" x2="5" y2="5" stroke="currentColor" stroke-width="2"/></svg>`,
  next: `<svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor"><polygon points="5 4 15 12 5 20 5 4"/><line x1="19" y1="5" x2="19" y2="19" stroke="currentColor" stroke-width="2"/></svg>`,
  play: `<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor"><polygon points="6 3 20 12 6 21 6 3"/></svg>`,
  pause: `<svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="4" width="4" height="16"/><rect x="14" y="4" width="4" height="16"/></svg>`,
  heart: `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.6l-1-1a5.5 5.5 0 0 0-7.8 7.8l1 1L12 21l7.8-7.6 1-1a5.5 5.5 0 0 0 0-7.8z"/></svg>`,
  heartFill: `<svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><path d="M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.6l-1-1a5.5 5.5 0 0 0-7.8 7.8l1 1L12 21l7.8-7.6 1-1a5.5 5.5 0 0 0 0-7.8z"/></svg>`,
  vol: `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07"/></svg>`,
  mute: `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"/><line x1="23" y1="9" x2="17" y2="15"/><line x1="17" y1="9" x2="23" y2="15"/></svg>`,
  pin: `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>`,
  open: `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/></svg>`,
  mix: `<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M2 10v3"/><path d="M6 6v11"/><path d="M10 3v18"/><path d="M14 8v7"/><path d="M18 5v13"/><path d="M22 10v3"/></svg>`,
};

const root = document.getElementById("island-root")!;
root.innerHTML = `
  <div id="shell" class="island-shell">
    <div id="pill" class="island-pill">
      <img id="ambient-bg" class="ambient-bg hidden" alt="" aria-hidden="true" />
      <div class="content">
        <div class="compact-view">
          <div class="avatar-ring" id="compact-avatar">${ICONS.music}</div>
          <div class="compact-text" id="compact-title">Sonora</div>
          <div id="eq-bars" class="eq-bars hidden"><span></span><span></span><span></span><span></span></div>
          <div id="compact-pause" class="compact-pause">${ICONS.pause}</div>
        </div>
        <div class="expanded-view">
          <div style="display:flex;align-items:center;gap:4px;flex-shrink:0">
            <button id="btn-prev" class="btn btn-ctrl" title="Anterior">${ICONS.prev}</button>
            <button id="btn-play" class="btn btn-play" title="Reproducir">${ICONS.play}</button>
            <button id="btn-next" class="btn btn-ctrl" title="Siguiente">${ICONS.next}</button>
          </div>
          <div class="center-card">
            <div class="exp-cover" id="exp-cover">${ICONS.music}</div>
            <div class="track-meta">
              <div class="title-row">
                <div style="min-width:0">
                  <div id="exp-title" class="track-title">Sin reproducción activa</div>
                  <div id="exp-artist" class="track-artist">Elige una canción en Sonora</div>
                </div>
                <button id="btn-like" class="btn like-btn hidden" title="Me gusta">${ICONS.heart}</button>
              </div>
              <div class="progress-row">
                <span id="time-cur" class="time-txt right">0:00</span>
                <div id="progress-hit" class="bar-hit"><div class="bar-track"><div id="progress-fill" class="bar-fill"></div></div></div>
                <span id="time-dur" class="time-txt">0:00</span>
              </div>
            </div>
          </div>
          <div class="right-controls">
            <div class="vol-box">
              <button id="btn-mute" class="btn" title="Silenciar">${ICONS.vol}</button>
              <div id="vol-hit" class="vol-hit"><div class="bar-track"><div id="vol-fill" class="bar-fill" style="width:85%"></div></div></div>
            </div>
            <button id="btn-mix" class="pill-btn" title="Cambiar modo AutoMix">${ICONS.mix}<span id="mix-label">DJ</span></button>
            <button id="btn-pin" class="btn icon-sq" title="Fijar abierta arriba">${ICONS.pin}</button>
            <button id="btn-open" class="btn icon-sq" title="Abrir Sonora">${ICONS.open}</button>
          </div>
        </div>
      </div>
    </div>
  </div>
`;

const shell = document.getElementById("shell")!;
const pill = document.getElementById("pill")!;
const ambientBg = document.getElementById("ambient-bg") as HTMLImageElement;
const compactAvatar = document.getElementById("compact-avatar")!;
const compactTitle = document.getElementById("compact-title")!;
const eqBars = document.getElementById("eq-bars")!;
const compactPause = document.getElementById("compact-pause")!;
const expCover = document.getElementById("exp-cover")!;
const expTitle = document.getElementById("exp-title")!;
const expArtist = document.getElementById("exp-artist")!;
const btnPlay = document.getElementById("btn-play")!;
const btnLike = document.getElementById("btn-like")!;
const btnMute = document.getElementById("btn-mute")!;
const btnMix = document.getElementById("btn-mix")!;
const mixLabel = document.getElementById("mix-label")!;
const btnPin = document.getElementById("btn-pin")!;
const timeCur = document.getElementById("time-cur")!;
const timeDur = document.getElementById("time-dur")!;
const progressHit = document.getElementById("progress-hit")!;
const progressFill = document.getElementById("progress-fill")!;
const volHit = document.getElementById("vol-hit")!;
const volFill = document.getElementById("vol-fill")!;

let visible = false;
let hovered = false;
let pinned = false;
let isToast = false;
let toastTimer: number | null = null;
let prevTrackId: string | null = null;
let prevMixing = false;
let scrubTime: number | null = null;
let volDrag: number | null = null;
let streamBaseOrigin = "";

let sync: IslandSyncState = {
  track: null,
  isPlaying: false,
  currentTime: 0,
  duration: 0,
  volume: 0.85,
  muted: false,
  isLiked: false,
  mixMode: "dj",
  isMixing: false,
};

function renderShellState() {
  shell.classList.toggle("visible", visible);
  const expanded = hovered || pinned;
  pill.classList.toggle("expanded", expanded);
  pill.classList.toggle("toast", !expanded && isToast);
  btnPin.classList.toggle("active", pinned);
  btnPin.title = pinned ? "Desfijar barra superior" : "Fijar abierta arriba";
}

function triggerToast() {
  isToast = true;
  renderShellState();
  if (toastTimer !== null) window.clearTimeout(toastTimer);
  void invoke("notify_island_toast", { durationMs: 2800 }).catch(() => {});
  toastTimer = window.setTimeout(() => {
    isToast = false;
    renderShellState();
  }, 2800);
}

function renderSync() {
  const tr = sync.track;
  const coverUrl = tr
    ? tr.thumbnailUrl || (streamBaseOrigin ? `${streamBaseOrigin}/offline-cover/${encodeURIComponent(tr.id)}` : "")
    : "";

  if (coverUrl) {
    if (ambientBg.src !== coverUrl) ambientBg.src = coverUrl;
    ambientBg.classList.remove("hidden");
  } else {
    ambientBg.classList.add("hidden");
  }

  if (tr && coverUrl) {
    const existingImg = compactAvatar.querySelector("img");
    if (!existingImg) {
      compactAvatar.innerHTML = `<img alt="" referrerpolicy="no-referrer" />`;
    }
    const img = compactAvatar.querySelector("img")!;
    if (img.src !== coverUrl) img.src = coverUrl;
    img.classList.toggle("spinning", sync.isPlaying);
  } else {
    compactAvatar.innerHTML = ICONS.music;
  }

  const artistText = tr?.artists?.map((a) => a.name).join(", ") ?? "";
  if (isToast && tr) {
    compactTitle.innerHTML = `${escapeHtml(tr.title)}${artistText ? `<span class="compact-sub">• ${escapeHtml(artistText)}</span>` : ""}`;
  } else if (sync.isMixing) {
    compactTitle.textContent = `Mix DJ • ${tr?.title ?? "Mezclando"}`;
  } else {
    compactTitle.textContent = tr ? tr.title : "Sonora";
  }

  eqBars.classList.toggle("hidden", !sync.isPlaying);
  compactPause.classList.toggle("hidden", sync.isPlaying);

  if (tr && coverUrl) {
    const expImg = expCover.querySelector("img");
    if (!expImg) {
      expCover.innerHTML = `<img alt="" referrerpolicy="no-referrer" />`;
    }
    const img = expCover.querySelector("img")!;
    if (img.src !== coverUrl) img.src = coverUrl;
  } else {
    expCover.innerHTML = ICONS.music;
  }

  expTitle.textContent = tr ? tr.title : "Sin reproducción activa";
  expArtist.textContent = artistText || "Elige una canción en Sonora";

  btnPlay.innerHTML = sync.isPlaying ? ICONS.pause : ICONS.play;
  btnPlay.title = sync.isPlaying ? "Pausar" : "Reproducir";

  btnLike.classList.toggle("hidden", !tr);
  btnLike.classList.toggle("liked", sync.isLiked);
  btnLike.innerHTML = sync.isLiked ? ICONS.heartFill : ICONS.heart;

  const effDur = sync.duration > 0 ? sync.duration : tr?.durationSeconds ?? 0;
  const shownTime = scrubTime !== null ? scrubTime : sync.currentTime;
  const pct = effDur > 0 ? Math.max(0, Math.min(100, (shownTime / effDur) * 100)) : 0;
  timeCur.textContent = formatTime(shownTime);
  timeDur.textContent = formatTime(effDur);
  progressFill.style.width = `${pct}%`;

  const shownVol = volDrag !== null ? volDrag : sync.muted ? 0 : sync.volume;
  btnMute.innerHTML = shownVol <= 0.01 ? ICONS.mute : ICONS.vol;
  volFill.style.width = `${Math.round(shownVol * 100)}%`;

  btnMix.classList.toggle("mixing", sync.isMixing);
  btnMix.classList.toggle("active", !sync.isMixing && sync.mixMode === "dj");
  mixLabel.textContent = sync.mixMode === "dj" ? "DJ" : sync.mixMode === "smooth" ? "Mix" : "Off";

  renderShellState();
}

function escapeHtml(str: string): string {
  return str
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function computeProgressSec(clientX: number): number {
  const rect = progressHit.getBoundingClientRect();
  const effDur = sync.duration > 0 ? sync.duration : sync.track?.durationSeconds ?? 0;
  if (effDur <= 0 || rect.width <= 0) return 0;
  const pct = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
  return pct * effDur;
}

function computeVolume(clientX: number): number {
  const rect = volHit.getBoundingClientRect();
  if (rect.width <= 0) return sync.volume;
  return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
}

document.getElementById("btn-prev")!.addEventListener("click", () => {
  void emitTo("main", "player:remote_control", { type: "previous" });
});
btnPlay.addEventListener("click", () => {
  void emitTo("main", "player:remote_control", { type: "togglePlay" });
});
document.getElementById("btn-next")!.addEventListener("click", () => {
  void emitTo("main", "player:remote_control", { type: "next" });
});
btnLike.addEventListener("click", () => {
  void emitTo("main", "player:remote_control", { type: "toggleLike" });
});
btnMute.addEventListener("click", () => {
  void emitTo("main", "player:remote_control", { type: "toggleMute" });
});
btnMix.addEventListener("click", () => {
  void emitTo("main", "player:remote_control", { type: "cycleMixMode" });
});
btnPin.addEventListener("click", () => {
  pinned = !pinned;
  renderShellState();
  void invoke("set_island_pinned", { pinned }).catch(() => {});
});
document.getElementById("btn-open")!.addEventListener("click", () => {
  void invoke("show_main_window").catch(() => {});
});

progressHit.addEventListener("pointerdown", (e) => {
  e.stopPropagation();
  const effDur = sync.duration > 0 ? sync.duration : sync.track?.durationSeconds ?? 0;
  if (effDur <= 0) return;
  progressHit.setPointerCapture(e.pointerId);
  void invoke("set_island_interacting", { interacting: true }).catch(() => {});
  scrubTime = computeProgressSec(e.clientX);
  renderSync();
});
progressHit.addEventListener("pointermove", (e) => {
  if (scrubTime === null) return;
  scrubTime = computeProgressSec(e.clientX);
  renderSync();
});
progressHit.addEventListener("pointerup", (e) => {
  if (scrubTime === null) return;
  const target = computeProgressSec(e.clientX);
  scrubTime = null;
  void invoke("set_island_interacting", { interacting: false }).catch(() => {});
  void emitTo("main", "player:remote_control", { type: "seek", seconds: target });
  renderSync();
});

volHit.addEventListener("pointerdown", (e) => {
  e.stopPropagation();
  volHit.setPointerCapture(e.pointerId);
  void invoke("set_island_interacting", { interacting: true }).catch(() => {});
  volDrag = computeVolume(e.clientX);
  void emitTo("main", "player:remote_control", { type: "setVolume", volume: volDrag });
  renderSync();
});
volHit.addEventListener("pointermove", (e) => {
  if (volDrag === null) return;
  volDrag = computeVolume(e.clientX);
  void emitTo("main", "player:remote_control", { type: "setVolume", volume: volDrag });
  renderSync();
});
volHit.addEventListener("pointerup", () => {
  if (volDrag === null) return;
  volDrag = null;
  void invoke("set_island_interacting", { interacting: false }).catch(() => {});
  renderSync();
});

async function bootstrap() {
  void invoke<string>("get_stream_base_url")
    .then((u) => {
      streamBaseOrigin = u.replace(/\/stream\/?$/, "");
    })
    .catch(() => {});

  void Promise.all([
    invoke<{ activeProvider?: string; themePreference?: string; performanceMode?: string }>("get_config"),
    invoke<{ recommendedMode?: string }>("get_hardware_profile").catch(() => null),
  ])
    .then(([cfg, hw]) => {
      const pref = cfg.themePreference ?? "auto";
      const resolved = pref === "auto" ? normalizeTheme(cfg.activeProvider) : normalizeTheme(pref);
      document.documentElement.setAttribute("data-theme", resolved);
      const pm = cfg.performanceMode ?? "auto";
      const eff = pm === "normal" || pm === "light" ? pm : (hw?.recommendedMode ?? "normal");
      document.documentElement.setAttribute("data-perf", eff === "light" ? "light" : "normal");
    })
    .catch(() => {});

  void invoke<IslandSnapshot>("get_island_state")
    .then((st) => {
      visible = st.visible;
      hovered = st.hovered;
      pinned = st.pinned;
      renderShellState();
    })
    .catch(() => {});

  void emitTo("main", "player:request_sync", null).catch(() => {});

  await listen<IslandSyncState>("player:state_sync", (e) => {
    const next = e.payload;
    const nextId = next.track?.id ?? null;
    if (nextId && prevTrackId !== nextId) {
      prevTrackId = nextId;
      triggerToast();
    } else if (next.isMixing && !prevMixing) {
      triggerToast();
    }
    prevMixing = next.isMixing;
    sync = next;
    renderSync();
  });

  await listen<boolean>("island:hover", (e) => {
    hovered = e.payload;
    renderShellState();
  });

  await listen<boolean>("island:pinned", (e) => {
    pinned = e.payload;
    renderShellState();
  });

  await listen<boolean>("island:visibility", (e) => {
    visible = e.payload;
    renderShellState();
    if (visible) {
      void emitTo("main", "player:request_sync", null).catch(() => {});
    }
  });

  await listen("island:animate_enter", () => {
    visible = true;
    renderShellState();
    void emitTo("main", "player:request_sync", null).catch(() => {});
  });

  await listen<string>("theme:changed", (e) => {
    document.documentElement.setAttribute("data-theme", normalizeTheme(e.payload));
  });

  await listen<string>("perf:changed", (e) => {
    document.documentElement.setAttribute("data-perf", e.payload === "light" ? "light" : "normal");
  });
}

void bootstrap();
