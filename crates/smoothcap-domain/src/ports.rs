use crate::config::{AppConfig, CaptureBackendKind, EncoderProfile, RateControlMode};
use crate::error::DomainError;
use crate::media::{
    AudioCodec, CaptureSourceInfo, CapturedFrame, DetectedGame, EncodedAudioPacket,
    EncodedVideoPacket, HardwareCapabilities, PermissionStatus,
};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyCommand {
    ToggleRecord,
    SaveReplay,
    TakeScreenshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleRecord,
    TakeScreenshot,
    SaveReplay,
    ToggleReplayBuffer,
    OpenOutputFolder,
    ShowWindow,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayStatus {
    pub is_recording: bool,
    pub is_preparing: bool,
    pub timecode: String,
    pub replay_armed: bool,
    pub replay_duration_secs: u32,
}

#[derive(Debug, Clone)]
pub struct EncoderStartParams {
    pub profile: EncoderProfile,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_bps: u64,
    pub rate_control: RateControlMode,
    pub keyframe_interval_frames: u32,
    pub hdr: bool,
}

#[derive(Debug, Clone)]
pub struct CaptureStartParams {
    pub mode: CaptureBackendKind,
    pub source_id: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub capture_cursor: bool,
    pub hdr: bool,
    pub allow_low_level_hook: bool,
    pub target_pid: Option<u32>,
    pub restore_token: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AudioEncoderStartParams {
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_bps: u32,
}

pub trait AudioEncoderSession: Send {
    fn codec(&self) -> AudioCodec;

    fn audio_specific_config(&self) -> Option<Vec<u8>> {
        None
    }

    fn encode_interleaved_f32(
        &mut self,
        samples: &[f32],
        pts_us: u64,
        track_index: u8,
    ) -> Result<Vec<EncodedAudioPacket>, DomainError>;

    fn flush(&mut self, track_index: u8) -> Result<Vec<EncodedAudioPacket>, DomainError>;
}

pub trait VideoEncoderSession: Send {
    fn encode_frame(
        &mut self,
        frame: &CapturedFrame,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedVideoPacket>, DomainError>;

    fn drain_packets(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        Ok(Vec::new())
    }

    fn flush(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError>;

    fn active_backend_label(&self) -> String;
}

pub trait CaptureSession: Send {
    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>, DomainError>;
    fn latest_screenshot_bgra(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, DomainError>;
    fn active_engine_label(&self) -> String;
    fn restore_token(&self) -> Option<String> {
        None
    }
    fn stop(&mut self);
}

pub trait PlatformAdapter: Send + Sync {
    fn probe_capabilities(&self) -> HardwareCapabilities;
    fn list_displays(&self) -> Vec<CaptureSourceInfo> {
        self.probe_capabilities().available_sources
    }
    fn detect_active_game(&self) -> Option<DetectedGame>;
    fn check_permissions(&self) -> PermissionStatus;
    fn request_permissions(&self) -> Result<PermissionStatus, DomainError>;
    fn start_capture(
        &self,
        params: CaptureStartParams,
    ) -> Result<Box<dyn CaptureSession>, DomainError>;
    fn create_encoder(
        &self,
        params: EncoderStartParams,
    ) -> Result<Box<dyn VideoEncoderSession>, DomainError>;
    fn create_audio_encoder(
        &self,
        params: AudioEncoderStartParams,
    ) -> Result<Box<dyn AudioEncoderSession>, DomainError>;
    fn default_output_dir(&self) -> PathBuf;
    fn disk_free_bytes(&self, path: &Path) -> u64;
    fn open_in_file_manager(&self, path: &Path) -> Result<(), DomainError>;
    fn pick_output_folder(
        &self,
        _initial_dir: &Path,
    ) -> Option<Result<Option<PathBuf>, DomainError>> {
        None
    }
    fn process_memory_mb(&self) -> f32;
    fn gpu_encode_utilization_percent(&self) -> f32;
    fn configure_defaults(&self, config: &mut AppConfig) {
        let caps = self.probe_capabilities();
        let encoder_valid = caps
            .available_encoders
            .iter()
            .any(|e| e.id == config.encoder_id);
        if (config.encoder_id.is_empty() || !encoder_valid)
            && let Some(first) = caps.available_encoders.first()
        {
            config.encoder_id = first.id.clone();
        }
        let source_valid = config.selected_source_id.as_deref().is_some_and(|id| {
            caps.available_sources
                .iter()
                .any(|s| s.is_display && s.id == id)
        });
        if !source_valid && let Some(primary) = caps.available_sources.iter().find(|s| s.is_display)
        {
            config.selected_source_id = Some(primary.id.clone());
        }
    }
}
