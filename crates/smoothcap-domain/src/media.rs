use crate::config::{CaptureBackendKind, EncoderProfile};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    Av1,
    Hevc,
    H264,
    ProRes,
}

impl VideoCodec {
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Av1 => "AV1",
            Self::Hevc => "HEVC",
            Self::H264 => "H.264",
            Self::ProRes => "ProRes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCodec {
    Aac,
    Pcm16Le,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PixelFormat {
    Bgra8,
    Rgba8,
    Nv12,
    P010,
    Abgr10,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeGpuHandleKind {
    D3D11Texture2D,
    DxgiSharedNtHandle,
    AppleIoSurface,
    LinuxDmaBufFd,
}

#[derive(Debug, Clone)]
pub enum FrameSurfacePayload {
    ZeroCopyGpuHandle {
        kind: NativeGpuHandleKind,
        raw_handle: u64,
        modifier: u64,
        stride: u32,
    },
    CpuStagingBgra {
        stride: u32,
        bytes: Arc<[u8]>,
    },
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub pts_us: u64,
    pub capture_latency_us: u32,
    pub payload: FrameSurfacePayload,
}

#[derive(Debug, Clone)]
pub struct EncodedVideoPacket {
    pub codec: VideoCodec,
    pub pts_us: u64,
    pub dts_us: u64,
    pub duration_us: u64,
    pub is_keyframe: bool,
    pub codec_config: Option<Arc<[u8]>>,
    pub data: Arc<[u8]>,
}

#[derive(Debug, Clone)]
pub struct EncodedAudioPacket {
    pub codec: AudioCodec,
    pub pts_us: u64,
    pub duration_us: u64,
    pub sample_frames: u32,
    pub track_index: u8,
    pub sample_rate: u32,
    pub channels: u16,
    pub data: Arc<[u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedGame {
    pub process_name: String,
    pub display_title: String,
    pub pid: u32,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub graphics_api: String,
    pub anti_cheat_detected: Option<String>,
}

impl DetectedGame {
    pub fn header_badge_text(&self) -> String {
        format!(
            "{} 감지됨 ({}x{} @ {}Hz)",
            self.display_title, self.width, self.height, self.refresh_hz
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureSourceInfo {
    pub id: String,
    pub title: String,
    pub is_display: bool,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingState {
    Ready,
    Preparing,
    Recording {
        started_epoch_ms: u64,
        output_path: String,
    },
    SavingReplay,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub engine_label: String,
    pub latency_ms: f32,
    pub memory_mb: f32,
    pub gpu_encode_percent: f32,
    pub actual_fps: f32,
    pub dropped_frames: u64,
    pub encoded_frames: u64,
    pub replay_buffer_bytes: u64,
    pub replay_buffered_secs: f32,
    pub disk_free_bytes: u64,
    pub system_audio_peak: f32,
    pub mic_audio_peak: f32,
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        Self {
            engine_label: "Rust + GPUI Kit".to_string(),
            latency_ms: 0.7,
            memory_mb: 34.0,
            gpu_encode_percent: 0.5,
            actual_fps: 0.0,
            dropped_frames: 0,
            encoded_frames: 0,
            replay_buffer_bytes: 0,
            replay_buffered_secs: 0.0,
            disk_free_bytes: 0,
            system_audio_peak: 0.0,
            mic_audio_peak: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipMetadata {
    pub path: String,
    pub filename: String,
    pub size_bytes: u64,
    pub modified_epoch_secs: u64,
    pub is_screenshot: bool,
    pub duration_secs: Option<f64>,
    pub resolution_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionStatus {
    pub screen_capture_granted: bool,
    pub microphone_granted: bool,
    pub global_shortcuts_ready: bool,
    pub detail_message: Option<String>,
}

impl Default for PermissionStatus {
    fn default() -> Self {
        Self {
            screen_capture_granted: true,
            microphone_granted: true,
            global_shortcuts_ready: true,
            detail_message: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareCapabilities {
    pub os_name: String,
    pub gpu_name: String,
    pub available_encoders: Vec<EncoderProfile>,
    pub available_capture_modes: Vec<CaptureBackendKind>,
    pub available_sources: Vec<CaptureSourceInfo>,
    pub mic_devices: Vec<AudioDeviceInfo>,
    pub max_display_hz: u32,
    pub native_width: u32,
    pub native_height: u32,
    pub permissions: PermissionStatus,
}
