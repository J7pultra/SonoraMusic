<div align="center">

# Sonora

**Cliente de música nativo para Windows que unifica YouTube Music, Spotify, Apple Music y SoundCloud en una sola interfaz rápida y moderna.**

[![Version](https://img.shields.io/badge/versión-v0.1.4-f43f5e?style=flat-square)](https://github.com/J7pultra/SonoraMusic/releases/latest)
[![Platform](https://img.shields.io/badge/plataforma-Windows%2010%2F11-0078D4?style=flat-square)](https://github.com/J7pultra/SonoraMusic/releases)
[![Stack](https://img.shields.io/badge/stack-Tauri%20v2%20%C2%B7%20Rust%20%C2%B7%20React-18181b?style=flat-square)](#arquitectura)

[Descargar última versión](https://github.com/J7pultra/SonoraMusic/releases/latest) · [Reportar un problema](https://github.com/J7pultra/SonoraMusic/issues)

</div>

---

## Qué incluye Sonora

- **Multi-plataforma en un solo lugar:** Cambia al instante entre **YouTube Music**, **Spotify**, **Apple Music** y **SoundCloud**, compatible tanto con cuentas **gratuitas (Free)** como **Premium / Go+**.
- **Motor de recomendaciones local en vivo:** Aprende automáticamente de lo que completas, repites, buscas, guardas o saltas — con decaimiento temporal, rotación anti-fatiga y **Smart Cold-Start** que construye tus mixes desde tu biblioteca apenas inicias sesión.
- **Mixes automáticos:** *Mix del Momento* (adaptado a la mañana, tarde o noche), *Descubrimiento Diario* y *Mix DJ Continuo*.
- **Motor de audio dual-deck (AutoMix / Modo DJ):** Transiciones suaves, recorte de silencios, ecualizador de 10 bandas y normalización de volumen.
- **Apariencia adaptable:** Modo Claro y Modo Oscuro personalizables tras iniciar sesión, más temas por plataforma y color ambiental dinámico extraído de la portada.
- **Dynamic Island fluida y funciones nativas:** Isla flotante acelerada por GPU (sin tirones ni reflows al expandir), letras sincronizadas en tiempo real, descargas para modo offline, **Discord Rich Presence** y controles multimedia nativos de Windows (SMTC).
- **Actualizaciones automáticas:** Busca nuevas versiones en GitHub Releases, verifica su integridad con `SHA256SUMS.txt` e instala y reinicia automáticamente la aplicación.

---

## Instalación (Windows)

1. Ve a la página de [**Releases**](https://github.com/J7pultra/SonoraMusic/releases/latest).
2. Descarga **`Sonora_0.1.4_x64-setup.exe`** (recomendado) o el paquete `.msi`.
3. Ejecuta el instalador y conecta tu cuenta de **YouTube Music**, **Spotify**, **Apple Music** o **SoundCloud**.

> **Nota:** Sonora comprueba automáticamente si hay nuevas versiones en GitHub Releases y actualiza la aplicación con verificación SHA-256 y reinicio automático.

---

## Compatibilidad por plataforma y plan

| Plataforma | Cuentas Free | Cuentas Premium | Audio y funciones |
| :--- | :---: | :---: | :--- |
| **YouTube Music** | Sí | Sí | Audio directo (hasta 256 kbps AAC/OPUS en Premium) + sincronización opcional de historial |
| **Spotify** | Sí | Sí | Stream 320 kbps Ogg Vorbis en Premium (`librespot`) con fallback automático a 160 kbps OPUS |
| **Apple Music** | Sí | Sí | Reproducción oficial vía MusicKit (256 kbps AAC) en Premium / catálogo y biblioteca |
| **SoundCloud** | Sí | Sí | Stream Go+ (256 kbps AAC / 128 kbps MP3) con fallback automático a 160 kbps OPUS |

---

## Novedades recientes

- **v0.1.4:** Corrección en carga de playlists de Spotify (`fetchPlaylist`), streaming más estable y coalescido en Spotify Premium (`librespot`) con fallback limpio y reintento de audio, y optimización GPU de la Dynamic Island para animaciones fluidas sin tirones.
- **v0.1.3:** Actualización automática con verificación de hash e instalación con reinicio.
- **v0.1.2:** Integración completa de SoundCloud, mejoras de inicio de sesión y barra de versión.

---

## Arquitectura

```text
sonora-ytm/
├── src/                  # Frontend en React 19, TypeScript, Tailwind CSS y Zustand
│   ├── components/       # Reproductor, Dynamic Island bridge, UpdateModal, AppearanceModal
│   ├── store/            # Estado de biblioteca, reproductor, offline y tema
│   └── views/            # Inicio personalizado, Búsqueda, Biblioteca, Ajustes, Dynamic Island, Onboarding
├── src-island/           # Entrada dedicada de la ventana independiente de Dynamic Island
├── src-tauri/src/        # Backend nativo en Rust (Tauri v2)
│   ├── audio/            # Proxy HTTP local (Axum), caché, descifrado JS (rquickjs)
│   ├── auth/             # Ventana aislada de login y firma SAPISIDHASH
│   ├── innertube/        # Cliente y parsers de YouTube Music + letras
│   ├── providers/        # Integraciones de YouTube Music, Spotify, Apple Music y SoundCloud
│   ├── taste/            # Motor local de gustos, descubrimiento y Smart Cold-Start
│   ├── offline/          # Gestor de descargas y almacenamiento offline
│   ├── system/           # Dynamic Island, SMTC de Windows, bandeja, atajos globales y hardware
│   └── updater.rs        # Auto-actualizador por GitHub Releases + verificación SHA-256
└── scripts/
    └── publish_release.ps1  # Script automatizado para compilar, firmar hashes y publicar releases
```

---

## Desarrollo local

### Requisitos
- **Node.js** 18+ y **npm**
- **Rust** (toolchain estable MSVC en Windows) y **WebView2**

### Comandos principales

```powershell
# Instalar dependencias del frontend
npm install

# Ejecutar en modo desarrollo (Tauri + Vite)
npm run tauri dev

# Compilar instaladores de producción (.exe NSIS y .msi)
npm run tauri build
```

### Verificación y tests

```powershell
# Frontend
npm run build

# Backend Rust
cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo test
```

