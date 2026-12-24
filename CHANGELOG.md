# Changelog

All notable changes to SmoothCap are documented in this file.

## [1.0.4] - 2026-12-25

### Fixed
- Fixed Windows exclusive-fullscreen recording freeze on OpenGL and legacy DirectX games (such as `osu!`) by preferring DXGI Desktop Duplication in `Auto` SDR mode with automatic WGC fallback for HDR and cross-adapter monitors.
- Eliminated D3D11 multithread lock contention between `IDXGIOutputDuplication::AcquireNextFrame` and NVENC/VideoProcessor by isolating Desktop Duplication on a dedicated same-adapter D3D11 device with a zero-copy cross-device shared texture ring (restoring full 240 FPS capture/encode throughput).
- Added automatic DXGI Desktop Duplication recovery across display mode/resolution switches (`DXGI_ERROR_ACCESS_LOST`, `DXGI_ERROR_INVALID_CALL`, `E_ACCESSDENIED`) and GPU device-removed (TDR) resets using a fresh DXGI factory.
- Added DXGI hardware cursor compositing (`MONOCHROME`, `COLOR`, and `MASKED_COLOR`) when `capture_cursor` is enabled, plus dedicated cross-device snapshot textures and backpressure ring guards to prevent tearing during high-FPS recording and in-recording screenshots.
- Added OpenGL and DirectX 9 process graphics API detection, `hdr_passthrough` replay pipeline restart handling, and error toast notifications when global hotkey commands fail.

## [1.0.3] - 2026-12-24

### Added
- macOS top-right status bar (`NSStatusBar`) icon with live recording timecode indicator (`REC HH:MM:SS`) and quick-control dropdown menu for recording, screenshots, replay buffer, output folder, window focus, and quit.
- macOS native application menu bar (`SmoothCap`, `캡처`, `화면`, `창`) with keyboard shortcuts and real-time recording/replay state synchronization.

## [1.0.2] - 2026-12-24

### Added
- Multi-monitor display selection across macOS, Windows, and Linux with live display hot-plug refresh and manual refresh button in the capture inspector.
- macOS `CGGetActiveDisplayList` + `SCDisplay` ID matching for targeted multi-monitor recording and screenshots.
- Windows stable `\\.\DISPLAYx` monitor resolution across both Windows Graphics Capture (`HMONITOR`) and DXGI Desktop Duplication (with automatic WGC fallback for cross-adapter monitors).
- Linux multi-monitor discovery via `xrandr --query` and `/sys/class/drm` sysfs connector probing.
- Dynamic `Native` resolution, bitrate bounds, and workspace status bar metrics synced to the selected monitor.

### Fixed
- Fixed macOS startup panic (`platform ivar is missing`) caused by initializing `NSApplication` before `gpui_kit::application()` created `GPUIApplication`.

## [1.0.1] - 2026-12-24

### Changed
- Improved Windows runtime stability, encoder pipeline, single-file packaging, embedded app icon, and Pretendard typography.
- Upgraded GitHub Actions workflows to Node 24 compatible action versions.

## [1.0.0] - 2026-12-24

### Added
- 4-layer Clean Architecture Rust workspace (`smoothcap-domain`, `smoothcap-mux`, `smoothcap-engine`, `smoothcap-platform`, `smoothcap-hook-win`, `smoothcap-vk-layer`, `smoothcap-app`).
- High-frame-rate capture presets (`60 / 120 / 240 FPS` and custom up to `360 Hz`) and full resolution presets (`Native`, `4K`, `1440p`, `1080p`, ultrawide, `720p`, `8K`).
- Hardware-accelerated capture and encoding pipelines for macOS (`ScreenCaptureKit` + `Metal` + `VideoToolbox` + `AudioToolbox`), Windows (`WGC` + `NVENC`/`AMF`/`QSV` + `Media Foundation` + `smoothcap-hook-win`), and Linux (`Vulkan` implicit layer + DRM display probing).
- Crash-safe fragmented MP4 (`fMP4`) video and multi-track AAC audio muxer with quick clip trimming.
- Toggleable Instant Replay memory ring buffer (`30s` to `5m`).
- Native GPUI desktop interface modeled after professional post-production docked workspaces with neutral matte panels, Spectrum Blue controls, live timecode, and 12-segment broadcast LED peak meters.
- Automated GitHub Actions CI and multi-OS release build pipeline for macOS, Windows, and Linux.
