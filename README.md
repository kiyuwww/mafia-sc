# Onyx

<p align="center">
  <img src="https://github.com/user-attachments/assets/0eaf07df-4b2a-4310-9a93-49c9aca96fda" alt="Onyx" width="760" />
</p>

A native SoundCloud desktop client for Windows written in Rust, built on Windows APIs (Win32, Direct2D, DirectWrite, DXGI, WASAPI, WinHTTP, SMTC, DPAPI) and Microsoft Edge WebView2.

---

## Architecture

Onyx is structured around a custom Win32 message loop, hardware-accelerated UI rendering, and a dedicated audio engine. SoundCloud API requests are executed directly over WinHTTP, while operations requiring a browser context (authentication and select site interactions) are delegated to an isolated Microsoft Edge WebView2 instance.

### Core Subsystems

* **Audio Engine:** WASAPI playback with AAC decoding via `symphonia`, ring buffering, next-track preloading, queue management, repeat modes, and shuffle.
* **Graphics & UI:** Hardware-accelerated rendering via Direct2D, DirectWrite, and DXGI, featuring spring-based animation interpolation, vector SVG icons, and two-tier cover art caching (GPU memory and disk).
* **Networking & API:** HTTPS communication with `api-v2.soundcloud.com` through WinHTTP with HTTP/2 support, gzip/deflate compression, configurable timeouts, and response size limits.
* **Authentication & Security:** Sign-in and session renewal executed in a dedicated child process (`--login`, `--renew`) via Microsoft Edge WebView2. Session tokens are encrypted locally using Windows DPAPI (`CryptProtectData` / `CryptUnprotectData`).
* **Windows Integration:** System media overlay and hardware media key support via System Media Transport Controls (SMTC), configurable global hotkeys (including `MOUSE_4` and `MOUSE_5`), and per-monitor DPI awareness (`DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`).

---

## Source Structure

### Core & UI

| File | Description |
| --- | --- |
| `src/main.rs` | Entry point, DPI awareness setup, `--login`/`--renew` flag handling, and main window initialization. |
| `src/window.rs` | Win32 window loop, system message dispatch, window state management, and redraw scheduling. |
| `src/app.rs` | Application state, routing (`Home`, `Feed`, `Likes`, `Library`, `Following`, `History`, `Find`, `Set`, `User`, `Settings`), and event handling. |
| `src/views.rs` | Layout and rendering logic for views, track lists, playlists, and user profiles. |
| `src/gfx.rs` | Wrappers over Direct2D, DirectWrite, Direct3D 11, and DXGI for primitive and text rendering. |
| `src/ui.rs` | Core interaction primitives, hover/click state handling, scrolling, and spring animations (`Spring`). |
| `src/tone.rs` | Color palette definitions and procedural background noise generation. |
| `src/icons.rs` | Vector icon definitions (SVG paths). |
| `src/images.rs` | Asynchronous image fetching, decoding, and caching for artwork and blurred backgrounds (GPU and disk budgets). |
| `src/field.rs` | Text input control with selection, caret navigation, and clipboard support. |

### Playback, Web & API

| File | Description |
| --- | --- |
| `src/player.rs` | Audio playback engine, queue handling, AAC decoding, and WASAPI output. |
| `src/api.rs` | SoundCloud API v2 client, data models, URL parsing, and error classification. |
| `src/net.rs` | Low-level HTTP client built on WinHTTP. |
| `src/store.rs` | Application state persistence and session token encryption via Windows DPAPI. |
| `src/login.rs` | WebView2-based authentication and cookie renewal flow. |
| `src/web.rs` | Embedded WebView2 controller for background interactions with SoundCloud pages. |
| `src/player.html` | Embedded host page for the SoundCloud widget inside WebView2. |
| `src/press.js` | Script automating like and follow button interactions in the SoundCloud DOM. |

### System Integration

| File | Description |
| --- | --- |
| `src/hotkeys.rs` | Global keyboard and mouse hotkey capture and binding management. |
| `src/settings.rs` | Hotkey configuration interface and conflict resolution logic. |
| `src/smtc.rs` | Integration with Windows System Media Transport Controls. |

---

## Requirements & Usage

### System Requirements

* **OS:** Windows 10 or Windows 11.
* **Runtime Dependencies:** Microsoft Edge WebView2 Runtime (preinstalled on Windows 11; required for authentication and background page operations).
* **Audio:** Active Windows audio output device (WASAPI).
* **Build Toolchain:** Rust (`cargo`) and Windows SDK (Win32 / DirectX headers and libraries).

### Command-Line Arguments

* `--login` — Opens the SoundCloud sign-in window and stores the encrypted session.
* `--renew` — Renews the existing session via WebView2.

### Data Storage

Configuration, playback state, image cache, and the encrypted session are stored under `%LOCALAPPDATA%\Onyx`. This directory can be overridden using the `ONYX_DATA` environment variable.

---

## Disclaimer

Onyx is an unofficial third-party client and is not affiliated with SoundCloud. API behavior, playback availability, and authentication are subject to changes on SoundCloud's side.
```[cite: 3]
