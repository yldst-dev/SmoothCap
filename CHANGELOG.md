# Changelog

All notable changes to SmoothCap are documented in this file.

## [1.0.0] - 2026-12-24

### Added
- 4-layer Clean Architecture Rust workspace (`smoothcap-domain`, `smoothcap-mux`, `smoothcap-engine`, `smoothcap-platform`, `smoothcap-hook-win`, `smoothcap-vk-layer`, `smoothcap-app`).
- High-frame-rate capture presets (`60 / 120 / 240 FPS` and custom up to `360 Hz`) and full resolution presets (`Native`, `4K`, `1440p`, `1080p`, ultrawide, `720p`, `8K`).
- Hardware-accelerated capture and encoding pipelines for macOS (`ScreenCaptureKit` + `Metal` + `VideoToolbox` + `AudioToolbox`), Windows (`WGC` + `NVENC`/`AMF`/`QSV` + `Media Foundation` + `smoothcap-hook-win`), and Linux (`Vulkan` implicit layer + DRM display probing).
- Crash-safe fragmented MP4 (`fMP4`) video and multi-track AAC audio muxer with quick clip trimming.
- Toggleable Instant Replay memory ring buffer (`30s` to `5m`).
- Native GPUI desktop interface modeled after professional post-production docked workspaces with neutral matte panels, Spectrum Blue controls, live timecode, and 12-segment broadcast LED peak meters.
- Automated GitHub Actions CI and multi-OS release build pipeline for macOS, Windows, and Linux.
