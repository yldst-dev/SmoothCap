use crate::audio::{AudioCaptureRings, AudioMonitorEngine, soft_clip};
use crate::library::{safe_delete_clip, scan_library, trim_clip_lossless};
use crate::pacer::{FramePacer, PaceDecision};
use crate::replay::ReplayRingBuffer;
use crate::storage::{build_media_output_path, load_or_create_config, save_config};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use parking_lot::{Mutex, RwLock};
use smoothcap_domain::{
    AppConfig, AudioEncoderSession, AudioEncoderStartParams, AudioTrackMode, CaptureSourceInfo,
    CaptureStartParams, ClipMetadata, DetectedGame, DomainError, EncodedAudioPacket,
    EncoderProfile, EncoderStartParams, HardwareCapabilities, HotkeyCommand, PlatformAdapter,
    RecordingState, TelemetrySnapshot, VideoCodec,
};
use smoothcap_mux::{
    AudioTrackConfig, FragmentedMp4Muxer, MuxConfig, save_bgra_png, write_packets_to_fmp4,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub enum EngineCommand {
    StartRecording,
    StopRecording,
    ToggleRecording,
    SaveInstantReplay,
    TakeScreenshot,
    SetReplayArmed(bool),
    RefreshLibrary,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    RecordingStarted(String),
    RecordingStopped(String),
    ReplaySaved(String),
    ScreenshotSaved(String),
    ToastMessage(String),
    Error(String),
    LibraryUpdated(Vec<ClipMetadata>),
}

struct PipelineWorker {
    stop_flag: Arc<AtomicBool>,
    recording_active: Arc<AtomicBool>,
    muxer_open: Arc<AtomicBool>,
    replay_save_tx: Sender<()>,
    screenshot_tx: Sender<()>,
    active_mux_path: Arc<Mutex<Option<PathBuf>>>,
    join: Option<JoinHandle<()>>,
}

impl PipelineWorker {
    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

pub struct RecorderController {
    platform: Arc<dyn PlatformAdapter>,
    capabilities: Arc<RwLock<HardwareCapabilities>>,
    config: Arc<RwLock<AppConfig>>,
    state: Arc<RwLock<RecordingState>>,
    telemetry: Arc<RwLock<TelemetrySnapshot>>,
    detected_game: Arc<RwLock<Option<DetectedGame>>>,
    clips: Arc<RwLock<Vec<ClipMetadata>>>,
    audio: Arc<Mutex<AudioMonitorEngine>>,
    system_peak: Arc<AtomicU32>,
    mic_peak: Arc<AtomicU32>,
    worker: Mutex<Option<PipelineWorker>>,
    replay_armed: Arc<AtomicBool>,
    monitor_running: Arc<AtomicBool>,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
    event_tx: Sender<EngineEvent>,
    event_rx: Receiver<EngineEvent>,
}

impl RecorderController {
    pub fn new(platform: Arc<dyn PlatformAdapter>) -> Arc<Self> {
        let mut capabilities = platform.probe_capabilities();
        let mics = AudioMonitorEngine::list_microphones();
        if !mics.is_empty() {
            capabilities.mic_devices = mics;
        }

        let mut config = load_or_create_config(platform.default_output_dir());
        config.replay.enabled = false;
        platform.configure_defaults(&mut config);
        if config.audio.mic_device_id.is_none()
            && let Some(first_mic) = capabilities.mic_devices.first()
        {
            config.audio.mic_device_id = Some(first_mic.id.clone());
            config.audio.mic_device_name = first_mic.name.clone();
        }

        let disk_free = platform.disk_free_bytes(&config.output_dir);
        let initial_clips = scan_library(&config.output_dir);
        let initial_game = platform.detect_active_game();
        let initial_engine_label =
            format!("Rust + GPUI Kit ({})", config.capture_mode.display_label());
        let initial_telemetry = TelemetrySnapshot {
            engine_label: initial_engine_label,
            latency_ms: 0.7,
            memory_mb: platform.process_memory_mb(),
            gpu_encode_percent: platform.gpu_encode_utilization_percent(),
            disk_free_bytes: disk_free,
            ..TelemetrySnapshot::default()
        };

        let mut audio_engine = AudioMonitorEngine::new(&config.audio);
        let system_peak = audio_engine.system_peak_handle();
        let mic_peak = audio_engine.mic_peak_handle();
        audio_engine.start_monitoring(config.audio.mic_device_id.clone());

        let (event_tx, event_rx) = unbounded();
        let controller = Arc::new(Self {
            platform,
            capabilities: Arc::new(RwLock::new(capabilities)),
            config: Arc::new(RwLock::new(config)),
            state: Arc::new(RwLock::new(RecordingState::Ready)),
            telemetry: Arc::new(RwLock::new(initial_telemetry)),
            detected_game: Arc::new(RwLock::new(initial_game)),
            clips: Arc::new(RwLock::new(initial_clips)),
            audio: Arc::new(Mutex::new(audio_engine)),
            system_peak,
            mic_peak,
            worker: Mutex::new(None),
            replay_armed: Arc::new(AtomicBool::new(false)),
            monitor_running: Arc::new(AtomicBool::new(true)),
            monitor_thread: Mutex::new(None),
            event_tx,
            event_rx,
        });

        controller.spawn_background_monitor();
        controller
    }

    pub fn capabilities(&self) -> HardwareCapabilities {
        self.capabilities.read().clone()
    }

    pub fn config(&self) -> AppConfig {
        self.config.read().clone()
    }

    pub fn state(&self) -> RecordingState {
        self.state.read().clone()
    }

    pub fn telemetry(&self) -> TelemetrySnapshot {
        let mut snap = self.telemetry.read().clone();
        snap.system_audio_peak = f32::from_bits(self.system_peak.load(Ordering::Relaxed));
        snap.mic_audio_peak = f32::from_bits(self.mic_peak.load(Ordering::Relaxed));
        snap
    }

    pub fn detected_game(&self) -> Option<DetectedGame> {
        self.detected_game.read().clone()
    }

    pub fn clips(&self) -> Vec<ClipMetadata> {
        self.clips.read().clone()
    }

    pub fn is_replay_armed(&self) -> bool {
        self.replay_armed.load(Ordering::Relaxed)
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn active_encoder_profile(&self) -> EncoderProfile {
        let caps = self.capabilities.read();
        let cfg = self.config.read();
        caps.available_encoders
            .iter()
            .find(|e| e.id == cfg.encoder_id)
            .cloned()
            .or_else(|| caps.available_encoders.first().cloned())
            .unwrap_or(EncoderProfile {
                id: "fallback-hevc".to_string(),
                display_name: "Hardware HEVC".to_string(),
                backend: smoothcap_domain::EncoderBackendKind::SoftwareFallback,
                codec: VideoCodec::Hevc,
                hardware_accelerated: false,
                supports_split_frame: false,
                max_width: 3840,
                max_height: 2160,
                max_fps: 240,
            })
    }

    pub fn update_config<F>(&self, mutate: F) -> Result<(), DomainError>
    where
        F: FnOnce(&mut AppConfig),
    {
        self.update_config_inner(mutate, true)
    }

    pub fn update_config_ephemeral<F>(&self, mutate: F) -> Result<(), DomainError>
    where
        F: FnOnce(&mut AppConfig),
    {
        self.update_config_inner(mutate, false)
    }

    fn update_config_inner<F>(&self, mutate: F, persist: bool) -> Result<(), DomainError>
    where
        F: FnOnce(&mut AppConfig),
    {
        let caps = self.capabilities.read().clone();
        let prev = self.config.read().clone();
        let mut next = prev.clone();
        mutate(&mut next);

        let codec = caps
            .available_encoders
            .iter()
            .find(|e| e.id == next.encoder_id)
            .map(|e| e.codec)
            .unwrap_or(VideoCodec::Hevc);

        let (disp_w, disp_h, _) = caps.active_display_metrics(next.selected_source_id.as_deref());
        let (min_b, max_b) = next.effective_bitrate_bounds(disp_w, disp_h, codec);
        next.bitrate_mbps = next.bitrate_mbps.clamp(min_b, max_b);
        next.validate(disp_w, disp_h, codec)?;

        *self.config.write() = next.clone();
        if persist {
            save_config(&next)?;
        }

        {
            let mut audio = self.audio.lock();
            audio.apply_config(&next.audio);
            if prev.audio.mic_device_id != next.audio.mic_device_id {
                audio.restart_mic_monitoring(next.audio.mic_device_id.clone());
            }
        }

        if prev.output_dir != next.output_dir {
            let disk = self.platform.disk_free_bytes(&next.output_dir);
            self.telemetry.write().disk_free_bytes = disk;
            self.refresh_library();
        }

        let pipeline_settings_changed = prev.fps != next.fps
            || prev.resolution != next.resolution
            || prev.selected_source_id != next.selected_source_id
            || prev.encoder_id != next.encoder_id
            || prev.bitrate_mbps != next.bitrate_mbps
            || prev.rate_control != next.rate_control
            || prev.pacing_mode != next.pacing_mode
            || prev.capture_mode != next.capture_mode
            || prev.hdr_passthrough != next.hdr_passthrough
            || prev.allow_low_level_hook != next.allow_low_level_hook
            || prev.capture_cursor != next.capture_cursor
            || prev.audio.track_mode != next.audio.track_mode
            || prev.audio.bitrate_kbps != next.audio.bitrate_kbps
            || prev.replay.duration_secs != next.replay.duration_secs;

        if persist
            && pipeline_settings_changed
            && self.replay_armed.load(Ordering::Relaxed)
            && !matches!(*self.state.read(), RecordingState::Recording { .. })
        {
            let mut worker_guard = self.worker.lock();
            if let Some(mut old) = worker_guard.take() {
                old.stop();
                if let Ok(restarted) = self.spawn_pipeline_worker(None) {
                    *worker_guard = Some(restarted);
                }
            }
        }

        Ok(())
    }

    pub fn handle_hotkey(&self, cmd: HotkeyCommand) {
        let res = match cmd {
            HotkeyCommand::ToggleRecord => self.toggle_recording(),
            HotkeyCommand::SaveReplay => self.save_instant_replay(),
            HotkeyCommand::TakeScreenshot => self.take_screenshot(),
        };
        if let Err(err) = res {
            let _ = self.event_tx.send(EngineEvent::Error(err.to_string()));
        }
    }

    pub fn toggle_recording(&self) -> Result<(), DomainError> {
        let current = self.state.read().clone();
        match current {
            RecordingState::Recording { .. } => self.stop_recording(),
            RecordingState::Preparing => Ok(()),
            _ => self.start_recording(),
        }
    }

    pub fn start_recording(&self) -> Result<(), DomainError> {
        if matches!(
            *self.state.read(),
            RecordingState::Recording { .. } | RecordingState::Preparing
        ) {
            return Ok(());
        }

        let cfg = self.config();
        let game_name = self
            .detected_game()
            .map(|g| g.display_title)
            .unwrap_or_else(|| "Desktop".to_string());
        let out_path = build_media_output_path(&cfg.output_dir, "SmoothCap", &game_name, "mp4")?;
        let out_str = out_path.to_string_lossy().into_owned();

        *self.state.write() = RecordingState::Preparing;

        let mut worker_guard = self.worker.lock();
        if let Some(existing) = worker_guard.as_ref() {
            *existing.active_mux_path.lock() = Some(out_path);
            existing.recording_active.store(true, Ordering::SeqCst);
        } else {
            let worker = match self.spawn_pipeline_worker(Some(out_path)) {
                Ok(worker) => worker,
                Err(err) => {
                    *self.state.write() = RecordingState::Ready;
                    return Err(err);
                }
            };
            *worker_guard = Some(worker);
        }

        let started_epoch_ms = now_epoch_ms();
        *self.state.write() = RecordingState::Recording {
            started_epoch_ms,
            output_path: out_str.clone(),
        };
        let _ = self.event_tx.send(EngineEvent::RecordingStarted(out_str));
        Ok(())
    }

    pub fn stop_recording(&self) -> Result<(), DomainError> {
        let output_path = match self.state() {
            RecordingState::Recording { output_path, .. } => output_path,
            _ => return Ok(()),
        };

        let keep_replay_running = self.replay_armed.load(Ordering::Relaxed);
        let mut worker_guard = self.worker.lock();
        if let Some(worker) = worker_guard.as_mut() {
            if keep_replay_running {
                worker.recording_active.store(false, Ordering::SeqCst);
                *worker.active_mux_path.lock() = None;
                let deadline = Instant::now() + Duration::from_secs(2);
                while worker.muxer_open.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(5));
                }
            } else {
                worker.stop();
                *worker_guard = None;
            }
        }

        *self.state.write() = RecordingState::Ready;
        self.refresh_library();
        let _ = self
            .event_tx
            .send(EngineEvent::RecordingStopped(output_path));
        Ok(())
    }

    pub fn set_replay_armed(&self, armed: bool) -> Result<(), DomainError> {
        let mut worker_guard = self.worker.lock();
        if armed {
            if worker_guard.is_none() {
                let worker = match self.spawn_pipeline_worker(None) {
                    Ok(worker) => worker,
                    Err(err) => {
                        self.replay_armed.store(false, Ordering::SeqCst);
                        return Err(err);
                    }
                };
                *worker_guard = Some(worker);
            }
            self.replay_armed.store(true, Ordering::SeqCst);
            drop(worker_guard);
            let _ = self.update_config(|c| c.replay.enabled = true);
            let _ = self.event_tx.send(EngineEvent::ToastMessage(
                "리플레이 메모리 버퍼 켜짐".to_string(),
            ));
        } else {
            self.replay_armed.store(false, Ordering::SeqCst);
            let is_recording = matches!(*self.state.read(), RecordingState::Recording { .. });
            if !is_recording && let Some(mut worker) = worker_guard.take() {
                worker.stop();
            }
            drop(worker_guard);
            let _ = self.update_config(|c| c.replay.enabled = false);
            let mut t = self.telemetry.write();
            t.replay_buffer_bytes = 0;
            t.replay_buffered_secs = 0.0;
            let _ = self.event_tx.send(EngineEvent::ToastMessage(
                "리플레이 메모리 버퍼 꺼짐".to_string(),
            ));
        }
        Ok(())
    }

    pub fn save_instant_replay(&self) -> Result<(), DomainError> {
        if !self.replay_armed.load(Ordering::Relaxed) {
            let _ = self.event_tx.send(EngineEvent::ToastMessage(
                "리플레이 메모리 버퍼가 꺼져 있습니다".to_string(),
            ));
            return Ok(());
        }
        let worker_guard = self.worker.lock();
        if let Some(worker) = worker_guard.as_ref() {
            let _ = worker.replay_save_tx.send(());
        }
        Ok(())
    }

    pub fn take_screenshot(&self) -> Result<(), DomainError> {
        {
            let worker_guard = self.worker.lock();
            if let Some(worker) = worker_guard.as_ref() {
                let _ = worker.screenshot_tx.send(());
                return Ok(());
            }
        }

        let cfg = self.config();
        let caps = self.capabilities();
        let (disp_w, disp_h, _) = caps.active_display_metrics(cfg.selected_source_id.as_deref());
        let (width, height) = cfg.resolution.resolve(disp_w, disp_h);
        let mut capture = self.platform.start_capture(CaptureStartParams {
            mode: cfg.capture_mode,
            source_id: cfg.selected_source_id.clone(),
            width,
            height,
            fps: cfg.fps.fps(),
            capture_cursor: cfg.capture_cursor,
            hdr: false,
            allow_low_level_hook: cfg.allow_low_level_hook,
            target_pid: self.detected_game().map(|g| g.pid),
            restore_token: cfg.portal_restore_token.clone(),
        })?;

        let shot = capture.latest_screenshot_bgra()?;
        capture.stop();

        let Some((w, h, bgra)) = shot else {
            return Err(DomainError::Engine(
                "화면 캡처 프레임을 가져오지 못했습니다".to_string(),
            ));
        };
        let game = self
            .detected_game()
            .map(|g| g.display_title)
            .unwrap_or_else(|| "Desktop".to_string());
        let path = build_media_output_path(&cfg.output_dir, "Shot", &game, "png")?;
        save_bgra_png(&path, w, h, &bgra)?;
        let out_str = path.to_string_lossy().into_owned();
        self.refresh_library();
        let _ = self.event_tx.send(EngineEvent::ScreenshotSaved(out_str));
        Ok(())
    }

    pub fn request_os_permissions(&self) -> Result<(), DomainError> {
        let status = self.platform.request_permissions()?;
        self.capabilities.write().permissions = status;
        self.audio.lock().ensure_capture_ready();
        Ok(())
    }

    pub fn open_output_folder(&self) -> Result<(), DomainError> {
        let dir = self.config().output_dir;
        std::fs::create_dir_all(&dir).map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
        self.platform.open_in_file_manager(&dir)
    }

    pub fn open_clip(&self, path: &Path) -> Result<(), DomainError> {
        let dir = self.config().output_dir;
        let canonical_dir = std::fs::canonicalize(&dir)
            .map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
        let canonical_file = std::fs::canonicalize(path)
            .map_err(|e| DomainError::InvalidOutputPath(e.to_string()))?;
        if !canonical_file.starts_with(&canonical_dir) {
            return Err(DomainError::InvalidOutputPath(
                "출력 폴더 외부의 파일은 열 수 없습니다".to_string(),
            ));
        }
        self.platform.open_in_file_manager(&canonical_file)
    }

    pub fn pick_output_folder_native(&self) -> Option<Result<Option<PathBuf>, DomainError>> {
        let dir = self.config().output_dir;
        let _ = std::fs::create_dir_all(&dir);
        self.platform.pick_output_folder(&dir)
    }

    pub fn refresh_displays(&self) -> Vec<CaptureSourceInfo> {
        let displays = self.platform.list_displays();
        if displays.is_empty() {
            return self.capabilities.read().available_sources.clone();
        }
        {
            let mut caps = self.capabilities.write();
            caps.available_sources = displays.clone();
            if let Some(primary) = displays.iter().find(|s| s.is_display) {
                caps.native_width = primary.width;
                caps.native_height = primary.height;
                caps.max_display_hz = primary.refresh_hz;
            }
        }
        let mut cfg = self.config.write();
        let still_present = cfg
            .selected_source_id
            .as_deref()
            .is_some_and(|id| displays.iter().any(|s| s.is_display && s.id == id));
        if !still_present && let Some(primary) = displays.iter().find(|s| s.is_display) {
            cfg.selected_source_id = Some(primary.id.clone());
            let _ = save_config(&cfg);
        }
        displays
    }

    pub fn refresh_library(&self) {
        let dir = self.config().output_dir;
        let clips = scan_library(&dir);
        *self.clips.write() = clips.clone();
        let _ = self.event_tx.send(EngineEvent::LibraryUpdated(clips));
    }

    pub fn delete_clip(&self, path: &Path) -> Result<(), DomainError> {
        let dir = self.config().output_dir;
        safe_delete_clip(&dir, path)?;
        self.refresh_library();
        Ok(())
    }

    pub fn trim_clip(
        &self,
        path: &Path,
        start_secs: f64,
        end_secs: f64,
    ) -> Result<PathBuf, DomainError> {
        let dir = self.config().output_dir;
        let out = trim_clip_lossless(&dir, path, start_secs, end_secs)?;
        self.refresh_library();
        let _ = self.event_tx.send(EngineEvent::ToastMessage(format!(
            "무손실 자르기 완료: {}",
            out.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("clip.mp4")
        )));
        Ok(out)
    }

    pub fn shutdown(&self) {
        self.monitor_running.store(false, Ordering::SeqCst);
        if let Some(mut worker) = self.worker.lock().take() {
            worker.stop();
        }
        self.audio.lock().stop_monitoring();
        if let Some(h) = self.monitor_thread.lock().take() {
            let _ = h.join();
        }
    }

    fn spawn_background_monitor(self: &Arc<Self>) {
        let running = Arc::clone(&self.monitor_running);
        let platform = Arc::clone(&self.platform);
        let config = Arc::clone(&self.config);
        let telemetry = Arc::clone(&self.telemetry);
        let detected = Arc::clone(&self.detected_game);
        let capabilities = Arc::clone(&self.capabilities);

        let handle = thread::spawn(move || {
            let mut poll_cycle: u64 = 0;
            while running.load(Ordering::Relaxed) {
                poll_cycle = poll_cycle.wrapping_add(1);
                let output_dir = config.read().output_dir.clone();
                let free_bytes = platform.disk_free_bytes(&output_dir);
                let mem_mb = platform.process_memory_mb();
                let gpu_pct = platform.gpu_encode_utilization_percent();
                let game = platform.detect_active_game();
                let perms = platform.check_permissions();

                *detected.write() = game;
                {
                    let mut caps = capabilities.write();
                    caps.permissions = perms;
                    if poll_cycle.is_multiple_of(2) {
                        let displays = platform.list_displays();
                        if !displays.is_empty() && displays != caps.available_sources {
                            if let Some(primary) = displays.iter().find(|s| s.is_display) {
                                caps.native_width = primary.width;
                                caps.native_height = primary.height;
                                caps.max_display_hz = primary.refresh_hz;
                            }
                            caps.available_sources = displays.clone();
                            let mut cfg_guard = config.write();
                            let valid = cfg_guard.selected_source_id.as_deref().is_some_and(|id| {
                                displays.iter().any(|s| s.is_display && s.id == id)
                            });
                            if !valid && let Some(primary) = displays.iter().find(|s| s.is_display)
                            {
                                cfg_guard.selected_source_id = Some(primary.id.clone());
                                let _ = save_config(&cfg_guard);
                            }
                        }
                    }
                }
                {
                    let mut t = telemetry.write();
                    t.disk_free_bytes = free_bytes;
                    t.memory_mb = mem_mb;
                    t.gpu_encode_percent = gpu_pct;
                }

                for _ in 0..20 {
                    if !running.load(Ordering::Relaxed) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
        *self.monitor_thread.lock() = Some(handle);
    }

    fn spawn_pipeline_worker(
        &self,
        initial_record_path: Option<PathBuf>,
    ) -> Result<PipelineWorker, DomainError> {
        let cfg = self.config();
        let caps = self.capabilities();
        let profile = self.active_encoder_profile();
        let (disp_w, disp_h, _) = caps.active_display_metrics(cfg.selected_source_id.as_deref());
        let (raw_w, raw_h) = cfg.resolution.resolve(disp_w, disp_h);
        let width = (raw_w & !1).max(2);
        let height = (raw_h & !1).max(2);
        let fps = cfg.fps.fps();

        let mut capture = self.platform.start_capture(CaptureStartParams {
            mode: cfg.capture_mode,
            source_id: cfg.selected_source_id.clone(),
            width,
            height,
            fps,
            capture_cursor: cfg.capture_cursor,
            hdr: cfg.hdr_passthrough,
            allow_low_level_hook: cfg.allow_low_level_hook,
            target_pid: self.detected_game().map(|g| g.pid),
            restore_token: cfg.portal_restore_token.clone(),
        })?;

        if let Some(token) = capture.restore_token() {
            let mut c = self.config.write();
            c.portal_restore_token = Some(token);
            let _ = save_config(&c);
        }

        let mut encoder = self.platform.create_encoder(EncoderStartParams {
            profile: profile.clone(),
            width,
            height,
            fps,
            bitrate_bps: cfg.bitrate_mbps as u64 * 1_000_000,
            rate_control: cfg.rate_control,
            keyframe_interval_frames: fps,
            hdr: cfg.hdr_passthrough,
        })?;

        let audio_sample_rate = 48_000_u32;
        let audio_channels = 2_u16;
        let audio_bitrate_bps = cfg.audio.bitrate_kbps.clamp(96, 320) * 1000;
        let track_specs: Vec<(&str, bool, u16)> = match cfg.audio.track_mode {
            AudioTrackMode::MixedOnly => vec![("SmoothCap Audio", true, 0)],
            AudioTrackMode::SeparateGameAndMic => vec![
                ("SmoothCap Mix", true, 1),
                ("SmoothCap System", false, 1),
                ("SmoothCap Mic", false, 1),
            ],
        };

        let mut audio_encoders: Vec<Box<dyn AudioEncoderSession>> =
            Vec::with_capacity(track_specs.len());
        let mut audio_track_configs: Vec<AudioTrackConfig> = Vec::with_capacity(track_specs.len());
        for (name, enabled, alt_group) in &track_specs {
            match self.platform.create_audio_encoder(AudioEncoderStartParams {
                sample_rate: audio_sample_rate,
                channels: audio_channels,
                bitrate_bps: audio_bitrate_bps,
            }) {
                Ok(aenc) => {
                    audio_track_configs.push(AudioTrackConfig {
                        name: (*name).to_string(),
                        codec: aenc.codec(),
                        sample_rate: audio_sample_rate,
                        channels: audio_channels,
                        bitrate_bps: audio_bitrate_bps,
                        audio_specific_config: aenc.audio_specific_config(),
                        enabled: *enabled,
                        alternate_group: *alt_group,
                    });
                    audio_encoders.push(aenc);
                }
                Err(err) => {
                    let _ = self.event_tx.send(EngineEvent::ToastMessage(format!(
                        "오디오 인코더 초기화 실패(무음 녹화): {err}"
                    )));
                    audio_encoders.clear();
                    audio_track_configs.clear();
                    break;
                }
            }
        }

        let audio_rings = Arc::new(AudioCaptureRings::new());
        {
            let mut audio_guard = self.audio.lock();
            audio_guard.ensure_capture_ready();
            audio_guard.attach_capture_sink(Arc::clone(&audio_rings));
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let recording_active = Arc::new(AtomicBool::new(initial_record_path.is_some()));
        let muxer_open = Arc::new(AtomicBool::new(false));
        let active_mux_path = Arc::new(Mutex::new(initial_record_path));
        let (replay_save_tx, replay_save_rx) = unbounded::<()>();
        let (screenshot_tx, screenshot_rx) = unbounded::<()>();

        let pipeline_epoch = Instant::now();
        let audio_stop = Arc::new(AtomicBool::new(false));
        let (audio_pkt_tx, audio_pkt_rx) = bounded::<EncodedAudioPacket>(512);
        let audio_thread = if !audio_encoders.is_empty() {
            let a_stop = Arc::clone(&audio_stop);
            let a_rings = Arc::clone(&audio_rings);
            Some(spawn_audio_encoder_thread(
                audio_encoders,
                a_rings,
                a_stop,
                audio_pkt_tx,
                pipeline_epoch,
                audio_sample_rate,
                audio_channels,
            ))
        } else {
            None
        };

        let stop_clone = Arc::clone(&stop_flag);
        let rec_clone = Arc::clone(&recording_active);
        let replay_armed_clone = Arc::clone(&self.replay_armed);
        let mux_open_clone = Arc::clone(&muxer_open);
        let mux_path_clone = Arc::clone(&active_mux_path);
        let audio_engine_arc = Arc::clone(&self.audio);
        let telemetry = Arc::clone(&self.telemetry);
        let config_arc = Arc::clone(&self.config);
        let detected_game = Arc::clone(&self.detected_game);
        let event_tx = self.event_tx.clone();
        let clips_arc = Arc::clone(&self.clips);
        let engine_desc = format!("Rust + GPUI Kit ({})", capture.active_engine_label());
        telemetry.write().engine_label = engine_desc;

        let join = thread::spawn(move || {
            let mut pacer = FramePacer::new(fps, cfg.pacing_mode);
            let mut replay = ReplayRingBuffer::new(cfg.replay.duration_secs, cfg.replay.max_ram_mb);
            let mut active_muxer: Option<FragmentedMp4Muxer> = None;
            let mut mux_first_frame_at: Option<Instant> = None;
            let mut first_video_wall_us: Option<u64> = None;
            let mut encoded_count: u64 = 0;
            let mut dropped_count: u64 = 0;
            let mut fps_window_start = Instant::now();
            let mut fps_window_frames: u32 = 0;
            let mut force_next_keyframe = false;

            while !stop_clone.load(Ordering::Relaxed) {
                let want_record = rec_clone.load(Ordering::Relaxed);
                if want_record && active_muxer.is_none() {
                    if let Some(path) = mux_path_clone.lock().clone() {
                        let mux_cfg = MuxConfig {
                            width,
                            height,
                            fps,
                            video_codec: profile.codec,
                            audio_tracks: audio_track_configs.clone(),
                        };
                        match FragmentedMp4Muxer::create(&path, mux_cfg) {
                            Ok(m) => {
                                active_muxer = Some(m);
                                mux_open_clone.store(true, Ordering::Release);
                                mux_first_frame_at = None;
                                force_next_keyframe = true;
                            }
                            Err(e) => {
                                let _ = event_tx.send(EngineEvent::Error(e.to_string()));
                                rec_clone.store(false, Ordering::SeqCst);
                            }
                        }
                    }
                } else if !want_record
                    && active_muxer.is_some()
                    && let Some(mut m) = active_muxer.take()
                {
                    let keep_replay = replay_armed_clone.load(Ordering::Relaxed);
                    while let Ok(apkt) = audio_pkt_rx.try_recv() {
                        if keep_replay {
                            let _ = m.write_audio(apkt.clone());
                            replay.push_audio(apkt);
                        } else {
                            let _ = m.write_audio(apkt);
                        }
                    }
                    if let Ok(drained) = encoder.drain_packets() {
                        for pkt in drained {
                            let _ = m.write_video(pkt);
                        }
                    }
                    let end_us = mux_first_frame_at
                        .take()
                        .map(|t| t.elapsed().as_micros() as u64);
                    let _ = m.finish_with_end_pts(end_us);
                    mux_open_clone.store(false, Ordering::Release);
                }

                let replay_on = replay_armed_clone.load(Ordering::Relaxed);
                if !replay_on && replay.total_bytes() > 0 {
                    replay.clear();
                    let mut t = telemetry.write();
                    t.replay_buffer_bytes = 0;
                    t.replay_buffered_secs = 0.0;
                }

                while let Ok(apkt) = audio_pkt_rx.try_recv() {
                    match (active_muxer.as_mut(), replay_on) {
                        (Some(m), true) => {
                            let _ = m.write_audio(apkt.clone());
                            replay.push_audio(apkt);
                        }
                        (Some(m), false) => {
                            let _ = m.write_audio(apkt);
                        }
                        (None, true) => {
                            replay.push_audio(apkt);
                        }
                        (None, false) => {}
                    }
                }

                if screenshot_rx.try_recv().is_ok() {
                    match capture.latest_screenshot_bgra() {
                        Ok(Some((sw, sh, bgra))) => {
                            let out_dir = config_arc.read().output_dir.clone();
                            let game = detected_game
                                .read()
                                .as_ref()
                                .map(|g| g.display_title.clone())
                                .unwrap_or_else(|| "Desktop".to_string());
                            match build_media_output_path(&out_dir, "Shot", &game, "png").and_then(
                                |path| {
                                    save_bgra_png(&path, sw, sh, &bgra)?;
                                    Ok(path)
                                },
                            ) {
                                Ok(path) => {
                                    let updated = scan_library(&out_dir);
                                    *clips_arc.write() = updated.clone();
                                    let _ = event_tx.send(EngineEvent::LibraryUpdated(updated));
                                    let _ = event_tx.send(EngineEvent::ScreenshotSaved(
                                        path.to_string_lossy().into_owned(),
                                    ));
                                }
                                Err(e) => {
                                    let _ = event_tx.send(EngineEvent::Error(e.to_string()));
                                }
                            }
                        }
                        Ok(None) => {
                            let _ = event_tx.send(EngineEvent::Error(
                                "화면 캡처 프레임을 가져오지 못했습니다".to_string(),
                            ));
                        }
                        Err(e) => {
                            let _ = event_tx.send(EngineEvent::Error(e.to_string()));
                        }
                    }
                }

                if replay_save_rx.try_recv().is_ok() {
                    let snapshot = replay.snapshot();
                    if snapshot.video_packets.is_empty() {
                        let _ = event_tx.send(EngineEvent::ToastMessage(
                            "리플레이 버퍼에 저장할 프레임이 아직 충분하지 않습니다".to_string(),
                        ));
                    } else {
                        let out_dir = config_arc.read().output_dir.clone();
                        let game = detected_game
                            .read()
                            .as_ref()
                            .map(|g| g.display_title.clone())
                            .unwrap_or_else(|| "Desktop".to_string());
                        let mux_cfg = MuxConfig {
                            width,
                            height,
                            fps,
                            video_codec: profile.codec,
                            audio_tracks: audio_track_configs.clone(),
                        };
                        let tx_bg = event_tx.clone();
                        let clips_bg = Arc::clone(&clips_arc);
                        thread::spawn(move || {
                            match build_media_output_path(&out_dir, "Replay", &game, "mp4")
                                .and_then(|p| {
                                    write_packets_to_fmp4(
                                        &p,
                                        mux_cfg,
                                        &snapshot.video_packets,
                                        &snapshot.audio_packets,
                                    )?;
                                    Ok(p)
                                }) {
                                Ok(path) => {
                                    let updated = scan_library(&out_dir);
                                    *clips_bg.write() = updated.clone();
                                    let _ = tx_bg.send(EngineEvent::LibraryUpdated(updated));
                                    let _ = tx_bg.send(EngineEvent::ReplaySaved(
                                        path.to_string_lossy().into_owned(),
                                    ));
                                }
                                Err(e) => {
                                    let _ = tx_bg.send(EngineEvent::Error(e.to_string()));
                                }
                            }
                        });
                    }
                }

                match capture.next_frame(16) {
                    Ok(Some(mut frame)) => {
                        match pacer.pace(frame.pts_us) {
                            PaceDecision::DropTooEarly => continue,
                            PaceDecision::Encode { pts_us, .. } => {
                                let wall_anchor = *first_video_wall_us.get_or_insert_with(|| {
                                    pipeline_epoch.elapsed().as_micros() as u64
                                });
                                frame.pts_us = wall_anchor.saturating_add(pts_us);
                            }
                        }

                        let t0 = Instant::now();
                        match encoder.encode_frame(&frame, force_next_keyframe) {
                            Ok(packets) => {
                                force_next_keyframe = false;
                                let enc_ms = t0.elapsed().as_secs_f32() * 1000.0;
                                for pkt in packets {
                                    encoded_count += 1;
                                    fps_window_frames += 1;
                                    if let Some(m) = active_muxer.as_mut() {
                                        let write_res = if replay_on {
                                            let r = m.write_video(pkt.clone());
                                            replay.push_video(pkt);
                                            r
                                        } else {
                                            m.write_video(pkt)
                                        };
                                        if let Err(e) = write_res {
                                            dropped_count += 1;
                                            let _ =
                                                event_tx.send(EngineEvent::Error(e.to_string()));
                                        } else if mux_first_frame_at.is_none()
                                            && m.total_video_frames() > 0
                                        {
                                            mux_first_frame_at = Some(Instant::now());
                                        }
                                    } else if replay_on {
                                        replay.push_video(pkt);
                                    }
                                }

                                let elapsed = fps_window_start.elapsed().as_secs_f32();
                                if elapsed >= 0.5 {
                                    let measured_fps = fps_window_frames as f32 / elapsed;
                                    fps_window_start = Instant::now();
                                    fps_window_frames = 0;
                                    let mut t = telemetry.write();
                                    t.latency_ms =
                                        (frame.capture_latency_us as f32 / 1000.0) + enc_ms;
                                    t.actual_fps = measured_fps;
                                    t.encoded_frames = encoded_count;
                                    t.dropped_frames = dropped_count;
                                    t.replay_buffer_bytes = replay.total_bytes();
                                    t.replay_buffered_secs = replay.buffered_secs();
                                }
                            }
                            Err(e) => {
                                dropped_count += 1;
                                if dropped_count == 1 || dropped_count.is_multiple_of(120) {
                                    let _ = event_tx.send(EngineEvent::Error(e.to_string()));
                                }
                            }
                        }
                    }
                    Ok(None) => {
                        if let Ok(packets) = encoder.drain_packets()
                            && !packets.is_empty()
                        {
                            for pkt in packets {
                                encoded_count += 1;
                                fps_window_frames += 1;
                                if let Some(m) = active_muxer.as_mut() {
                                    let write_res = if replay_on {
                                        let r = m.write_video(pkt.clone());
                                        replay.push_video(pkt);
                                        r
                                    } else {
                                        m.write_video(pkt)
                                    };
                                    if let Err(e) = write_res {
                                        dropped_count += 1;
                                        let _ = event_tx.send(EngineEvent::Error(e.to_string()));
                                    } else if mux_first_frame_at.is_none()
                                        && m.total_video_frames() > 0
                                    {
                                        mux_first_frame_at = Some(Instant::now());
                                    }
                                } else if replay_on {
                                    replay.push_video(pkt);
                                }
                            }
                            let elapsed = fps_window_start.elapsed().as_secs_f32();
                            if elapsed >= 0.5 {
                                let measured_fps = fps_window_frames as f32 / elapsed;
                                fps_window_start = Instant::now();
                                fps_window_frames = 0;
                                let mut t = telemetry.write();
                                t.actual_fps = measured_fps;
                                t.encoded_frames = encoded_count;
                                t.dropped_frames = dropped_count;
                                t.replay_buffer_bytes = replay.total_bytes();
                                t.replay_buffered_secs = replay.buffered_secs();
                            }
                        }
                    }
                    Err(e) => {
                        let _ = event_tx.send(EngineEvent::Error(e.to_string()));
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }

            audio_stop.store(true, Ordering::SeqCst);
            if let Some(ah) = audio_thread {
                let _ = ah.join();
            }
            audio_engine_arc.lock().detach_capture_sink();

            while let Ok(apkt) = audio_pkt_rx.try_recv() {
                if let Some(m) = active_muxer.as_mut() {
                    let _ = m.write_audio(apkt);
                }
            }
            if let Ok(flushed) = encoder.flush()
                && let Some(m) = active_muxer.as_mut()
            {
                for pkt in flushed {
                    let _ = m.write_video(pkt);
                }
            }
            if let Some(m) = active_muxer.take() {
                let end_us = mux_first_frame_at
                    .take()
                    .map(|t| t.elapsed().as_micros() as u64);
                let _ = m.finish_with_end_pts(end_us);
                mux_open_clone.store(false, Ordering::Release);
            }
            capture.stop();
        });

        Ok(PipelineWorker {
            stop_flag,
            recording_active,
            muxer_open,
            replay_save_tx,
            screenshot_tx,
            active_mux_path,
            join: Some(join),
        })
    }
}

fn spawn_audio_encoder_thread(
    mut encoders: Vec<Box<dyn AudioEncoderSession>>,
    rings: Arc<AudioCaptureRings>,
    stop: Arc<AtomicBool>,
    tx: Sender<EncodedAudioPacket>,
    epoch: Instant,
    sample_rate: u32,
    channels: u16,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let ch = channels.clamp(1, 2) as usize;
        let frames_per_tick = 1024_usize;
        let chunk_samples = frames_per_tick * ch;
        let sr = sample_rate.max(8_000) as u64;
        let mut sys_pcm = Vec::with_capacity(chunk_samples);
        let mut mic_pcm = Vec::with_capacity(chunk_samples);
        let mut mixed_pcm = vec![0.0_f32; chunk_samples];
        let mut tick: u64 = 0;

        while !stop.load(Ordering::Relaxed) {
            let next_ns =
                ((tick + 1) as u128 * frames_per_tick as u128 * 1_000_000_000) / sr as u128;
            let deadline = epoch + Duration::from_nanos(next_ns as u64);
            while !stop.load(Ordering::Relaxed) {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let rem = deadline.saturating_duration_since(now);
                thread::sleep(rem.min(Duration::from_millis(4)));
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }

            rings.pop_system_chunk(chunk_samples, &mut sys_pcm);
            rings.pop_mic_chunk(chunk_samples, &mut mic_pcm);
            for i in 0..chunk_samples {
                mixed_pcm[i] = soft_clip(sys_pcm[i] + mic_pcm[i]);
            }

            let pts_us = ((tick as u128 * frames_per_tick as u128 * 1_000_000) / sr as u128) as u64;
            if let Some(enc0) = encoders.get_mut(0)
                && let Ok(pkts) = enc0.encode_interleaved_f32(&mixed_pcm, pts_us, 0)
            {
                for pkt in pkts {
                    let _ = tx.try_send(pkt);
                }
            }
            if let Some(enc1) = encoders.get_mut(1)
                && let Ok(pkts) = enc1.encode_interleaved_f32(&sys_pcm, pts_us, 1)
            {
                for pkt in pkts {
                    let _ = tx.try_send(pkt);
                }
            }
            if let Some(enc2) = encoders.get_mut(2)
                && let Ok(pkts) = enc2.encode_interleaved_f32(&mic_pcm, pts_us, 2)
            {
                for pkt in pkts {
                    let _ = tx.try_send(pkt);
                }
            }
            tick = tick.saturating_add(1);
        }

        for (idx, enc) in encoders.iter_mut().enumerate() {
            if let Ok(flushed) = enc.flush(idx as u8) {
                for pkt in flushed {
                    let _ = tx.try_send(pkt);
                }
            }
        }
    })
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smoothcap_domain::{
        CaptureBackendKind, CaptureSession, CaptureSourceInfo, EncoderBackendKind,
        PermissionStatus, VideoEncoderSession,
    };

    struct FailingPlatformAdapter {
        output_dir: PathBuf,
    }

    impl PlatformAdapter for FailingPlatformAdapter {
        fn probe_capabilities(&self) -> HardwareCapabilities {
            HardwareCapabilities {
                os_name: "TestOS".to_string(),
                gpu_name: "TestGPU".to_string(),
                available_encoders: vec![EncoderProfile {
                    id: "test-h264".to_string(),
                    display_name: "Test H.264".to_string(),
                    backend: EncoderBackendKind::SoftwareFallback,
                    codec: VideoCodec::H264,
                    hardware_accelerated: false,
                    supports_split_frame: false,
                    max_width: 1920,
                    max_height: 1080,
                    max_fps: 60,
                }],
                available_capture_modes: vec![CaptureBackendKind::Auto],
                available_sources: vec![CaptureSourceInfo {
                    id: "display-0".to_string(),
                    title: "Display".to_string(),
                    is_display: true,
                    width: 1920,
                    height: 1080,
                    refresh_hz: 60,
                }],
                mic_devices: Vec::new(),
                max_display_hz: 60,
                native_width: 1920,
                native_height: 1080,
                permissions: PermissionStatus::default(),
            }
        }

        fn detect_active_game(&self) -> Option<DetectedGame> {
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
            _params: CaptureStartParams,
        ) -> Result<Box<dyn CaptureSession>, DomainError> {
            Err(DomainError::Engine("capture start failed".to_string()))
        }

        fn create_encoder(
            &self,
            _params: EncoderStartParams,
        ) -> Result<Box<dyn VideoEncoderSession>, DomainError> {
            Err(DomainError::UnsupportedHardware("no encoder".to_string()))
        }

        fn create_audio_encoder(
            &self,
            _params: AudioEncoderStartParams,
        ) -> Result<Box<dyn AudioEncoderSession>, DomainError> {
            Err(DomainError::UnsupportedHardware(
                "no audio encoder".to_string(),
            ))
        }

        fn default_output_dir(&self) -> PathBuf {
            self.output_dir.clone()
        }

        fn disk_free_bytes(&self, _path: &Path) -> u64 {
            10 * 1024 * 1024 * 1024
        }

        fn open_in_file_manager(&self, _path: &Path) -> Result<(), DomainError> {
            Ok(())
        }

        fn process_memory_mb(&self) -> f32 {
            16.0
        }

        fn gpu_encode_utilization_percent(&self) -> f32 {
            0.0
        }
    }

    #[test]
    fn start_recording_failure_resets_state_and_telemetry_is_audio_lock_free() {
        let dir = std::env::temp_dir().join(format!("smoothcap-ctrl-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let platform = Arc::new(FailingPlatformAdapter {
            output_dir: dir.clone(),
        });
        let controller = RecorderController::new(platform);

        // Hold the audio mutex and prove telemetry() does not deadlock or block on it.
        {
            let _audio_guard = controller.audio.lock();
            controller
                .system_peak
                .store(0.42f32.to_bits(), Ordering::Relaxed);
            controller
                .mic_peak
                .store(0.15f32.to_bits(), Ordering::Relaxed);
            let snap = controller.telemetry();
            assert!((snap.system_audio_peak - 0.42).abs() < 1e-4);
            assert!((snap.mic_audio_peak - 0.15).abs() < 1e-4);
        }

        // Start recording fails -> state must return to Ready (not stay stuck in Preparing).
        let err = controller.start_recording();
        assert!(err.is_err());
        assert_eq!(controller.state(), RecordingState::Ready);

        // Arming replay fails -> replay_armed must roll back to false.
        let replay_err = controller.set_replay_armed(true);
        assert!(replay_err.is_err());
        assert!(!controller.is_replay_armed());

        controller.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
