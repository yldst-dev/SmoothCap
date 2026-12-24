<div align="center">
  <img src="crates/smoothcap-app/assets/app-icon.svg" alt="SmoothCap Logo" width="84" height="84" />
  <h1>SmoothCap</h1>
  <p><strong>Zero-Copy High-FPS Cross-Platform Game Screen Recorder</strong></p>
  <p>Built with Rust, GPUI, and GPUI Kit in a 4-layer Clean Architecture.</p>
  <p>
    <img src="https://img.shields.io/badge/Rust-1.100%2B-orange?style=flat-square" alt="Rust 1.100+" />
    <img src="https://img.shields.io/badge/UI-GPUI%20%2B%20GPUI%20Kit-2680EB?style=flat-square" alt="GPUI" />
    <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux-2e2e2e?style=flat-square" alt="Platforms" />
    <img src="https://img.shields.io/badge/License-MIT-2d9d78?style=flat-square" alt="MIT License" />
  </p>
</div>

---

<div align="center">
  <img src="docs/screenshots/capture.png" alt="SmoothCap Capture Workspace" width="880" />
</div>

SmoothCap is a native desktop game screen recorder engineered for ultra-smooth `60 / 120 / 240 FPS` (and custom up to `360 Hz`) capture with minimal CPU and GPU overhead. Designed around a shadowless matte docked workspace inspired by professional post-production tools, SmoothCap delivers hardware-accelerated capture, multi-track AAC audio mixing, crash-safe fragmented MP4 muxing, an instant replay memory ring buffer, and low-level game hook modules across macOS, Windows, and Linux.

---

## Interface Overview

<table>
  <tr>
    <td width="50%">
      <img src="docs/screenshots/library.png" alt="SmoothCap Media Library" />
      <p align="center"><sub>Media Library with quick preview, 10-second trim, and clip management</sub></p>
    </td>
    <td width="50%">
      <img src="docs/screenshots/settings.png" alt="SmoothCap Preferences" />
      <p align="center"><sub>Preferences for capture engine, custom Hz, rate control, pacing, and multi-track audio</sub></p>
    </td>
  </tr>
</table>

---

## Key Features

- **Multi-Monitor Selection**: Enumerate and switch between connected displays across macOS (`ScreenCaptureKit` display IDs), Windows (`HMONITOR` / `\\.\DISPLAYx` across WGC and DXGI), and Linux (`xrandr` / DRM connectors) with automatic hot-plug detection and per-monitor native resolution & bitrate scaling.
- **High-Frame-Rate Capture**: Native `60`, `120`, and `240 FPS` presets plus custom refresh targets (`30 / 60 / 120 / 144 / 165 / 240 / 360 Hz`) with CFR/VFR frame pacing.
- **Full Resolution & Bitrate Control**: Native display, `4K`, `1440p`, `1080p`, ultrawide (`3440x1440`, `5120x1440`), `2560x1600`, `720p`, and `8K` presets with `VBR`, `CBR`, and `CQP` rate control.
- **Zero-Copy Hardware Pipelines**:
  - **macOS (Apple Silicon & Intel)**: `ScreenCaptureKit` (`IOSurface`) + `Metal` + `VideoToolbox` (`HEVC` / `H.264`) + `AudioToolbox` AAC encoding.
  - **Windows**: `Windows Graphics Capture` (`ID3D11Texture2D`) + `NVIDIA NVENC`, `AMD AMF`, `Intel QSV` (`AV1` / `HEVC` / `H.264`) + `Media Foundation` AAC + optional `smoothcap-hook-win` DX11/DX12/Vulkan Present hook DLL.
  - **Linux**: `Vulkan` DMA-BUF implicit capture layer (`VK_LAYER_SMOOTHCAP_capture`) + DRM display probing + `VA-API` / `NVENC` hardware pipeline.
- **Multi-Track Audio & Broadcast Peak Meters**: Simultaneous system audio and microphone capture with independent gain sliders, mute toggles, 12-segment green/amber/clip-red LED peak meters, and separated or mixed AAC tracks in MP4.
- **Instant Replay RAM Ring Buffer**: Toggleable in-memory GOP-aligned replay buffer (`30s` to `5m`) that saves highlights on demand without continuous disk writes.
- **Crash-Safe Fragmented MP4 Muxing**: Native Rust `fMP4` muxer (`moov` + `moof`/`mdat` fragments) ensures recordings remain playable even if interrupted unexpectedly.
- **macOS Top Menu Bar & Status Bar Controls**: Control recording, screenshots, instant replay, output folder, and window focus directly from the macOS status bar (`NSStatusBar`) with live `REC` timecode or the native application menu bar.

---

## Architecture

SmoothCap strictly separates business rules, recording orchestration, container muxing, OS hardware adapters, and the GPUI presentation layer into 7 workspace crates.

```mermaid
flowchart LR
    App["smoothcap-app\n(GPUI + GPUI Kit UI)"] --> Engine["smoothcap-engine\n(Controller, Pacer, Audio, Replay)"]
    Engine --> Domain["smoothcap-domain\n(Models, Config, Traits)"]
    Engine --> Mux["smoothcap-mux\n(Fragmented MP4 Muxer)"]
    App --> Platform["smoothcap-platform\n(macOS / Windows / Linux Adapters)"]
    Platform --> Domain
    Platform --> WinHook["smoothcap-hook-win\n(DX11 / DX12 / Vulkan Hook DLL)"]
    Platform --> VkLayer["smoothcap-vk-layer\n(Linux Vulkan Implicit Layer)"]
```

| Crate | Responsibility |
| --- | --- |
| `crates/smoothcap-domain` | Domain models, presets, bitrate bounds, configuration, telemetry, and platform trait ports |
| `crates/smoothcap-mux` | Crash-safe fragmented MP4 (`fMP4`) video + multi-track AAC audio muxer and MP4 trimmer |
| `crates/smoothcap-engine` | Recording lifecycle controller, frame pacer, real-time audio mixer, and replay RAM ring buffer |
| `crates/smoothcap-platform` | OS capture, hardware encoders, global hotkeys, display discovery, and native file/folder integration |
| `crates/smoothcap-hook-win` | Windows low-level DX11/DX12/Vulkan Present hook DLL and shared-memory ring buffer |
| `crates/smoothcap-vk-layer` | Linux Vulkan implicit capture layer (`VK_LAYER_SMOOTHCAP_capture`) for zero-copy DMA-BUF capture |
| `crates/smoothcap-app` | GPUI desktop application, Adobe-inspired dark matte docked theme, and views |

---

## Download & Installation

Pre-built release binaries are published automatically via GitHub Actions on the **Releases** page with `SHA256SUMS.txt` checksum verification.

| Platform | Package | Contents |
| --- | --- | --- |
| **macOS (Apple Silicon)** | `SmoothCap-vX.Y.Z-macos-arm64.dmg` / `.zip` | Single `SmoothCap.app` bundle (Metal + ScreenCaptureKit + VideoToolbox) |
| **Windows (x64)** | `SmoothCap-vX.Y.Z-windows-x64.exe` / `.zip` | Single self-contained `SmoothCap.exe` (embedded app icon, WGC + NVENC/AMF/QSV + optional hook module) |
| **Linux (x64)** | `SmoothCap-vX.Y.Z-linux-x64.tar.gz` | Single self-contained `SmoothCap` executable (embedded app icon and optional Vulkan layer) |

### macOS First Launch Note

Release builds are ad-hoc signed rather than notarized with a paid Apple Developer certificate. If macOS Gatekeeper blocks the first launch after dragging `SmoothCap.app` into `/Applications`, remove the quarantine attribute once:

```bash
xattr -cr /Applications/SmoothCap.app
```

Grant **Screen Recording** and **Microphone** permissions in System Settings when prompted so SmoothCap can capture video and system/mic audio.

---

## Building from Source

### Prerequisites

- **Rust**: `1.100.1` (installed automatically via `rust-toolchain.toml`)
- **macOS**: Xcode Command Line Tools (`macOS 14.0+`)
- **Windows**: Visual Studio 2022 Build Tools (Desktop development with C++)
- **Linux (Ubuntu / Debian)**:

```bash
sudo apt-get update && sudo apt-get install -y \
  pkg-config cmake \
  libfontconfig1-dev libfreetype-dev \
  libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-shm0-dev libxcb-randr0-dev \
  libx11-dev libwayland-dev libvulkan-dev \
  libssl-dev libdbus-1-dev libasound2-dev
```

### Compile & Run

```bash
cargo build --release --bin smoothcap
./target/release/smoothcap
```

### Verify Lint & Tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## Default Keyboard Shortcuts

| Action | Shortcut |
| --- | --- |
| Start / Stop Recording | `Alt + F9` |
| Save Instant Replay | `Alt + F10` |
| Capture Screenshot | `Alt + F1` |

---

## Documentation & Policies

- [Changelog](CHANGELOG.md)
- [Contributing Guide](CONTRIBUTING.md)
- [Security Policy](SECURITY.md)
- [MIT License](LICENSE)
