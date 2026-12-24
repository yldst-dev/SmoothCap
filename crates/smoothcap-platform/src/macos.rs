use crate::statvfs_free_bytes;
use cidre::{
    arc, at, cat, cf, cg, cm, cv, define_obj_type, dispatch, mtl, ns, objc, os,
    sc::{
        self,
        stream::{Output, OutputImpl},
    },
    vt::{self, EncodeInfoFlags, compression::profile_level, compression_properties::keys},
};
use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use smoothcap_domain::{
    AudioCodec, AudioEncoderSession, AudioEncoderStartParams, CaptureBackendKind, CaptureSession,
    CaptureSourceInfo, CaptureStartParams, CapturedFrame, DetectedGame, DomainError,
    EncodedAudioPacket, EncodedVideoPacket, EncoderBackendKind, EncoderProfile, EncoderStartParams,
    FrameSurfacePayload, HardwareCapabilities, NativeGpuHandleKind, PermissionStatus, PixelFormat,
    PlatformAdapter, RateControlMode, TrayCommand, TrayStatus, VideoCodec, VideoEncoderSession,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut u32,
        display_count: *mut u32,
    ) -> i32;
    fn CGDisplayIsMain(display: u32) -> u32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
    fn CGDisplayPixelsWide(display: u32) -> usize;
    fn CGDisplayPixelsHigh(display: u32) -> usize;
    fn CGDisplayCopyDisplayMode(display: u32) -> *const c_void;
    fn CGDisplayModeGetRefreshRate(mode: *const c_void) -> f64;
    fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
    fn CGDisplayModeRelease(mode: *const c_void);
    fn CVPixelBufferLockBaseAddress(buf: *const c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buf: *const c_void, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(buf: *const c_void) -> *const u8;
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

struct SendImageBuf(arc::R<cv::ImageBuf>);
unsafe impl Send for SendImageBuf {}

struct SurfaceRegistry {
    next_id: AtomicU64,
    pending: Mutex<VecDeque<(u64, SendImageBuf)>>,
    latest_slot: Mutex<Option<SendImageBuf>>,
}

impl SurfaceRegistry {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            pending: Mutex::new(VecDeque::with_capacity(4)),
            latest_slot: Mutex::new(None),
        }
    }

    fn insert(&self, buf: arc::R<cv::ImageBuf>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        *self.latest_slot.lock() = Some(SendImageBuf(buf.retained()));
        let mut guard = self.pending.lock();
        while guard.len() >= 3 {
            guard.pop_front();
        }
        guard.push_back((id, SendImageBuf(buf)));
        id
    }

    fn take(&self, id: u64) -> Option<SendImageBuf> {
        let mut guard = self.pending.lock();
        let mut found = None;
        while let Some((k, v)) = guard.pop_front() {
            if k == id {
                found = Some(v);
                break;
            }
            if k > id {
                guard.push_front((k, v));
                break;
            }
        }
        found
    }

    fn latest(&self) -> Option<SendImageBuf> {
        self.latest_slot
            .lock()
            .as_ref()
            .map(|v| SendImageBuf(v.0.retained()))
    }

    fn clear(&self) {
        self.pending.lock().clear();
        *self.latest_slot.lock() = None;
    }
}

pub struct MacOsPlatformAdapter {
    registry: Arc<SurfaceRegistry>,
    is_apple_silicon: bool,
    gpu_name: String,
    native_width: u32,
    native_height: u32,
    max_hz: u32,
}

impl MacOsPlatformAdapter {
    pub fn new() -> Self {
        let (native_width, native_height, max_hz) = probe_macos_main_display();
        let metal_raw = mtl::Device::sys_default();
        let is_apple_silicon = cfg!(target_arch = "aarch64")
            || metal_raw.as_ref().is_some_and(|d| d.has_unified_memory());
        let gpu_name = metal_raw
            .as_ref()
            .map(|d| format!("{} (Metal)", d.name()))
            .unwrap_or_else(probe_macos_chip_name);
        Self {
            registry: Arc::new(SurfaceRegistry::new()),
            is_apple_silicon,
            gpu_name,
            native_width,
            native_height,
            max_hz,
        }
    }
}

impl Default for MacOsPlatformAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformAdapter for MacOsPlatformAdapter {
    fn probe_capabilities(&self) -> HardwareCapabilities {
        let prefix = if self.is_apple_silicon {
            "Apple Metal VideoToolbox"
        } else {
            "VideoToolbox"
        };
        let encoders = vec![
            EncoderProfile {
                id: "vt-hevc-10bit".to_string(),
                display_name: format!("{prefix} HEVC"),
                backend: EncoderBackendKind::AppleVideoToolbox,
                codec: VideoCodec::Hevc,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            },
            EncoderProfile {
                id: "vt-h264".to_string(),
                display_name: format!("{prefix} H.264"),
                backend: EncoderBackendKind::AppleVideoToolbox,
                codec: VideoCodec::H264,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 4096,
                max_height: 4096,
                max_fps: 240,
            },
        ];

        let permissions = self.check_permissions();
        let available_sources = probe_macos_displays();
        let (native_width, native_height, max_display_hz) = available_sources
            .first()
            .map(|d| (d.width, d.height, d.refresh_hz))
            .unwrap_or((self.native_width, self.native_height, self.max_hz));
        HardwareCapabilities {
            os_name: if self.is_apple_silicon {
                "macOS Metal".to_string()
            } else {
                "macOS".to_string()
            },
            gpu_name: self.gpu_name.clone(),
            available_encoders: encoders,
            available_capture_modes: vec![
                CaptureBackendKind::Auto,
                CaptureBackendKind::MacOsScreenCaptureKit,
            ],
            available_sources,
            mic_devices: Vec::new(),
            max_display_hz,
            native_width,
            native_height,
            permissions,
        }
    }

    fn list_displays(&self) -> Vec<CaptureSourceInfo> {
        probe_macos_displays()
    }

    fn detect_active_game(&self) -> Option<DetectedGame> {
        let (name, pid) = frontmost_macos_app()?;
        if name.eq_ignore_ascii_case("SmoothCap") || pid == std::process::id() {
            return None;
        }
        Some(DetectedGame {
            process_name: name.clone(),
            display_title: name,
            pid,
            width: self.native_width,
            height: self.native_height,
            refresh_hz: self.max_hz,
            graphics_api: "Metal".to_string(),
            anti_cheat_detected: None,
        })
    }

    fn check_permissions(&self) -> PermissionStatus {
        let granted = unsafe { CGPreflightScreenCaptureAccess() };
        PermissionStatus {
            screen_capture_granted: granted,
            microphone_granted: true,
            global_shortcuts_ready: true,
            detail_message: if granted {
                None
            } else {
                Some("화면 및 시스템 오디오 녹음 권한 필요".to_string())
            },
        }
    }

    fn request_permissions(&self) -> Result<PermissionStatus, DomainError> {
        let granted = unsafe { CGRequestScreenCaptureAccess() };
        Ok(PermissionStatus {
            screen_capture_granted: granted,
            microphone_granted: true,
            global_shortcuts_ready: true,
            detail_message: if granted {
                None
            } else {
                Some("권한 허용 후 앱을 다시 시작해 주십시오".to_string())
            },
        })
    }

    fn start_capture(
        &self,
        params: CaptureStartParams,
    ) -> Result<Box<dyn CaptureSession>, DomainError> {
        if !unsafe { CGPreflightScreenCaptureAccess() } {
            let _ = unsafe { CGRequestScreenCaptureAccess() };
            return Err(DomainError::PermissionDenied(
                "macOS 화면 녹화 권한이 필요합니다".to_string(),
            ));
        }
        Ok(Box::new(MacOsCaptureSession::start(
            params,
            Arc::clone(&self.registry),
        )?))
    }

    fn create_encoder(
        &self,
        params: EncoderStartParams,
    ) -> Result<Box<dyn VideoEncoderSession>, DomainError> {
        Ok(Box::new(MacOsVideoToolboxEncoder::new(
            params,
            Arc::clone(&self.registry),
        )?))
    }

    fn create_audio_encoder(
        &self,
        params: AudioEncoderStartParams,
    ) -> Result<Box<dyn AudioEncoderSession>, DomainError> {
        Ok(Box::new(MacOsAacEncoder::new(params)?))
    }

    fn default_output_dir(&self) -> PathBuf {
        dirs::video_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Movies")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("SmoothCap")
    }

    fn disk_free_bytes(&self, path: &Path) -> u64 {
        statvfs_free_bytes(path)
    }

    fn open_in_file_manager(&self, path: &Path) -> Result<(), DomainError> {
        std::process::Command::new("open")
            .arg("--")
            .arg(path)
            .spawn()
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        Ok(())
    }

    fn process_memory_mb(&self) -> f32 {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if rc == 0 && usage.ru_maxrss > 0 {
            usage.ru_maxrss as f32 / (1024.0 * 1024.0)
        } else {
            34.0
        }
    }

    fn gpu_encode_utilization_percent(&self) -> f32 {
        0.5
    }
}

#[repr(C)]
struct ScOutputInner {
    tx: Sender<CapturedFrame>,
    registry: Arc<SurfaceRegistry>,
    started: Instant,
    base_pts_us: Mutex<Option<u64>>,
}

define_obj_type!(
    ScFrameDelegate + OutputImpl,
    ScOutputInner,
    SC_FRAME_DELEGATE
);

impl Output for ScFrameDelegate {}

fn is_complete_sc_frame(sample_buf: &cm::SampleBuf) -> bool {
    let Some(arr) = sample_buf.attaches(false) else {
        return true;
    };
    if arr.is_empty() {
        return true;
    }
    let dict = &arr[0];
    let Some(val) = dict.get(sc::FrameInfo::status().as_cf()) else {
        return true;
    };
    let Some(num) = val.try_as_number() else {
        return true;
    };
    num.to_i64() == Some(sc::FrameStatus::Complete as i64)
}

#[objc::add_methods]
impl OutputImpl for ScFrameDelegate {
    extern "C" fn impl_stream_did_output_sample_buf(
        &mut self,
        _cmd: Option<&objc::Sel>,
        _stream: &sc::Stream,
        sample_buf: &mut cm::SampleBuf,
        kind: sc::OutputType,
    ) {
        if kind != sc::OutputType::Screen || !is_complete_sc_frame(sample_buf) {
            return;
        }
        let Some(img) = sample_buf.image_buf() else {
            return;
        };
        let width = img.width() as u32;
        let height = img.height() as u32;
        let stride = img.bytes_per_row() as u32;
        if width == 0 || height == 0 {
            return;
        }
        let inner = self.inner();
        let token = inner.registry.insert(img.retained());
        let sample_pts = sample_buf.pts();
        let raw_pts_us = if sample_pts.is_valid() && sample_pts.scale > 0 && sample_pts.value >= 0 {
            ((sample_pts.value as u128 * 1_000_000) / sample_pts.scale as u128) as u64
        } else {
            inner.started.elapsed().as_micros() as u64
        };
        let pts_us = {
            let mut base_guard = inner.base_pts_us.lock();
            let base = *base_guard.get_or_insert(raw_pts_us);
            raw_pts_us.saturating_sub(base)
        };
        let frame = CapturedFrame {
            width,
            height,
            format: PixelFormat::Bgra8,
            pts_us,
            capture_latency_us: 600,
            payload: FrameSurfacePayload::ZeroCopyGpuHandle {
                kind: NativeGpuHandleKind::AppleIoSurface,
                raw_handle: token,
                modifier: 0,
                stride,
            },
        };
        let _ = inner.tx.try_send(frame);
    }
}

struct SendStream(arc::R<sc::Stream>);
unsafe impl Send for SendStream {}

#[allow(dead_code)]
struct SendDelegate(arc::R<ScFrameDelegate>);
unsafe impl Send for SendDelegate {}

#[allow(dead_code)]
struct SendQueue(arc::R<dispatch::Queue>);
unsafe impl Send for SendQueue {}

struct MacOsCaptureSession {
    stream: Option<SendStream>,
    _delegate: SendDelegate,
    _queue: SendQueue,
    rx: Receiver<CapturedFrame>,
    registry: Arc<SurfaceRegistry>,
}

impl MacOsCaptureSession {
    fn start(
        params: CaptureStartParams,
        registry: Arc<SurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        let (content_tx, content_rx) = bounded::<Result<SendContent, String>>(1);

        sc::ShareableContent::current_with_ch(move |content, err| {
            if let Some(e) = err {
                let _ = content_tx.send(Err(e.localized_desc().to_string()));
            } else if let Some(c) = content {
                let _ = content_tx.send(Ok(SendContent(c.retained())));
            } else {
                let _ = content_tx.send(Err("화면 정보를 가져오지 못했습니다".to_string()));
            }
        });

        let content = content_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| DomainError::Engine("ScreenCaptureKit 초기화 시간 초과".to_string()))?
            .map_err(DomainError::PermissionDenied)?;

        let displays = content.0.displays();
        if displays.is_empty() {
            return Err(DomainError::UnsupportedHardware(
                "사용 가능한 디스플레이가 없습니다".to_string(),
            ));
        }
        let target_id = parse_macos_display_id(params.source_id.as_deref());
        let main_id = cg::DirectDisplayId::main().0;
        let display = target_id
            .and_then(|wanted| displays.iter().find(|d| d.display_id().0 == wanted))
            .or_else(|| displays.iter().find(|d| d.display_id().0 == main_id))
            .unwrap_or(&displays[0]);

        let capture_w = (params.width & !1).max(2) as usize;
        let capture_h = (params.height & !1).max(2) as usize;
        let mut cfg = sc::StreamCfg::new();
        cfg.set_width(capture_w);
        cfg.set_height(capture_h);
        cfg.set_captures_audio(false);
        cfg.set_minimum_frame_interval(cm::Time::new(1, params.fps.max(1) as i32));
        cfg.set_pixel_format(cv::PixelFormat::_32_BGRA);
        cfg.set_shows_cursor(params.capture_cursor);
        cfg.set_capture_resolution(sc::CaptureResolution::Best);
        cfg.set_queue_depth(8);

        let excluded = ns::Array::new();
        let filter = sc::ContentFilter::with_display_excluding_windows(display, &excluded);
        let stream = sc::Stream::new(&filter, &cfg);
        let queue = dispatch::Queue::serial_with_ar_pool();

        let (tx, rx) = bounded(4);
        let delegate = ScFrameDelegate::with(ScOutputInner {
            tx,
            registry: Arc::clone(&registry),
            started: Instant::now(),
            base_pts_us: Mutex::new(None),
        });

        stream
            .add_stream_output(delegate.as_ref(), sc::OutputType::Screen, Some(&queue))
            .map_err(|e| DomainError::Engine(format!("ScreenCaptureKit 출력 연결 실패: {e:?}")))?;

        let (start_tx, start_rx) = bounded::<Result<(), String>>(1);
        stream.start_with_ch(move |err| {
            if let Some(e) = err {
                let _ = start_tx.send(Err(e.localized_desc().to_string()));
            } else {
                let _ = start_tx.send(Ok(()));
            }
        });

        start_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| DomainError::Engine("ScreenCaptureKit 스트림 시작 시간 초과".to_string()))?
            .map_err(DomainError::Engine)?;

        Ok(Self {
            stream: Some(SendStream(stream)),
            _delegate: SendDelegate(delegate),
            _queue: SendQueue(queue),
            rx,
            registry,
        })
    }
}

struct SendContent(arc::R<sc::ShareableContent>);
unsafe impl Send for SendContent {}

impl CaptureSession for MacOsCaptureSession {
    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>, DomainError> {
        match self
            .rx
            .recv_timeout(Duration::from_millis(timeout_ms as u64))
        {
            Ok(f) => Ok(Some(f)),
            Err(_) => Ok(None),
        }
    }

    fn latest_screenshot_bgra(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, DomainError> {
        let img = match self.registry.latest() {
            Some(i) => i,
            None => {
                let _ = self.rx.recv_timeout(Duration::from_millis(500));
                match self.registry.latest() {
                    Some(i) => i,
                    None => return Ok(None),
                }
            }
        };

        let width = img.0.width();
        let height = img.0.height();
        let stride = img.0.bytes_per_row();
        if width == 0 || height == 0 || stride < width * 4 {
            return Ok(None);
        }

        let ptr = &*img.0 as *const cv::ImageBuf as *const c_void;
        let lock_rc = unsafe { CVPixelBufferLockBaseAddress(ptr, 1) };
        if lock_rc != 0 {
            return Ok(None);
        }
        let base = unsafe { CVPixelBufferGetBaseAddress(ptr) };
        let mut tightly_packed = Vec::with_capacity(width * height * 4);
        if !base.is_null() {
            let row_bytes = width * 4;
            for y in 0..height {
                let row_ptr = unsafe { base.add(y * stride) };
                let row_slice = unsafe { std::slice::from_raw_parts(row_ptr, row_bytes) };
                tightly_packed.extend_from_slice(row_slice);
            }
        }
        unsafe {
            CVPixelBufferUnlockBaseAddress(ptr, 1);
        }
        if tightly_packed.is_empty() {
            Ok(None)
        } else {
            Ok(Some((width as u32, height as u32, tightly_packed)))
        }
    }

    fn active_engine_label(&self) -> String {
        "Apple Metal ScreenCaptureKit".to_string()
    }

    fn stop(&mut self) {
        if let Some(stream) = self.stream.take() {
            let (tx, rx) = bounded::<()>(1);
            stream.0.stop_with_ch(move |_| {
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
        self.registry.clear();
    }
}

struct VtCallbackCtx {
    codec: VideoCodec,
    fps: u32,
    tx: Sender<EncodedVideoPacket>,
    cached_config: Mutex<Option<Arc<[u8]>>>,
}

extern "C" fn vt_output_callback(
    ctx_ptr: *mut VtCallbackCtx,
    _src_frame_ref_con: *mut c_void,
    status: os::Status,
    _flags: EncodeInfoFlags,
    sample_buf_opt: Option<&cm::SampleBuf>,
) {
    if status.is_err() {
        return;
    }
    let Some(sample_buf) = sample_buf_opt else {
        return;
    };
    let Some(ctx) = (unsafe { ctx_ptr.as_ref() }) else {
        return;
    };
    let Some(data_buf) = sample_buf.data_buf() else {
        return;
    };
    let Ok(contiguous) = data_buf.make_contiguous() else {
        return;
    };
    let Ok(bytes) = contiguous.as_slice() else {
        return;
    };
    if bytes.is_empty() {
        return;
    }

    let is_keyframe = sample_buf.is_key_frame();
    let mut codec_config = None;
    if is_keyframe {
        if let Some(desc) = sample_buf.format_desc() {
            let raw_cfg = match ctx.codec {
                VideoCodec::Hevc | VideoCodec::ProRes => desc.hvcc(),
                VideoCodec::H264 => desc.avcc(),
                VideoCodec::Av1 => None,
            };
            if let Some(cfg) = raw_cfg {
                let arc_cfg: Arc<[u8]> = Arc::from(cfg);
                *ctx.cached_config.lock() = Some(arc_cfg.clone());
                codec_config = Some(arc_cfg);
            }
        }
        if codec_config.is_none() {
            codec_config = ctx.cached_config.lock().clone();
        }
    }

    let pts = sample_buf.pts();
    let pts_us = if pts.is_valid() && pts.scale > 0 {
        ((pts.value.max(0) as u128 * 1_000_000) / pts.scale as u128) as u64
    } else {
        0
    };
    let dts = sample_buf.dts();
    let dts_us = if dts.is_valid() && dts.scale > 0 && dts.value >= 0 {
        ((dts.value as u128 * 1_000_000) / dts.scale as u128) as u64
    } else {
        pts_us
    };
    let duration_us = 1_000_000 / ctx.fps.max(1) as u64;

    let pkt = EncodedVideoPacket {
        codec: ctx.codec,
        pts_us,
        dts_us,
        duration_us,
        is_keyframe,
        codec_config,
        data: Arc::from(bytes),
    };
    let _ = ctx.tx.try_send(pkt);
}

struct SendVtSession(arc::R<vt::CompressionSession>);
unsafe impl Send for SendVtSession {}

struct MacOsVideoToolboxEncoder {
    session: SendVtSession,
    cb_ctx_ptr: *mut VtCallbackCtx,
    rx: Receiver<EncodedVideoPacket>,
    registry: Arc<SurfaceRegistry>,
    params: EncoderStartParams,
}

unsafe impl Send for MacOsVideoToolboxEncoder {}

impl MacOsVideoToolboxEncoder {
    fn new(
        params: EncoderStartParams,
        registry: Arc<SurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        let vt_codec = match params.profile.codec {
            VideoCodec::Hevc | VideoCodec::Av1 | VideoCodec::ProRes => cm::VideoCodec::HEVC,
            VideoCodec::H264 => cm::VideoCodec::H264,
        };
        let enc_w = (params.width & !1).max(2);
        let enc_h = (params.height & !1).max(2);

        let (tx, rx) = bounded(128);
        let cb_ctx = Box::new(VtCallbackCtx {
            codec: params.profile.codec,
            fps: params.fps,
            tx,
            cached_config: Mutex::new(None),
        });
        let cb_ctx_ptr = Box::into_raw(cb_ctx);

        let mut session = vt::CompressionSession::new(
            enc_w,
            enc_h,
            vt_codec,
            None,
            None,
            None,
            Some(vt_output_callback),
            cb_ctx_ptr,
        )
        .map_err(|e| {
            unsafe {
                drop(Box::from_raw(cb_ctx_ptr));
            }
            DomainError::Engine(format!("VideoToolbox 세션 생성 실패: {e:?}"))
        })?;

        let bool_true = cf::Boolean::value_true();
        let bool_false = cf::Boolean::value_false();
        let bitrate_num = cf::Number::from_i64(params.bitrate_bps.min(500_000_000) as i64);
        let fps_num = cf::Number::from_i32(params.fps as i32);
        let gop_num = cf::Number::from_i32(params.keyframe_interval_frames.max(1) as i32);
        let gop_dur = cf::Number::from_f64(1.0);

        let _ = session.set_prop(keys::real_time(), Some(bool_true.as_type_ref()));
        let _ = session.set_prop(
            keys::allow_frame_reordering(),
            Some(bool_false.as_type_ref()),
        );
        let _ = session.set_prop(keys::expected_frame_rate(), Some(fps_num.as_type_ref()));
        let _ = session.set_prop(keys::max_key_frame_interval(), Some(gop_num.as_type_ref()));
        let _ = session.set_prop(
            keys::max_key_frame_interval_duration(),
            Some(gop_dur.as_type_ref()),
        );
        let _ = session.set_prop(
            keys::color_primaries(),
            Some(cv::image_buf_attach::color_primaries::itu_r_709_2().as_type_ref()),
        );
        let _ = session.set_prop(
            keys::transfer_fn(),
            Some(cv::image_buf_attach::transfer_fn::itu_r_709_2().as_type_ref()),
        );
        let _ = session.set_prop(
            keys::ycbcr_matrix(),
            Some(cv::image_buf_attach::ycbcr_matrix::itu_r_709_2().as_type_ref()),
        );

        match params.rate_control {
            RateControlMode::Cbr => {
                if session
                    .set_prop(keys::constant_bit_rate(), Some(bitrate_num.as_type_ref()))
                    .is_err()
                {
                    let _ =
                        session.set_prop(keys::avarage_bit_rate(), Some(bitrate_num.as_type_ref()));
                }
            }
            RateControlMode::Vbr => {
                let _ = session.set_prop(keys::avarage_bit_rate(), Some(bitrate_num.as_type_ref()));
            }
            RateControlMode::Cqp(q) => {
                let quality = (1.0 - (q as f64 / 51.0)).clamp(0.1, 1.0);
                let q_num = cf::Number::from_f64(quality);
                let _ = session.set_prop(keys::quality(), Some(q_num.as_type_ref()));
            }
        }

        if vt_codec == cm::VideoCodec::HEVC {
            let _ = session.set_prop(
                keys::profile_lvl(),
                Some(profile_level::hevc::main_auto_lvl().as_type_ref()),
            );
        } else if vt_codec == cm::VideoCodec::H264 {
            let _ = session.set_prop(
                keys::profile_lvl(),
                Some(profile_level::h264::high_auto_lvl().as_type_ref()),
            );
        }

        session
            .prepare()
            .map_err(|e| DomainError::Engine(format!("VideoToolbox 준비 실패: {e:?}")))?;

        Ok(Self {
            session: SendVtSession(session),
            cb_ctx_ptr,
            rx,
            registry,
            params,
        })
    }
}

impl VideoEncoderSession for MacOsVideoToolboxEncoder {
    fn encode_frame(
        &mut self,
        frame: &CapturedFrame,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        let FrameSurfacePayload::ZeroCopyGpuHandle { raw_handle, .. } = &frame.payload else {
            return Ok(Vec::new());
        };
        let Some(img) = self.registry.take(*raw_handle) else {
            return Ok(Vec::new());
        };

        let pts = cm::Time::new(frame.pts_us as i64, 1_000_000);
        let dur = cm::Time::new((1_000_000 / self.params.fps.max(1)) as i64, 1_000_000);

        let frame_props = if force_keyframe {
            Some(cf::DictionaryOf::with_keys_values(
                &[vt::compression_properties::frame_keys::force_key_frame()],
                &[cf::Boolean::value_true().as_type_ref()],
            ))
        } else {
            None
        };

        let mut flags = None;
        self.session
            .0
            .encode_frame(
                &img.0,
                pts,
                dur,
                frame_props.as_deref(),
                std::ptr::null_mut(),
                &mut flags,
            )
            .map_err(|e| DomainError::Engine(format!("VideoToolbox 인코딩 실패: {e:?}")))?;

        self.drain_packets()
    }

    fn drain_packets(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        let mut packets = Vec::new();
        while let Ok(pkt) = self.rx.try_recv() {
            packets.push(pkt);
        }
        Ok(packets)
    }

    fn flush(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        let _ = self.session.0.complete_all();
        let mut packets = Vec::new();
        while let Ok(pkt) = self.rx.try_recv() {
            packets.push(pkt);
        }
        Ok(packets)
    }

    fn active_backend_label(&self) -> String {
        self.params.profile.display_name.clone()
    }
}

impl Drop for MacOsVideoToolboxEncoder {
    fn drop(&mut self) {
        let _ = self.session.0.complete_all();
        self.session.0.invalidate();
        unsafe {
            drop(Box::from_raw(self.cb_ctx_ptr));
        }
    }
}

fn parse_macos_display_id(source_id: Option<&str>) -> Option<u32> {
    source_id?.strip_prefix("display:")?.parse::<u32>().ok()
}

fn probe_macos_display_mode(display_id: u32, is_builtin: bool) -> (u32, u32, u32) {
    let fallback_w = unsafe { CGDisplayPixelsWide(display_id) }.max(1920) as u32;
    let fallback_h = unsafe { CGDisplayPixelsHigh(display_id) }.max(1080) as u32;
    let fallback_hz = if is_builtin { 120 } else { 60 };
    let mode = unsafe { CGDisplayCopyDisplayMode(display_id) };
    if !mode.is_null() {
        let w = unsafe { CGDisplayModeGetPixelWidth(mode) } as u32;
        let h = unsafe { CGDisplayModeGetPixelHeight(mode) } as u32;
        let hz = unsafe { CGDisplayModeGetRefreshRate(mode) }.round() as u32;
        unsafe {
            CGDisplayModeRelease(mode);
        }
        let safe_w = if w >= 320 { w } else { fallback_w };
        let safe_h = if h >= 240 { h } else { fallback_h };
        let safe_hz = if hz >= 30 { hz } else { fallback_hz };
        (safe_w, safe_h, safe_hz)
    } else {
        (fallback_w, fallback_h, fallback_hz)
    }
}

fn probe_macos_displays() -> Vec<CaptureSourceInfo> {
    let mut ids = [0u32; 32];
    let mut count = 0u32;
    let rc = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    let active_ids: Vec<u32> = if rc == 0 && count > 0 {
        ids[..(count as usize).min(ids.len())].to_vec()
    } else {
        vec![cg::DirectDisplayId::main().0]
    };

    let mut entries: Vec<(u32, bool, bool, u32, u32, u32)> = active_ids
        .into_iter()
        .map(|id| {
            let is_main = unsafe { CGDisplayIsMain(id) } != 0;
            let is_builtin = unsafe { CGDisplayIsBuiltin(id) } != 0;
            let (w, h, hz) = probe_macos_display_mode(id, is_builtin);
            (id, is_main, is_builtin, w, h, hz)
        })
        .collect();

    entries.sort_by_key(|(id, is_main, _, _, _, _)| (!*is_main, *id));

    entries
        .into_iter()
        .enumerate()
        .map(|(idx, (id, is_main, is_builtin, w, h, hz))| {
            let title = match (is_main, is_builtin) {
                (true, true) => format!(
                    "모니터 {} (주 모니터 / 내장)  {}x{} {}Hz",
                    idx + 1,
                    w,
                    h,
                    hz
                ),
                (true, false) => format!("모니터 {} (주 모니터)  {}x{} {}Hz", idx + 1, w, h, hz),
                (false, true) => format!("모니터 {} (내장)  {}x{} {}Hz", idx + 1, w, h, hz),
                (false, false) => format!("모니터 {}  {}x{} {}Hz", idx + 1, w, h, hz),
            };
            CaptureSourceInfo {
                id: format!("display:{id}"),
                title,
                is_display: true,
                width: w,
                height: h,
                refresh_hz: hz,
            }
        })
        .collect()
}

fn probe_macos_main_display() -> (u32, u32, u32) {
    let main = cg::DirectDisplayId::main().0;
    let is_builtin = unsafe { CGDisplayIsBuiltin(main) } != 0;
    probe_macos_display_mode(main, is_builtin)
}

fn probe_macos_chip_name() -> String {
    std::process::Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Apple Silicon (Metal)".to_string())
}

fn frontmost_macos_app() -> Option<(String, u32)> {
    unsafe extern "C" {
        fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
        fn objc_msgSend();
    }

    cidre::objc::ar_pool(|| {
        let ws = ns::Workspace::shared();
        let sel = unsafe { sel_registerName(c"frontmostApplication".as_ptr()) };
        if sel.is_null() {
            return None;
        }
        let send: unsafe extern "C" fn(*const c_void, *const c_void) -> *const ns::RunningApp =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        let app_ptr = unsafe { send((&*ws) as *const ns::Workspace as *const c_void, sel) };
        let app = unsafe { app_ptr.as_ref() }?;
        let pid = app.pid();
        if pid <= 0 {
            return None;
        }
        let name = app.localized_name()?.to_string();
        if name.is_empty() {
            return None;
        }
        Some((name, pid as u32))
    })
}

pub fn set_app_icon(png_bytes: &[u8]) {
    unsafe extern "C" {
        fn sel_registerName(name: *const std::ffi::c_char) -> *const std::ffi::c_void;
        fn objc_msgSend();
    }

    cidre::objc::ar_pool(|| {
        let data = cidre::ns::Data::with_bytes(png_bytes);
        let Some(image) = cidre::ns::Image::with_data(&data) else {
            return;
        };
        let app = cidre::ns::App::shared();
        let sel = unsafe { sel_registerName(c"setApplicationIconImage:".as_ptr()) };
        if sel.is_null() {
            return;
        }
        let send: unsafe extern "C" fn(
            *const std::ffi::c_void,
            *const std::ffi::c_void,
            *const std::ffi::c_void,
        ) = unsafe { std::mem::transmute(objc_msgSend as *const std::ffi::c_void) };
        unsafe {
            send(
                (&*app) as *const cidre::ns::App as *const std::ffi::c_void,
                sel,
                (&*image) as *const cidre::ns::Image as *const std::ffi::c_void,
            );
        }
    });
}

fn ns_string_utf8(text: &str) -> arc::R<ns::String> {
    ns::String::alloc()
        .init_with_bytes_length_encoding(text.as_ptr(), text.len(), ns::StringEncoding::Utf8)
        .unwrap_or_else(|| ns::str!(c"").retained())
}

fn tray_command_from_tag(tag: isize) -> Option<TrayCommand> {
    match tag {
        1 => Some(TrayCommand::ToggleRecord),
        2 => Some(TrayCommand::TakeScreenshot),
        3 => Some(TrayCommand::SaveReplay),
        4 => Some(TrayCommand::ToggleReplayBuffer),
        5 => Some(TrayCommand::OpenOutputFolder),
        6 => Some(TrayCommand::ShowWindow),
        7 => Some(TrayCommand::Quit),
        _ => None,
    }
}

fn format_status_bar_title(status: &TrayStatus) -> String {
    if status.is_recording {
        format!(" REC {}", status.timecode)
    } else if status.is_preparing {
        " 준비 중".to_string()
    } else {
        String::new()
    }
}

fn format_replay_duration_label(secs: u32) -> String {
    if secs.is_multiple_of(60) {
        format!("{}분", secs / 60)
    } else {
        format!("{secs}초")
    }
}

#[repr(C)]
struct StatusBarTargetInner {
    tx: Sender<TrayCommand>,
}

define_obj_type!(
    StatusBarTarget,
    StatusBarTargetInner,
    SMOOTHCAP_STATUS_BAR_TARGET
);

#[objc::add_methods]
impl StatusBarTarget {
    #[objc::overrides(onStatusMenuItem:)]
    fn on_status_menu_item(&mut self, sender: &ns::MenuItem) {
        if let Some(cmd) = tray_command_from_tag(sender.tag()) {
            let _ = self.inner().tx.try_send(cmd);
        }
    }
}

struct MacOsStatusBar {
    status_item: *mut c_void,
    _menu: arc::R<ns::Menu>,
    _target: arc::R<StatusBarTarget>,
    record_item: arc::R<ns::MenuItem>,
    save_replay_item: arc::R<ns::MenuItem>,
    toggle_replay_item: arc::R<ns::MenuItem>,
}

impl Drop for MacOsStatusBar {
    fn drop(&mut self) {
        unsafe extern "C" {
            fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
            fn objc_msgSend();
        }
        if !self.status_item.is_null() {
            let bar = ns::StatusBar::system();
            let sel = unsafe { sel_registerName(c"removeStatusItem:".as_ptr()) };
            if !sel.is_null() {
                let send: unsafe extern "C" fn(*const c_void, *const c_void, *mut c_void) =
                    unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
                unsafe {
                    send(
                        (&*bar) as *const ns::StatusBar as *const c_void,
                        sel,
                        self.status_item,
                    );
                }
            }
            unsafe {
                CFRelease(self.status_item as *const c_void);
            }
            self.status_item = std::ptr::null_mut();
        }
    }
}

thread_local! {
    static MACOS_STATUS_BAR: RefCell<Option<MacOsStatusBar>> = const { RefCell::new(None) };
}

fn add_status_menu_item(
    menu: &mut ns::Menu,
    title: &str,
    tag: isize,
    target: &StatusBarTarget,
    action_sel: &objc::Sel,
    enabled: bool,
) -> arc::R<ns::MenuItem> {
    let ns_title = ns_string_utf8(title);
    let empty_key = ns::str!(c"");
    let mut item =
        ns::MenuItem::with_title_action_key_equivalent(&ns_title, Some(action_sel), empty_key);
    item.set_tag(tag);
    item.set_target(Some(target));
    item.set_enabled(enabled);
    menu.add_item(&item);
    item
}

pub fn install_status_bar(icon_png_bytes: &[u8]) -> Option<Receiver<TrayCommand>> {
    unsafe extern "C" {
        fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
        fn objc_msgSend();
    }

    let (tx, rx) = bounded(16);
    let installed = cidre::objc::ar_pool(|| {
        let bar = ns::StatusBar::system();
        let sel_item = unsafe { sel_registerName(c"statusItemWithLength:".as_ptr()) };
        let sel_button = unsafe { sel_registerName(c"button".as_ptr()) };
        let sel_set_image = unsafe { sel_registerName(c"setImage:".as_ptr()) };
        let sel_set_image_pos = unsafe { sel_registerName(c"setImagePosition:".as_ptr()) };
        let sel_set_tooltip = unsafe { sel_registerName(c"setToolTip:".as_ptr()) };
        let sel_set_menu = unsafe { sel_registerName(c"setMenu:".as_ptr()) };
        let action_sel_ptr = unsafe { sel_registerName(c"onStatusMenuItem:".as_ptr()) };
        if sel_item.is_null()
            || sel_button.is_null()
            || sel_set_menu.is_null()
            || action_sel_ptr.is_null()
        {
            return false;
        }
        let action_sel = unsafe { &*(action_sel_ptr as *const objc::Sel) };

        let create_item: unsafe extern "C" fn(*const c_void, *const c_void, f64) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        let status_item = unsafe {
            create_item(
                (&*bar) as *const ns::StatusBar as *const c_void,
                sel_item,
                -1.0,
            )
        };
        if status_item.is_null() {
            return false;
        }
        unsafe {
            CFRetain(status_item as *const c_void);
        }

        let get_button: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        let button = unsafe { get_button(status_item, sel_button) };
        if !button.is_null() {
            let data = ns::Data::with_bytes(icon_png_bytes);
            if let Some(mut img) = ns::Image::with_data(&data) {
                img.set_size(ns::Size {
                    width: 18.0,
                    height: 18.0,
                });
                let set_img: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
                    unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
                unsafe {
                    set_img(
                        button,
                        sel_set_image,
                        (&*img) as *const ns::Image as *const c_void,
                    );
                }
            }
            if !sel_set_image_pos.is_null() {
                let set_pos: unsafe extern "C" fn(*mut c_void, *const c_void, usize) =
                    unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
                unsafe {
                    set_pos(button, sel_set_image_pos, 2);
                }
            }
            if !sel_set_tooltip.is_null() {
                let tooltip = ns_string_utf8("SmoothCap");
                let set_tip: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
                    unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
                unsafe {
                    set_tip(
                        button,
                        sel_set_tooltip,
                        (&*tooltip) as *const ns::String as *const c_void,
                    );
                }
            }
        }

        let target = StatusBarTarget::with(StatusBarTargetInner { tx });
        let menu_title = ns_string_utf8("SmoothCap");
        let mut menu = ns::Menu::with_title(&menu_title);
        menu.set_autoenables_items(false);

        let record_item =
            add_status_menu_item(&mut menu, "녹화 시작", 1, &target, action_sel, true);
        let _ = add_status_menu_item(&mut menu, "화면 캡처", 2, &target, action_sel, true);
        let save_replay_item = add_status_menu_item(
            &mut menu,
            "리플레이 저장 (30초)",
            3,
            &target,
            action_sel,
            false,
        );
        let toggle_replay_item = add_status_menu_item(
            &mut menu,
            "리플레이 버퍼 켜기",
            4,
            &target,
            action_sel,
            true,
        );
        menu.add_item(&ns::MenuItem::separator_item());
        let _ = add_status_menu_item(&mut menu, "저장 폴더 열기", 5, &target, action_sel, true);
        let _ = add_status_menu_item(&mut menu, "SmoothCap 창 열기", 6, &target, action_sel, true);
        menu.add_item(&ns::MenuItem::separator_item());
        let _ = add_status_menu_item(&mut menu, "SmoothCap 종료", 7, &target, action_sel, true);

        let set_menu: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
            unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
        unsafe {
            set_menu(
                status_item,
                sel_set_menu,
                (&*menu) as *const ns::Menu as *const c_void,
            );
        }

        MACOS_STATUS_BAR.with(|slot| {
            *slot.borrow_mut() = Some(MacOsStatusBar {
                status_item,
                _menu: menu,
                _target: target,
                record_item,
                save_replay_item,
                toggle_replay_item,
            });
        });
        true
    });

    if installed { Some(rx) } else { None }
}

pub fn update_status_bar(status: &TrayStatus) {
    unsafe extern "C" {
        fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
        fn objc_msgSend();
    }

    cidre::objc::ar_pool(|| {
        MACOS_STATUS_BAR.with(|slot| {
            let mut guard = slot.borrow_mut();
            let Some(bar) = guard.as_mut() else {
                return;
            };

            let rec_title = if status.is_recording {
                "녹화 중지"
            } else if status.is_preparing {
                "녹화 준비 중..."
            } else {
                "녹화 시작"
            };
            bar.record_item.set_title(&ns_string_utf8(rec_title));
            bar.record_item.set_enabled(!status.is_preparing);

            let dur_label = format_replay_duration_label(status.replay_duration_secs);
            bar.save_replay_item
                .set_title(&ns_string_utf8(&format!("리플레이 저장 ({dur_label})")));
            bar.save_replay_item.set_enabled(status.replay_armed);

            let toggle_title = if status.replay_armed {
                "리플레이 버퍼 끄기"
            } else {
                "리플레이 버퍼 켜기"
            };
            bar.toggle_replay_item
                .set_title(&ns_string_utf8(toggle_title));

            let sel_button = unsafe { sel_registerName(c"button".as_ptr()) };
            let sel_set_title = unsafe { sel_registerName(c"setTitle:".as_ptr()) };
            if !bar.status_item.is_null() && !sel_button.is_null() && !sel_set_title.is_null() {
                let get_button: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
                    unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
                let button = unsafe { get_button(bar.status_item, sel_button) };
                if !button.is_null() {
                    let title = ns_string_utf8(&format_status_bar_title(status));
                    let set_title: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
                        unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
                    unsafe {
                        set_title(
                            button,
                            sel_set_title,
                            (&*title) as *const ns::String as *const c_void,
                        );
                    }
                }
            }
        });
    });
}

const AAC_INPUT_DEPLETED_STATUS: i32 = 0x7363_656f;

struct AacInputCtx {
    ptr: *const f32,
    total_frames: usize,
    offset_frames: usize,
    channels: usize,
}

extern "C-unwind" fn aac_fill_input_proc(
    _converter: &at::audio::Converter,
    io_number_data_packets: &mut u32,
    io_data: &mut cat::audio::BufList<1>,
    _out_packet_desc: *mut *mut cat::audio::StreamPacketDesc,
    user_data: *mut AacInputCtx,
) -> os::Status {
    let ctx = unsafe { &mut *user_data };
    let remaining = ctx.total_frames.saturating_sub(ctx.offset_frames);
    if remaining == 0 {
        *io_number_data_packets = 0;
        io_data.buffers[0].data_bytes_size = 0;
        io_data.buffers[0].data = std::ptr::null_mut();
        return os::Status(AAC_INPUT_DEPLETED_STATUS);
    }
    let give = (*io_number_data_packets as usize).min(remaining).max(1);
    let byte_offset = ctx.offset_frames * ctx.channels;
    let byte_len = give * ctx.channels * std::mem::size_of::<f32>();
    io_data.number_buffers = 1;
    io_data.buffers[0].number_channels = ctx.channels as u32;
    io_data.buffers[0].data_bytes_size = byte_len as u32;
    io_data.buffers[0].data = unsafe { ctx.ptr.add(byte_offset) as *mut u8 };
    ctx.offset_frames += give;
    *io_number_data_packets = give as u32;
    os::Status::NO_ERR
}

struct MacOsAacEncoder {
    converter: at::audio::ConverterRef,
    sample_rate: u32,
    channels: u16,
    scratch_out: Vec<u8>,
    audio_specific_config: Option<Vec<u8>>,
    pcm_queue: Vec<f32>,
    base_pts_us: Option<u64>,
    encoded_sample_frames: u64,
}

impl MacOsAacEncoder {
    fn new(params: AudioEncoderStartParams) -> Result<Self, DomainError> {
        let sample_rate = params.sample_rate.max(8_000);
        let channels = params.channels.clamp(1, 2);
        let src_fmt =
            cat::audio::StreamBasicDesc::common_f32(sample_rate as f64, channels as u32, true);
        let dst_fmt = cat::audio::StreamBasicDesc {
            sample_rate: sample_rate as f64,
            format: cat::audio::Format::MPEG4_AAC,
            format_flags: cat::audio::FormatFlags(0),
            bytes_per_packet: 0,
            frames_per_packet: 1024,
            bytes_per_frame: 0,
            channels_per_frame: channels as u32,
            bits_per_channel: 0,
            reserved: 0,
        };

        let mut converter =
            at::audio::ConverterRef::with_formats(&src_fmt, &dst_fmt).map_err(|e| {
                DomainError::Engine(format!("AudioToolbox AAC 인코더 생성 실패: {e:?}"))
            })?;

        let target_bps = params.bitrate_bps.clamp(64_000, 320_000);
        let chosen_bps = converter
            .applicable_encode_bit_rates()
            .ok()
            .and_then(|ranges| pick_closest_bitrate(&ranges, target_bps))
            .unwrap_or(target_bps);
        let _ = converter.set_encode_bit_rate(chosen_bps);
        let _ = converter.set_codec_quality(at::audio::ConverterQuality::MAX);

        let max_packet_bytes =
            converter.max_output_packet_size().unwrap_or(2048).max(1024) as usize;
        let audio_specific_config = converter
            .compression_magic_cookie()
            .ok()
            .and_then(|cookie| extract_asc_from_esds_cookie(&cookie));

        Ok(Self {
            converter,
            sample_rate,
            channels,
            scratch_out: vec![0u8; max_packet_bytes],
            audio_specific_config,
            pcm_queue: Vec::with_capacity(4096 * channels as usize),
            base_pts_us: None,
            encoded_sample_frames: 0,
        })
    }

    fn drain_encoded_packets(
        &mut self,
        track_index: u8,
    ) -> Result<Vec<EncodedAudioPacket>, DomainError> {
        let ch = self.channels as usize;
        let mut out = Vec::new();

        while self.pcm_queue.len() >= 1024 * ch {
            let total_frames = self.pcm_queue.len() / ch;
            let mut ctx = AacInputCtx {
                ptr: self.pcm_queue.as_ptr(),
                total_frames,
                offset_frames: 0,
                channels: ch,
            };
            let mut out_packet_count = 1u32;
            let mut pkt_desc = cat::audio::StreamPacketDesc::default();
            let mut out_list = cat::audio::BufList::<1> {
                number_buffers: 1,
                buffers: [cat::audio::Buf {
                    number_channels: self.channels as u32,
                    data_bytes_size: self.scratch_out.len() as u32,
                    data: self.scratch_out.as_mut_ptr(),
                }],
            };

            let res = unsafe {
                self.converter.fill_complex_buffer(
                    aac_fill_input_proc,
                    &mut ctx as *mut AacInputCtx,
                    &mut out_packet_count,
                    &mut out_list,
                    &mut pkt_desc as *mut cat::audio::StreamPacketDesc,
                )
            };

            let consumed_samples = ctx.offset_frames * ch;
            if consumed_samples > 0 {
                self.pcm_queue.drain(..consumed_samples);
            }

            let ok_or_need_more = match res {
                Ok(()) => true,
                Err(err) if err.0.get() == AAC_INPUT_DEPLETED_STATUS => true,
                Err(_) => false,
            };

            if ok_or_need_more && out_packet_count > 0 {
                let start = pkt_desc.start_offset.max(0) as usize;
                let size = if pkt_desc.data_byte_size > 0 {
                    pkt_desc.data_byte_size as usize
                } else {
                    out_list.buffers[0].data_bytes_size as usize
                };
                if size > 0 && start + size <= self.scratch_out.len() {
                    let base = self.base_pts_us.unwrap_or(0);
                    let pts_us =
                        base + (self.encoded_sample_frames * 1_000_000) / self.sample_rate as u64;
                    let duration_us = (1024_u64 * 1_000_000) / self.sample_rate as u64;
                    self.encoded_sample_frames += 1024;
                    out.push(EncodedAudioPacket {
                        codec: AudioCodec::Aac,
                        pts_us,
                        duration_us,
                        sample_frames: 1024,
                        track_index,
                        sample_rate: self.sample_rate,
                        channels: self.channels,
                        data: Arc::from(&self.scratch_out[start..start + size]),
                    });
                    continue;
                }
            }

            if consumed_samples == 0 || !ok_or_need_more {
                break;
            }
        }
        Ok(out)
    }
}

impl AudioEncoderSession for MacOsAacEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Aac
    }

    fn audio_specific_config(&self) -> Option<Vec<u8>> {
        self.audio_specific_config.clone()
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
        self.drain_encoded_packets(track_index)
    }

    fn flush(&mut self, track_index: u8) -> Result<Vec<EncodedAudioPacket>, DomainError> {
        let ch = self.channels as usize;
        if !self.pcm_queue.is_empty() {
            let rem = self.pcm_queue.len() % (1024 * ch);
            if rem > 0 {
                self.pcm_queue
                    .resize(self.pcm_queue.len() + (1024 * ch - rem), 0.0);
            }
        }
        self.drain_encoded_packets(track_index)
    }
}

fn pick_closest_bitrate(ranges: &[cat::audio::ValueRange], target_bps: u32) -> Option<u32> {
    let target = target_bps as f64;
    let mut best: Option<(f64, u32)> = None;
    for r in ranges {
        if r.min <= 0.0 && r.max <= 0.0 {
            continue;
        }
        let candidate = target.clamp(r.min, r.max.max(r.min));
        let dist = (candidate - target).abs();
        if best.is_none_or(|(b_dist, _)| dist < b_dist) {
            best = Some((dist, candidate.round() as u32));
        }
    }
    best.map(|(_, bps)| bps)
}

fn extract_asc_from_esds_cookie(cookie: &[u8]) -> Option<Vec<u8>> {
    if cookie.len() == 2 {
        return Some(cookie.to_vec());
    }
    let mut i = 0usize;
    while i + 2 < cookie.len() {
        let tag = cookie[i];
        i += 1;
        let mut len = 0usize;
        let mut count = 0usize;
        while i < cookie.len() && count < 4 {
            let b = cookie[i];
            i += 1;
            count += 1;
            len = (len << 7) | (b & 0x7F) as usize;
            if (b & 0x80) == 0 {
                break;
            }
        }
        if tag == 0x05 && len >= 2 && i + len <= cookie.len() {
            return Some(cookie[i..i + len].to_vec());
        }
        if tag == 0x03 {
            i = i.saturating_add(3);
        } else if tag == 0x04 {
            i = i.saturating_add(13);
        } else {
            i = i.saturating_add(len);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_macos_display_ids() {
        assert_eq!(
            parse_macos_display_id(Some("display:69733382")),
            Some(69733382)
        );
        assert_eq!(parse_macos_display_id(Some("main-display")), None);
        assert_eq!(parse_macos_display_id(None), None);
    }

    #[test]
    fn probes_at_least_one_active_macos_display() {
        let displays = probe_macos_displays();
        assert!(!displays.is_empty());
        assert!(displays[0].id.starts_with("display:"));
        assert!(displays[0].width >= 320);
        assert!(displays[0].height >= 240);
    }

    #[test]
    fn maps_status_bar_tags_and_titles() {
        assert_eq!(tray_command_from_tag(1), Some(TrayCommand::ToggleRecord));
        assert_eq!(tray_command_from_tag(2), Some(TrayCommand::TakeScreenshot));
        assert_eq!(tray_command_from_tag(3), Some(TrayCommand::SaveReplay));
        assert_eq!(
            tray_command_from_tag(4),
            Some(TrayCommand::ToggleReplayBuffer)
        );
        assert_eq!(
            tray_command_from_tag(5),
            Some(TrayCommand::OpenOutputFolder)
        );
        assert_eq!(tray_command_from_tag(6), Some(TrayCommand::ShowWindow));
        assert_eq!(tray_command_from_tag(7), Some(TrayCommand::Quit));
        assert_eq!(tray_command_from_tag(99), None);

        let idle = TrayStatus {
            is_recording: false,
            is_preparing: false,
            timecode: "00:00:00".to_string(),
            replay_armed: false,
            replay_duration_secs: 30,
        };
        assert_eq!(format_status_bar_title(&idle), "");

        let live = TrayStatus {
            is_recording: true,
            is_preparing: false,
            timecode: "00:01:24".to_string(),
            replay_armed: true,
            replay_duration_secs: 120,
        };
        assert_eq!(format_status_bar_title(&live), " REC 00:01:24");
        assert_eq!(format_replay_duration_label(30), "30초");
        assert_eq!(format_replay_duration_label(120), "2분");
    }
}
