<div align="center">

<img src="./docs/assets/hero-banner.svg" alt="Sonora — Cliente de música nativo para Windows" width="100%" />

<br />

[![Version](https://img.shields.io/badge/Versión-v0.1.4-E11D48?style=for-the-badge&logo=github&logoColor=white)](https://github.com/J7pultra/SonoraMusic/releases/latest)
[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/J7pultra/SonoraMusic/releases)
[![Rust](https://img.shields.io/badge/Rust-Tauri_v2-000000?style=for-the-badge&logo=rust&logoColor=white)](https://tauri.app/)
[![React](https://img.shields.io/badge/React-19-61DAFB?style=for-the-badge&logo=react&logoColor=0A0A0A)](https://react.dev/)

<br />

**Cliente de música nativo para Windows que unifica YouTube Music, Spotify, Apple Music y SoundCloud en una sola interfaz rápida y moderna.**

[⬇️ Descargar Última Versión](https://github.com/J7pultra/SonoraMusic/releases/latest) · [🐛 Reportar Problema](https://github.com/J7pultra/SonoraMusic/issues) · [🏗️ Arquitectura](#-arquitectura)

</div>

<img src="./docs/assets/section-divider.svg" alt="" width="100%" />

## ✨ Qué incluye Sonora

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🎧 Multi-Plataforma Real</h3>
      <ul>
        <li>Cambia al instante entre <b>YouTube Music</b>, <b>Spotify</b>, <b>Apple Music</b> y <b>SoundCloud</b>.</li>
        <li>Compatible con cuentas <b>Free</b> y <b>Premium / Go+</b>.</li>
        <li>Color ambiental dinámico extraído de la portada.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>🎛️ Motor de Audio Dual-Deck</h3>
      <ul>
        <li><b>AutoMix / Modo DJ</b> con transiciones suaves y recorte de silencios.</li>
        <li>Ecualizador de 10 bandas y normalización de volumen.</li>
        <li>Proxy HTTP local (<b>Axum</b>), caché y descifrado JS (<code>rquickjs</code>).</li>
      </ul>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>🧠 Recomendaciones Locales en Vivo</h3>
      <ul>
        <li>Aprende de repeticiones, búsquedas, favoritos y saltos con decaimiento temporal.</li>
        <li><b>Smart Cold-Start</b> desde tu biblioteca al iniciar sesión.</li>
        <li>Mix del Momento, Descubrimiento Diario y Mix DJ Continuo.</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>🏝️ Nativo en Windows</h3>
      <ul>
        <li><b>Dynamic Island</b> flotante acelerada por GPU y sin tirones.</li>
        <li>Letras sincronizadas, modo offline, <b>Discord Rich Presence</b> y SMTC.</li>
        <li>Auto-actualizador con verificación <code>SHA256SUMS.txt</code>.</li>
      </ul>
    </td>
  </tr>
</table>

<img src="./docs/assets/section-divider.svg" alt="" width="100%" />

## 🎵 Compatibilidad por Plataforma

| Plataforma | Cuentas Free | Cuentas Premium | Audio y Funciones |
| :--- | :---: | :---: | :--- |
| **YouTube Music** | ✅ | ✅ | Audio directo hasta 256 kbps AAC/OPUS + sincronización opcional |
| **Spotify** | ✅ | ✅ | 320 kbps Ogg Vorbis (`librespot`) con fallback a 160 kbps OPUS |
| **Apple Music** | ✅ | ✅ | Reproducción oficial vía MusicKit (256 kbps AAC) |
| **SoundCloud** | ✅ | ✅ | Stream Go+ (256 kbps AAC / 128 kbps MP3) con fallback OPUS |

<img src="./docs/assets/section-divider.svg" alt="" width="100%" />

## ⬇️ Instalación (Windows)

1. Abre [**GitHub Releases**](https://github.com/J7pultra/SonoraMusic/releases/latest).
2. Descarga **`Sonora_0.1.4_x64-setup.exe`** (recomendado) o el paquete `.msi`.
3. Ejecuta el instalador y conecta tus cuentas favoritas.

<details>
<summary><b>📋 Novedades recientes</b></summary>

- **v0.1.4:** Fix en playlists de Spotify (`fetchPlaylist`), streaming más estable en `librespot` con fallback y reintento limpio, y Dynamic Island acelerada por GPU.
- **v0.1.3:** Auto-actualizador con verificación SHA-256 y reinicio automático.
- **v0.1.2:** Integración completa de SoundCloud, mejoras de login y barra de versión.

</details>

<img src="./docs/assets/section-divider.svg" alt="" width="100%" />

## 🏗️ Arquitectura

```text
SonoraMusic/
├── src/                  # React 19, TypeScript, Tailwind CSS y Zustand
├── src-island/           # Ventana independiente Dynamic Island (GPU)
├── src-tauri/src/        # Backend nativo en Rust (Tauri v2)
│   ├── audio/            # Proxy HTTP (Axum), caché, rquickjs
│   ├── auth/             # Ventana aislada + firma SAPISIDHASH
│   ├── innertube/        # Cliente YouTube Music + letras
│   ├── providers/        # YouTube Music, Spotify, Apple Music, SoundCloud
│   ├── taste/            # Motor local de gustos & Smart Cold-Start
│   ├── offline/          # Gestor de descargas offline
│   ├── system/           # Dynamic Island, SMTC, tray, hotkeys
│   └── updater.rs        # Auto-updater GitHub Releases + SHA-256
└── scripts/publish_release.ps1
```

## 💻 Desarrollo Local

```powershell
# Requisitos: Node.js 18+, Rust MSVC estable y WebView2
npm install
npm run tauri dev     # Desarrollo (Tauri + Vite)
npm run tauri build   # Instaladores .exe NSIS y .msi

# Checks
npm run build
cd src-tauri && cargo clippy --all-targets -- -D warnings && cargo test
```

<div align="center">
<br />
<img src="./docs/assets/section-divider.svg" alt="" width="100%" />
<sub>Hecho con 🦀 y 🎵 por <b>@J7pultra</b></sub>
</div>
