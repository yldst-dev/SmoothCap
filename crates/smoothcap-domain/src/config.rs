use crate::error::DomainError;
use crate::media::VideoCodec;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRatePreset {
    Fps60,
    Fps120,
    Fps240,
    Custom(u32),
}

impl FrameRatePreset {
    pub fn fps(self) -> u32 {
        match self {
            Self::Fps60 => 60,
            Self::Fps120 => 120,
            Self::Fps240 => 240,
            Self::Custom(v) => v,
        }
    }

    pub fn frame_interval_us(self) -> u64 {
        let fps = self.fps().max(1) as u64;
        1_000_000 / fps
    }

    pub fn label(self) -> String {
        match self {
            Self::Fps60 => "60 FPS".to_string(),
            Self::Fps120 => "120 FPS".to_string(),
            Self::Fps240 => "240 FPS (Ultra)".to_string(),
            Self::Custom(v) => format!("{v} FPS"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResolutionPreset {
    Native,
    Uhd4K,
    Qhd1440p,
    Fhd1080p,
    Custom { width: u32, height: u32 },
}

impl ResolutionPreset {
    pub fn resolve(self, native_width: u32, native_height: u32) -> (u32, u32) {
        let (w, h) = match self {
            Self::Native => (native_width.max(320), native_height.max(240)),
            Self::Uhd4K => (3840, 2160),
            Self::Qhd1440p => (2560, 1440),
            Self::Fhd1080p => (1920, 1080),
            Self::Custom { width, height } => (width, height),
        };
        (w & !1, h & !1)
    }

    pub fn label(self) -> String {
        match self {
            Self::Native => "원본 (Native)".to_string(),
            Self::Uhd4K => "4K (2160p)".to_string(),
            Self::Qhd1440p => "1440p (QHD)".to_string(),
            Self::Fhd1080p => "1080p (FHD)".to_string(),
            Self::Custom { width, height } => format!("{width}x{height}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScaleFilter {
    Bilinear,
    Bicubic,
    Lanczos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateControlMode {
    Cbr,
    Vbr,
    Cqp(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FramePacingMode {
    ConstantFrameRate,
    VariableFrameRate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureBackendKind {
    Auto,
    WindowsGraphicsCapture,
    WindowsDxgiDuplication,
    WindowsDx12Hook,
    MacOsScreenCaptureKit,
    LinuxPipeWireDmaBuf,
    LinuxVulkanLayer,
    LinuxX11,
}

impl CaptureBackendKind {
    pub fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "자동 최적 (안전 제로카피)",
            Self::WindowsGraphicsCapture => "Windows Graphics Capture (WGC)",
            Self::WindowsDxgiDuplication => "DXGI Desktop Duplication",
            Self::WindowsDx12Hook => "DirectX 12 / DX11 Hook (비안티치트)",
            Self::MacOsScreenCaptureKit => "ScreenCaptureKit (IOSurface)",
            Self::LinuxPipeWireDmaBuf => "PipeWire DMA-BUF (Wayland)",
            Self::LinuxVulkanLayer => "Vulkan Implicit Layer (DMA-BUF)",
            Self::LinuxX11 => "X11 Composite / NvFBC",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncoderBackendKind {
    NvidiaNvenc,
    AmdAmf,
    IntelQuickSync,
    AppleVideoToolbox,
    LinuxVaapi,
    SoftwareFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncoderProfile {
    pub id: String,
    pub display_name: String,
    pub backend: EncoderBackendKind,
    pub codec: VideoCodec,
    pub hardware_accelerated: bool,
    pub supports_split_frame: bool,
    pub max_width: u32,
    pub max_height: u32,
    pub max_fps: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReplayBufferMode {
    RamOnly,
    HybridDiskRing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayConfig {
    pub enabled: bool,
    pub duration_secs: u32,
    pub mode: ReplayBufferMode,
    pub max_ram_mb: u32,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_secs: 120,
            mode: ReplayBufferMode::RamOnly,
            max_ram_mb: 2048,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioTrackMode {
    MixedOnly,
    SeparateGameAndMic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioConfig {
    pub system_volume: f32,
    pub system_muted: bool,
    pub game_only_loopback: bool,
    pub mic_device_id: Option<String>,
    pub mic_device_name: String,
    pub mic_volume: f32,
    pub mic_muted: bool,
    pub track_mode: AudioTrackMode,
    pub sample_rate: u32,
    pub bitrate_kbps: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            system_volume: 0.80,
            system_muted: false,
            game_only_loopback: false,
            mic_device_id: None,
            mic_device_name: "기본 마이크".to_string(),
            mic_volume: 0.70,
            mic_muted: false,
            track_mode: AudioTrackMode::SeparateGameAndMic,
            sample_rate: 48_000,
            bitrate_kbps: 320,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBindings {
    pub toggle_record: String,
    pub save_replay: String,
    pub screenshot: String,
}

impl Default for HotkeyBindings {
    fn default() -> Self {
        Self {
            toggle_record: "Alt + F9".to_string(),
            save_replay: "Alt + F10".to_string(),
            screenshot: "Alt + F1".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerFormat {
    FragmentedMp4,
    Matroska,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub fps: FrameRatePreset,
    pub resolution: ResolutionPreset,
    pub scale_filter: ScaleFilter,
    pub bitrate_mbps: u32,
    pub rate_control: RateControlMode,
    pub pacing_mode: FramePacingMode,
    pub encoder_id: String,
    pub capture_mode: CaptureBackendKind,
    pub allow_low_level_hook: bool,
    pub capture_cursor: bool,
    pub hdr_passthrough: bool,
    pub container_format: ContainerFormat,
    pub selected_source_id: Option<String>,
    pub audio: AudioConfig,
    pub replay: ReplayConfig,
    pub hotkeys: HotkeyBindings,
    pub output_dir: PathBuf,
    pub portal_restore_token: Option<String>,
}

impl AppConfig {
    pub fn default_for_dir(output_dir: PathBuf) -> Self {
        Self {
            fps: FrameRatePreset::Fps240,
            resolution: ResolutionPreset::Native,
            scale_filter: ScaleFilter::Lanczos,
            bitrate_mbps: 80,
            rate_control: RateControlMode::Vbr,
            pacing_mode: FramePacingMode::ConstantFrameRate,
            encoder_id: String::new(),
            capture_mode: CaptureBackendKind::Auto,
            allow_low_level_hook: false,
            capture_cursor: true,
            hdr_passthrough: false,
            container_format: ContainerFormat::FragmentedMp4,
            selected_source_id: None,
            audio: AudioConfig::default(),
            replay: ReplayConfig::default(),
            hotkeys: HotkeyBindings::default(),
            output_dir,
            portal_restore_token: None,
        }
    }

    pub fn effective_bitrate_bounds(
        &self,
        native_w: u32,
        native_h: u32,
        codec: VideoCodec,
    ) -> (u32, u32) {
        let (w, h) = self.resolution.resolve(native_w, native_h);
        let pixels_per_sec = (w as u64) * (h as u64) * (self.fps.fps() as u64);
        let max_mbps = if codec == VideoCodec::ProRes {
            500
        } else if pixels_per_sec >= 1_500_000_000 {
            350
        } else {
            150
        };
        (10, max_mbps)
    }

    pub fn validate(
        &self,
        native_w: u32,
        native_h: u32,
        codec: VideoCodec,
    ) -> Result<(), DomainError> {
        let fps = self.fps.fps();
        if !(15..=480).contains(&fps) {
            return Err(DomainError::InvalidFrameRate(fps));
        }

        if let ResolutionPreset::Custom { width, height } = self.resolution
            && (!(320..=7680).contains(&width)
                || !(240..=4320).contains(&height)
                || width % 2 != 0
                || height % 2 != 0)
        {
            return Err(DomainError::InvalidResolution(width, height));
        }

        let (min_b, max_b) = self.effective_bitrate_bounds(native_w, native_h, codec);
        if self.bitrate_mbps < min_b || self.bitrate_mbps > max_b {
            return Err(DomainError::InvalidBitrate {
                min: min_b,
                max: max_b,
                actual: self.bitrate_mbps,
            });
        }

        if let RateControlMode::Cqp(q) = self.rate_control
            && q > 51
        {
            return Err(DomainError::InvalidCqp(q));
        }

        if !(15..=1200).contains(&self.replay.duration_secs) {
            return Err(DomainError::InvalidReplayDuration(
                self.replay.duration_secs,
            ));
        }

        crate::calculator::validate_output_dir(&self.output_dir)?;
        Ok(())
    }
}
