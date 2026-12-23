use crate::statvfs_free_bytes;
use libloading::Library;
use smoothcap_domain::{
    AudioCodec, AudioEncoderSession, AudioEncoderStartParams, CaptureBackendKind, CaptureSession,
    CaptureSourceInfo, CaptureStartParams, CapturedFrame, DetectedGame, DomainError,
    EncodedAudioPacket, EncodedVideoPacket, EncoderBackendKind, EncoderProfile, EncoderStartParams,
    FrameSurfacePayload, HardwareCapabilities, NativeGpuHandleKind, PermissionStatus, PixelFormat,
    PlatformAdapter, VideoCodec, VideoEncoderSession,
};
use smoothcap_vk_layer::default_ipc_socket_path;
use smoothcap_vk_layer::unix_ipc::VulkanDmaBufReceiver;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct LinuxGpuInventory {
    has_nvidia: bool,
    has_amd_radeon: bool,
    has_intel: bool,
    gpu_name: String,
    render_node: PathBuf,
}

pub struct LinuxPlatformAdapter {
    is_wayland: bool,
    gpu: LinuxGpuInventory,
    has_nvenc: bool,
    has_vaapi: bool,
    native_width: u32,
    native_height: u32,
    max_hz: u32,
}

impl LinuxPlatformAdapter {
    pub fn new() -> Self {
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let has_nvenc = unsafe { Library::new("libnvidia-encode.so.1").is_ok() };
        let has_vaapi = unsafe { Library::new("libva.so.2").is_ok() };
        let gpu = probe_linux_gpus(has_nvenc, has_vaapi);
        let (native_width, native_height, max_hz) = probe_linux_primary_display();
        Self {
            is_wayland,
            gpu,
            has_nvenc,
            has_vaapi,
            native_width,
            native_height,
            max_hz,
        }
    }
}

impl Default for LinuxPlatformAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformAdapter for LinuxPlatformAdapter {
    fn probe_capabilities(&self) -> HardwareCapabilities {
        let mut encoders = Vec::new();
        if self.gpu.has_nvidia || self.has_nvenc {
            encoders.push(EncoderProfile {
                id: "linux-nvenc-av1".to_string(),
                display_name: "NVIDIA NVENC AV1".to_string(),
                backend: EncoderBackendKind::NvidiaNvenc,
                codec: VideoCodec::Av1,
                hardware_accelerated: true,
                supports_split_frame: true,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "linux-nvenc-hevc".to_string(),
                display_name: "NVIDIA NVENC HEVC".to_string(),
                backend: EncoderBackendKind::NvidiaNvenc,
                codec: VideoCodec::Hevc,
                hardware_accelerated: true,
                supports_split_frame: true,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "linux-nvenc-h264".to_string(),
                display_name: "NVIDIA NVENC H.264".to_string(),
                backend: EncoderBackendKind::NvidiaNvenc,
                codec: VideoCodec::H264,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 4096,
                max_height: 4096,
                max_fps: 240,
            });
        }
        if self.gpu.has_amd_radeon || self.has_vaapi {
            let vendor_prefix = if self.gpu.has_amd_radeon {
                "AMD Radeon VA-API"
            } else if self.gpu.has_intel {
                "Intel VA-API"
            } else {
                "VA-API"
            };
            encoders.push(EncoderProfile {
                id: "linux-vaapi-av1".to_string(),
                display_name: format!("{vendor_prefix} AV1"),
                backend: EncoderBackendKind::LinuxVaapi,
                codec: VideoCodec::Av1,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "linux-vaapi-hevc".to_string(),
                display_name: format!("{vendor_prefix} HEVC"),
                backend: EncoderBackendKind::LinuxVaapi,
                codec: VideoCodec::Hevc,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "linux-vaapi-h264".to_string(),
                display_name: format!("{vendor_prefix} H.264"),
                backend: EncoderBackendKind::LinuxVaapi,
                codec: VideoCodec::H264,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 4096,
                max_height: 4096,
                max_fps: 240,
            });
        }
        if encoders.is_empty() {
            encoders.push(EncoderProfile {
                id: "linux-vaapi-default".to_string(),
                display_name: "Linux VA-API HEVC".to_string(),
                backend: EncoderBackendKind::LinuxVaapi,
                codec: VideoCodec::Hevc,
                hardware_accelerated: false,
                supports_split_frame: false,
                max_width: 3840,
                max_height: 2160,
                max_fps: 120,
            });
        }

        let mut modes = vec![
            CaptureBackendKind::Auto,
            CaptureBackendKind::LinuxPipeWireDmaBuf,
            CaptureBackendKind::LinuxVulkanLayer,
        ];
        if !self.is_wayland {
            modes.push(CaptureBackendKind::LinuxX11);
        }

        let available_sources = probe_linux_displays();
        let (native_width, native_height, max_display_hz) = available_sources
            .first()
            .map(|d| (d.width, d.height, d.refresh_hz))
            .unwrap_or((self.native_width, self.native_height, self.max_hz));

        HardwareCapabilities {
            os_name: if self.is_wayland {
                "Linux Wayland".to_string()
            } else {
                "Linux X11".to_string()
            },
            gpu_name: self.gpu.gpu_name.clone(),
            available_encoders: encoders,
            available_capture_modes: modes,
            available_sources,
            mic_devices: Vec::new(),
            max_display_hz,
            native_width,
            native_height,
            permissions: PermissionStatus::default(),
        }
    }

    fn list_displays(&self) -> Vec<CaptureSourceInfo> {
        probe_linux_displays()
    }

    fn detect_active_game(&self) -> Option<DetectedGame> {
        let proc_dir = std::fs::read_dir("/proc").ok()?;
        for entry in proc_dir.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else {
                continue;
            };
            let trimmed = comm.trim();
            if trimmed.contains("gamescope") || trimmed.ends_with(".exe") {
                return Some(DetectedGame {
                    process_name: trimmed.to_string(),
                    display_title: trimmed.trim_end_matches(".exe").to_string(),
                    pid,
                    width: self.native_width,
                    height: self.native_height,
                    refresh_hz: self.max_hz,
                    graphics_api: "Vulkan".to_string(),
                    anti_cheat_detected: None,
                });
            }
        }
        None
    }

    fn check_permissions(&self) -> PermissionStatus {
        PermissionStatus::default()
    }

    fn request_permissions(&self) -> Result<PermissionStatus, DomainError> {
        Ok(PermissionStatus::default())
    }

    fn start_capture(
        &self,
        params: CaptureStartParams,
    ) -> Result<Box<dyn CaptureSession>, DomainError> {
        if params.mode == CaptureBackendKind::LinuxVulkanLayer && params.allow_low_level_hook {
            let _ = crate::ensure_linux_vk_layer_available();
            let rx = VulkanDmaBufReceiver::bind(default_ipc_socket_path())?;
            return Ok(Box::new(LinuxVulkanLayerSession {
                receiver: rx,
                held_fd: None,
                selected_display: params
                    .source_id
                    .as_deref()
                    .and_then(|id| id.strip_prefix("linux-display:"))
                    .map(str::to_string),
            }));
        }
        Err(DomainError::UnsupportedHardware(
            "Linux PipeWire 화면 캡처는 현재 개발 중입니다. Vulkan 레이어 캡처 또는 macOS 및 Windows 환경을 사용해 주십시오".to_string(),
        ))
    }

    fn create_encoder(
        &self,
        params: EncoderStartParams,
    ) -> Result<Box<dyn VideoEncoderSession>, DomainError> {
        LinuxHardwareEncoderSession::new(params, self.gpu.render_node.clone())
            .map(|enc| Box::new(enc) as Box<dyn VideoEncoderSession>)
    }

    fn create_audio_encoder(
        &self,
        params: AudioEncoderStartParams,
    ) -> Result<Box<dyn AudioEncoderSession>, DomainError> {
        Ok(Box::new(LinuxPcm16AudioEncoder::new(params)))
    }

    fn default_output_dir(&self) -> PathBuf {
        dirs::video_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Videos")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("SmoothCap")
    }

    fn disk_free_bytes(&self, path: &Path) -> u64 {
        statvfs_free_bytes(path)
    }

    fn open_in_file_manager(&self, path: &Path) -> Result<(), DomainError> {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        Ok(())
    }

    fn process_memory_mb(&self) -> f32 {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:")
                    && let Some(kb) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<f32>().ok())
                {
                    return kb / 1024.0;
                }
            }
        }
        34.0
    }

    fn gpu_encode_utilization_percent(&self) -> f32 {
        0.5
    }
}

struct LinuxVulkanLayerSession {
    receiver: VulkanDmaBufReceiver,
    held_fd: Option<std::os::unix::io::RawFd>,
    selected_display: Option<String>,
}

impl LinuxVulkanLayerSession {
    fn replace_fd(&mut self, next_fd: Option<std::os::unix::io::RawFd>) {
        if let Some(prev) = self.held_fd.replace(next_fd.unwrap_or(-1))
            && prev >= 0
        {
            unsafe {
                libc::close(prev);
            }
        }
        if next_fd.is_none() {
            self.held_fd = None;
        }
    }
}

impl Drop for LinuxVulkanLayerSession {
    fn drop(&mut self) {
        self.replace_fd(None);
    }
}

impl CaptureSession for LinuxVulkanLayerSession {
    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>, DomainError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        while Instant::now() < deadline {
            if let Some((desc, fd_opt)) = self.receiver.poll_frame()? {
                self.replace_fd(fd_opt);
                return Ok(Some(CapturedFrame {
                    width: desc.width,
                    height: desc.height,
                    format: PixelFormat::Bgra8,
                    pts_us: desc.pts_ns / 1000,
                    capture_latency_us: 400,
                    payload: FrameSurfacePayload::ZeroCopyGpuHandle {
                        kind: NativeGpuHandleKind::LinuxDmaBufFd,
                        raw_handle: fd_opt.map(|f| f as u64).unwrap_or(desc.shared_handle),
                        modifier: desc.drm_modifier,
                        stride: desc.stride,
                    },
                }));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(None)
    }

    fn latest_screenshot_bgra(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, DomainError> {
        Ok(None)
    }

    fn active_engine_label(&self) -> String {
        match &self.selected_display {
            Some(disp) if disp != "default" => format!("Vulkan Layer ({disp})"),
            _ => "Vulkan Layer (DMA-BUF)".to_string(),
        }
    }

    fn stop(&mut self) {
        self.replace_fd(None);
    }
}

struct LinuxHardwareEncoderSession {
    params: EncoderStartParams,
    _render_node: PathBuf,
}

impl LinuxHardwareEncoderSession {
    fn new(params: EncoderStartParams, render_node: PathBuf) -> Result<Self, DomainError> {
        let _ = (params, render_node);
        Err(DomainError::UnsupportedHardware(
            "Linux NVENC 및 VA-API 하드웨어 비디오 인코더 파이프라인은 현재 개발 중입니다"
                .to_string(),
        ))
    }
}

impl VideoEncoderSession for LinuxHardwareEncoderSession {
    fn encode_frame(
        &mut self,
        _frame: &CapturedFrame,
        _force_keyframe: bool,
    ) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        Ok(Vec::new())
    }

    fn flush(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        Ok(Vec::new())
    }

    fn active_backend_label(&self) -> String {
        self.params.profile.display_name.clone()
    }
}

fn probe_linux_primary_display() -> (u32, u32, u32) {
    probe_linux_displays()
        .first()
        .map(|d| (d.width, d.height, d.refresh_hz))
        .unwrap_or((1920, 1080, 60))
}

fn probe_linux_displays() -> Vec<CaptureSourceInfo> {
    if let Ok(output) = std::process::Command::new("xrandr").arg("--query").output()
        && output.status.success()
    {
        let parsed = parse_xrandr_monitors(&String::from_utf8_lossy(&output.stdout));
        if !parsed.is_empty() {
            return parsed;
        }
    }
    let drm = probe_drm_sysfs_displays();
    if !drm.is_empty() {
        return drm;
    }
    vec![CaptureSourceInfo {
        id: "linux-display:default".to_string(),
        title: "모니터 1 (주 모니터)  1920x1080 60Hz".to_string(),
        is_display: true,
        width: 1920,
        height: 1080,
        refresh_hz: 60,
    }]
}

fn parse_xrandr_monitors(text: &str) -> Vec<CaptureSourceInfo> {
    struct RawOutput {
        connector: String,
        is_primary: bool,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        refresh_hz: u32,
    }

    let mut raw_list: Vec<RawOutput> = Vec::new();
    let mut current: Option<RawOutput> = None;

    for line in text.lines() {
        if !line.starts_with(' ') && !line.starts_with('\t') {
            if let Some(prev) = current.take() {
                raw_list.push(prev);
            }
            let tokens: Vec<&str> = line.split_whitespace().collect();
            if tokens.len() >= 2 && tokens[1] == "connected" {
                let connector = tokens[0].to_string();
                let is_primary = tokens.contains(&"primary");
                let mut width = 0u32;
                let mut height = 0u32;
                let mut x = 0i32;
                let mut y = 0i32;
                for tok in &tokens[2..] {
                    if let Some((wh, coords)) = tok.split_once('+')
                        && let Some((w_str, h_str)) = wh.split_once('x')
                        && let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>())
                        && w >= 320
                        && h >= 240
                    {
                        width = w;
                        height = h;
                        let mut parts = coords.split('+');
                        if let Some(xs) = parts.next().and_then(|s| s.parse::<i32>().ok()) {
                            x = xs;
                        }
                        if let Some(ys) = parts.next().and_then(|s| s.parse::<i32>().ok()) {
                            y = ys;
                        }
                        break;
                    }
                }
                if width >= 320 && height >= 240 {
                    current = Some(RawOutput {
                        connector,
                        is_primary,
                        x,
                        y,
                        width,
                        height,
                        refresh_hz: 60,
                    });
                }
            }
        } else if let Some(cur) = current.as_mut() {
            for tok in line.split_whitespace().skip(1) {
                if tok.contains('*') {
                    let cleaned: String = tok
                        .chars()
                        .take_while(|c| c.is_ascii_digit() || *c == '.')
                        .collect();
                    if let Ok(hz) = cleaned.parse::<f32>()
                        && hz >= 24.0
                    {
                        cur.refresh_hz = hz.round() as u32;
                    }
                }
            }
        }
    }
    if let Some(prev) = current.take() {
        raw_list.push(prev);
    }

    raw_list.sort_by(|a, b| {
        (!a.is_primary)
            .cmp(&(!b.is_primary))
            .then_with(|| a.x.cmp(&b.x))
            .then_with(|| a.y.cmp(&b.y))
            .then_with(|| a.connector.cmp(&b.connector))
    });

    raw_list
        .into_iter()
        .enumerate()
        .map(|(idx, out)| {
            let title = if out.is_primary || idx == 0 {
                format!(
                    "모니터 {} ({} / 주 모니터)  {}x{} {}Hz",
                    idx + 1,
                    out.connector,
                    out.width,
                    out.height,
                    out.refresh_hz
                )
            } else {
                format!(
                    "모니터 {} ({})  {}x{} {}Hz",
                    idx + 1,
                    out.connector,
                    out.width,
                    out.height,
                    out.refresh_hz
                )
            };
            CaptureSourceInfo {
                id: format!("linux-display:{}", out.connector),
                title,
                is_display: true,
                width: out.width,
                height: out.height,
                refresh_hz: out.refresh_hz,
            }
        })
        .collect()
}

fn probe_drm_sysfs_displays() -> Vec<CaptureSourceInfo> {
    let mut entries: Vec<(String, u32, u32)> = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/sys/class/drm") {
        for entry in dir.flatten() {
            let raw_name = entry.file_name().to_string_lossy().into_owned();
            if !raw_name.starts_with("card") || !raw_name.contains('-') {
                continue;
            }
            if let Ok(status) = std::fs::read_to_string(entry.path().join("status"))
                && status.trim() != "connected"
            {
                continue;
            }
            let Ok(modes) = std::fs::read_to_string(entry.path().join("modes")) else {
                continue;
            };
            let Some((w, h)) = modes.lines().find_map(parse_drm_mode_dimensions) else {
                continue;
            };
            let connector = raw_name
                .split_once('-')
                .map(|(_, rest)| rest.to_string())
                .unwrap_or(raw_name);
            if !entries.iter().any(|(c, _, _)| c == &connector) {
                entries.push((connector, w, h));
            }
        }
    }
    entries.sort_by(|a, b| {
        let a_internal = a.0.starts_with("eDP") || a.0.starts_with("LVDS");
        let b_internal = b.0.starts_with("eDP") || b.0.starts_with("LVDS");
        (!a_internal)
            .cmp(&(!b_internal))
            .then_with(|| a.0.cmp(&b.0))
    });
    entries
        .into_iter()
        .enumerate()
        .map(|(idx, (connector, w, h))| {
            let title = if idx == 0 {
                format!(
                    "모니터 {} ({} / 주 모니터)  {}x{} 60Hz",
                    idx + 1,
                    connector,
                    w,
                    h
                )
            } else {
                format!("모니터 {} ({})  {}x{} 60Hz", idx + 1, connector, w, h)
            };
            CaptureSourceInfo {
                id: format!("linux-display:{connector}"),
                title,
                is_display: true,
                width: w,
                height: h,
                refresh_hz: 60,
            }
        })
        .collect()
}

fn parse_drm_mode_dimensions(line: &str) -> Option<(u32, u32)> {
    let trimmed = line.trim();
    let (w_str, h_part) = trimmed.split_once('x')?;
    let h_digits: String = h_part.chars().take_while(|c| c.is_ascii_digit()).collect();
    let w = w_str.parse::<u32>().ok()?;
    let h = h_digits.parse::<u32>().ok()?;
    if w >= 320 && h >= 240 {
        Some((w, h))
    } else {
        None
    }
}

fn probe_linux_gpus(has_nvenc: bool, has_vaapi: bool) -> LinuxGpuInventory {
    let mut has_nvidia = has_nvenc;
    let mut has_amd_radeon = false;
    let mut has_intel = false;
    let mut render_node = PathBuf::from("/dev/dri/renderD128");

    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("renderD") {
                let candidate = PathBuf::from("/dev/dri").join(&name);
                if candidate.exists() {
                    render_node = candidate;
                }
            }
            if !name.starts_with("card") || name.contains('-') {
                continue;
            }
            if let Ok(vendor) = std::fs::read_to_string(entry.path().join("device/vendor")) {
                match vendor.trim().to_ascii_lowercase().as_str() {
                    "0x10de" => has_nvidia = true,
                    "0x1002" => has_amd_radeon = true,
                    "0x8086" => has_intel = true,
                    _ => {}
                }
            }
        }
    }

    let gpu_name = if has_nvidia && has_amd_radeon {
        "NVIDIA + AMD Radeon GPU".to_string()
    } else if has_nvidia {
        "NVIDIA GPU (NVENC)".to_string()
    } else if has_amd_radeon {
        "AMD Radeon GPU (VA-API)".to_string()
    } else if has_intel || has_vaapi {
        "Intel GPU (VA-API)".to_string()
    } else {
        "Linux DRM GPU".to_string()
    };

    LinuxGpuInventory {
        has_nvidia,
        has_amd_radeon,
        has_intel,
        gpu_name,
        render_node,
    }
}

struct LinuxPcm16AudioEncoder {
    sample_rate: u32,
    channels: u16,
    pcm_queue: Vec<f32>,
    base_pts_us: Option<u64>,
    encoded_sample_frames: u64,
}

impl LinuxPcm16AudioEncoder {
    fn new(params: AudioEncoderStartParams) -> Self {
        Self {
            sample_rate: params.sample_rate.max(8_000),
            channels: params.channels.clamp(1, 2),
            pcm_queue: Vec::with_capacity(4096 * params.channels.clamp(1, 2) as usize),
            base_pts_us: None,
            encoded_sample_frames: 0,
        }
    }

    fn drain_chunks(&mut self, track_index: u8, pad_final: bool) -> Vec<EncodedAudioPacket> {
        let ch = self.channels as usize;
        let chunk_samples = 1024 * ch;
        if pad_final && !self.pcm_queue.is_empty() {
            let rem = self.pcm_queue.len() % chunk_samples;
            if rem > 0 {
                self.pcm_queue
                    .resize(self.pcm_queue.len() + (chunk_samples - rem), 0.0);
            }
        }
        let mut out = Vec::new();
        while self.pcm_queue.len() >= chunk_samples {
            let mut bytes = Vec::with_capacity(chunk_samples * 2);
            for s in self.pcm_queue.drain(..chunk_samples) {
                let sample_i16 = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                bytes.extend_from_slice(&sample_i16.to_le_bytes());
            }
            let base = self.base_pts_us.unwrap_or(0);
            let pts_us = base + (self.encoded_sample_frames * 1_000_000) / self.sample_rate as u64;
            let duration_us = (1024_u64 * 1_000_000) / self.sample_rate as u64;
            self.encoded_sample_frames += 1024;
            out.push(EncodedAudioPacket {
                codec: AudioCodec::Pcm16Le,
                pts_us,
                duration_us,
                sample_frames: 1024,
                track_index,
                sample_rate: self.sample_rate,
                channels: self.channels,
                data: Arc::from(bytes),
            });
        }
        out
    }
}

impl AudioEncoderSession for LinuxPcm16AudioEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Pcm16Le
    }

    fn encode_interleaved_f32(
        &mut self,
        samples: &[f32],
        pts_us: u64,
        track_index: u8,
    ) -> Result<Vec<EncodedAudioPacket>, DomainError> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        if self.base_pts_us.is_none() {
            self.base_pts_us = Some(pts_us);
        }
        self.pcm_queue.extend_from_slice(samples);
        Ok(self.drain_chunks(track_index, false))
    }

    fn flush(&mut self, track_index: u8) -> Result<Vec<EncodedAudioPacket>, DomainError> {
        Ok(self.drain_chunks(track_index, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_monitor_xrandr_output() {
        let sample = "\
Screen 0: minimum 8 x 8, current 4480 x 1440, maximum 32767 x 32767
HDMI-1 connected 1920x1080+2560+0 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+  50.00
DP-1 connected primary 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440    144.00*+  120.00   60.00
DP-2 disconnected (normal left inverted right x axis y axis)
";
        let displays = parse_xrandr_monitors(sample);
        assert_eq!(displays.len(), 2);
        assert_eq!(displays[0].id, "linux-display:DP-1");
        assert_eq!(displays[0].width, 2560);
        assert_eq!(displays[0].height, 1440);
        assert_eq!(displays[0].refresh_hz, 144);
        assert_eq!(displays[1].id, "linux-display:HDMI-1");
        assert_eq!(displays[1].width, 1920);
        assert_eq!(displays[1].height, 1080);
        assert_eq!(displays[1].refresh_hz, 60);
    }

    #[test]
    fn parses_drm_mode_lines() {
        assert_eq!(parse_drm_mode_dimensions("3840x2160"), Some((3840, 2160)));
        assert_eq!(parse_drm_mode_dimensions("2560x1440i"), Some((2560, 1440)));
        assert_eq!(parse_drm_mode_dimensions("invalid"), None);
    }
}
