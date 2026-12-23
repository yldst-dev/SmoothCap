use crossbeam_channel::{Receiver, Sender, bounded};
use libloading::Library;
use parking_lot::Mutex;
use smoothcap_domain::{
    AudioCodec, AudioEncoderSession, AudioEncoderStartParams, CaptureBackendKind, CaptureSession,
    CaptureSourceInfo, CaptureStartParams, CapturedFrame, DetectedGame, DomainError,
    EncodedAudioPacket, EncodedVideoPacket, EncoderBackendKind, EncoderProfile, EncoderStartParams,
    FrameSurfacePayload, HardwareCapabilities, NativeGpuHandleKind, PermissionStatus, PixelFormat,
    PlatformAdapter, VideoCodec, VideoEncoderSession, detect_anti_cheat_modules,
};
use smoothcap_hook_win::injector::HookIpcConsumer;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator, IMFSample,
    IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFAudioFormat_AAC,
    MFAudioFormat_PCM, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Audio, MFMediaType_Video,
    MFSampleExtension_CleanPoint, MFStartup, MFT_CATEGORY_AUDIO_ENCODER,
    MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive,
};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR};
use windows_capture::capture::{CaptureControl, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};

const PCI_VENDOR_NVIDIA: u32 = 0x10DE;
const PCI_VENDOR_AMD: u32 = 0x1002;
const PCI_VENDOR_INTEL: u32 = 0x8086;

struct DetectedAdapter {
    adapter_index: u32,
    vendor_id: u32,
    name: String,
}

struct SendD3dTexture(ID3D11Texture2D);
unsafe impl Send for SendD3dTexture {}

struct WinSurfaceRegistry {
    next_id: AtomicU64,
    pending: Mutex<VecDeque<(u64, SendD3dTexture)>>,
}

impl WinSurfaceRegistry {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            pending: Mutex::new(VecDeque::with_capacity(4)),
        }
    }

    fn insert(&self, tex: ID3D11Texture2D) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.pending.lock();
        while guard.len() >= 3 {
            guard.pop_front();
        }
        guard.push_back((id, SendD3dTexture(tex)));
        id
    }

    fn take(&self, id: u64) -> Option<ID3D11Texture2D> {
        let mut guard = self.pending.lock();
        let mut found = None;
        while let Some((k, v)) = guard.pop_front() {
            if k == id {
                found = Some(v.0);
                break;
            }
            if k > id {
                guard.push_front((k, v));
                break;
            }
        }
        found
    }

    fn clear(&self) {
        self.pending.lock().clear();
    }
}

pub struct WindowsPlatformAdapter {
    registry: Arc<WinSurfaceRegistry>,
    primary_adapter_index: u32,
    has_nvidia: bool,
    has_amd_radeon: bool,
    has_intel: bool,
    gpu_name: String,
    native_width: u32,
    native_height: u32,
    max_hz: u32,
}

impl WindowsPlatformAdapter {
    pub fn new() -> Self {
        let adapters = probe_dxgi_adapters();
        let has_nvenc_dll = unsafe { Library::new("nvEncodeAPI64.dll").is_ok() };
        let has_amf_dll = unsafe { Library::new("amfrt64.dll").is_ok() };
        let has_qsv_dll =
            unsafe { Library::new("libmfx64.dll").is_ok() || Library::new("libvpl.dll").is_ok() };

        let has_nvidia = has_nvenc_dll || adapters.iter().any(|a| a.vendor_id == PCI_VENDOR_NVIDIA);
        let has_amd_radeon = has_amf_dll || adapters.iter().any(|a| a.vendor_id == PCI_VENDOR_AMD);
        let has_intel = has_qsv_dll || adapters.iter().any(|a| a.vendor_id == PCI_VENDOR_INTEL);

        let preferred = adapters
            .iter()
            .find(|a| a.vendor_id == PCI_VENDOR_NVIDIA || a.vendor_id == PCI_VENDOR_AMD)
            .or_else(|| adapters.first());

        let (primary_adapter_index, gpu_name) = match preferred {
            Some(a) => (a.adapter_index, a.name.clone()),
            None => (0, "DirectX 12 GPU".to_string()),
        };

        let (native_width, native_height, max_hz) = probe_primary_display_mode();
        Self {
            registry: Arc::new(WinSurfaceRegistry::new()),
            primary_adapter_index,
            has_nvidia,
            has_amd_radeon,
            has_intel,
            gpu_name,
            native_width,
            native_height,
            max_hz,
        }
    }
}

impl Default for WindowsPlatformAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformAdapter for WindowsPlatformAdapter {
    fn probe_capabilities(&self) -> HardwareCapabilities {
        let mut encoders = Vec::new();
        if self.has_nvidia {
            encoders.push(EncoderProfile {
                id: "nvenc-av1".to_string(),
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
                id: "nvenc-hevc".to_string(),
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
                id: "nvenc-h264".to_string(),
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
        if self.has_amd_radeon {
            encoders.push(EncoderProfile {
                id: "amf-av1".to_string(),
                display_name: "AMD Radeon AMF AV1".to_string(),
                backend: EncoderBackendKind::AmdAmf,
                codec: VideoCodec::Av1,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "amf-hevc".to_string(),
                display_name: "AMD Radeon AMF HEVC".to_string(),
                backend: EncoderBackendKind::AmdAmf,
                codec: VideoCodec::Hevc,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "amf-h264".to_string(),
                display_name: "AMD Radeon AMF H.264".to_string(),
                backend: EncoderBackendKind::AmdAmf,
                codec: VideoCodec::H264,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 4096,
                max_height: 4096,
                max_fps: 240,
            });
        }
        if self.has_intel {
            encoders.push(EncoderProfile {
                id: "qsv-av1".to_string(),
                display_name: "Intel QuickSync AV1".to_string(),
                backend: EncoderBackendKind::IntelQuickSync,
                codec: VideoCodec::Av1,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
            encoders.push(EncoderProfile {
                id: "qsv-hevc".to_string(),
                display_name: "Intel QuickSync HEVC".to_string(),
                backend: EncoderBackendKind::IntelQuickSync,
                codec: VideoCodec::Hevc,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 7680,
                max_height: 4320,
                max_fps: 240,
            });
        }
        if encoders.is_empty() {
            encoders.push(EncoderProfile {
                id: "mft-hevc".to_string(),
                display_name: "Hardware HEVC".to_string(),
                backend: EncoderBackendKind::SoftwareFallback,
                codec: VideoCodec::Hevc,
                hardware_accelerated: true,
                supports_split_frame: false,
                max_width: 3840,
                max_height: 2160,
                max_fps: 240,
            });
        }

        HardwareCapabilities {
            os_name: "Windows".to_string(),
            gpu_name: self.gpu_name.clone(),
            available_encoders: encoders,
            available_capture_modes: vec![
                CaptureBackendKind::Auto,
                CaptureBackendKind::WindowsGraphicsCapture,
                CaptureBackendKind::WindowsDxgiDuplication,
                CaptureBackendKind::WindowsDx12Hook,
            ],
            available_sources: vec![CaptureSourceInfo {
                id: "primary-monitor".to_string(),
                title: format!(
                    "주 모니터 ({}x{} @ {}Hz)",
                    self.native_width, self.native_height, self.max_hz
                ),
                is_display: true,
                width: self.native_width,
                height: self.native_height,
                refresh_hz: self.max_hz,
            }],
            mic_devices: Vec::new(),
            max_display_hz: self.max_hz,
            native_width: self.native_width,
            native_height: self.native_height,
            permissions: PermissionStatus::default(),
        }
    }

    fn detect_active_game(&self) -> Option<DetectedGame> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let mut title_buf = [0u16; 256];
        let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) } as usize;
        let display_title = String::from_utf16_lossy(&title_buf[..title_len])
            .trim()
            .to_string();
        if display_title.is_empty() {
            return None;
        }

        let mut rect = windows::Win32::Foundation::RECT::default();
        let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
        let width = (rect.right - rect.left).max(320) as u32;
        let height = (rect.bottom - rect.top).max(240) as u32;

        let process_name = query_process_name(pid).unwrap_or_else(|| display_title.clone());
        let modules = enumerate_process_modules(pid);
        let anti_cheat_detected = detect_anti_cheat_modules(&modules);
        let graphics_api = if modules.iter().any(|m| m.eq_ignore_ascii_case("d3d12.dll")) {
            "DirectX 12"
        } else if modules
            .iter()
            .any(|m| m.eq_ignore_ascii_case("vulkan-1.dll"))
        {
            "Vulkan"
        } else if modules.iter().any(|m| m.eq_ignore_ascii_case("d3d11.dll")) {
            "DirectX 11"
        } else {
            "WGC"
        };

        Some(DetectedGame {
            process_name,
            display_title,
            pid,
            width,
            height,
            refresh_hz: self.max_hz,
            graphics_api: graphics_api.to_string(),
            anti_cheat_detected,
        })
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
        if params.mode == CaptureBackendKind::WindowsDx12Hook
            && params.allow_low_level_hook
            && let Some(pid) = params.target_pid
        {
            let modules = enumerate_process_modules(pid);
            if let Ok(consumer) = HookIpcConsumer::attach(pid, true, &modules) {
                return Ok(Box::new(WindowsHookCaptureSession {
                    consumer,
                    start: Instant::now(),
                }));
            }
        }
        Ok(Box::new(WgcCaptureSession::start(
            params,
            Arc::clone(&self.registry),
        )?))
    }

    fn create_encoder(
        &self,
        params: EncoderStartParams,
    ) -> Result<Box<dyn VideoEncoderSession>, DomainError> {
        Ok(Box::new(WindowsHardwareEncoderSession::new(
            params,
            self.primary_adapter_index,
            Arc::clone(&self.registry),
        )?))
    }

    fn create_audio_encoder(
        &self,
        params: AudioEncoderStartParams,
    ) -> Result<Box<dyn AudioEncoderSession>, DomainError> {
        Ok(Box::new(WindowsMfAacEncoder::new(params)?))
    }

    fn default_output_dir(&self) -> PathBuf {
        dirs::video_dir()
            .unwrap_or_else(|| PathBuf::from("C:\\Videos"))
            .join("SmoothCap")
    }

    fn disk_free_bytes(&self, path: &Path) -> u64 {
        let probe = if path.exists() {
            path
        } else {
            path.parent().unwrap_or(Path::new("C:\\"))
        };
        let wide: Vec<u16> = probe
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut free_avail = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_avail), None, None)
        };
        if ok.is_ok() { free_avail } else { 0 }
    }

    fn open_in_file_manager(&self, path: &Path) -> Result<(), DomainError> {
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map_err(|e| DomainError::Engine(e.to_string()))?;
        Ok(())
    }

    fn pick_output_folder(
        &self,
        initial_dir: &Path,
    ) -> Option<Result<Option<PathBuf>, DomainError>> {
        Some(open_windows_explorer_folder_picker(initial_dir))
    }

    fn process_memory_mb(&self) -> f32 {
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        };
        if ok.is_ok() {
            counters.WorkingSetSize as f32 / (1024.0 * 1024.0)
        } else {
            34.0
        }
    }

    fn gpu_encode_utilization_percent(&self) -> f32 {
        0.5
    }
}

fn open_windows_explorer_folder_picker(initial_dir: &Path) -> Result<Option<PathBuf>, DomainError> {
    unsafe {
        let co_initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| -> Result<Option<PathBuf>, DomainError> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(|e| {
                    DomainError::Engine(format!("탐색기 대화상자 초기화 실패: {e}"))
                })?;

            let mut opts = dialog
                .GetOptions()
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
            dialog
                .SetOptions(opts)
                .map_err(|e| DomainError::Engine(e.to_string()))?;

            let title: Vec<u16> = "SmoothCap 저장 폴더 선택\0".encode_utf16().collect();
            let ok_label: Vec<u16> = "이 폴더 선택\0".encode_utf16().collect();
            let _ = dialog.SetTitle(PCWSTR(title.as_ptr()));
            let _ = dialog.SetOkButtonLabel(PCWSTR(ok_label.as_ptr()));

            if initial_dir.exists() {
                let wide_dir: Vec<u16> = initial_dir
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                if let Ok(item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide_dir.as_ptr()), None)
                {
                    let _ = dialog.SetFolder(&item);
                }
            }

            if dialog.Show(None).is_err() {
                return Ok(None);
            }

            let item = dialog
                .GetResult()
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            let raw_path = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            let path_str = raw_path
                .to_string()
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            CoTaskMemFree(Some(raw_path.0 as *const std::ffi::c_void));
            Ok(Some(PathBuf::from(path_str)))
        })();
        if co_initialized {
            CoUninitialize();
        }
        result
    }
}

struct WindowsHookCaptureSession {
    consumer: HookIpcConsumer,
    start: Instant,
}

impl CaptureSession for WindowsHookCaptureSession {
    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>, DomainError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        while Instant::now() < deadline {
            if let Some(desc) = self.consumer.poll_frame() {
                return Ok(Some(CapturedFrame {
                    width: desc.width,
                    height: desc.height,
                    format: PixelFormat::Bgra8,
                    pts_us: desc.pts_ns / 1000,
                    capture_latency_us: 450,
                    payload: FrameSurfacePayload::ZeroCopyGpuHandle {
                        kind: NativeGpuHandleKind::DxgiSharedNtHandle,
                        raw_handle: desc.shared_handle,
                        modifier: 0,
                        stride: desc.stride,
                    },
                }));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = self.start.elapsed();
        Ok(None)
    }

    fn latest_screenshot_bgra(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>, DomainError> {
        Ok(None)
    }

    fn active_engine_label(&self) -> String {
        "DirectX 12 / DX11 Hook".to_string()
    }

    fn stop(&mut self) {}
}

struct WgcFlags {
    tx: Sender<CapturedFrame>,
    registry: Arc<WinSurfaceRegistry>,
    screenshot_req: Arc<AtomicBool>,
    screenshot_tx: Sender<(u32, u32, Vec<u8>)>,
    started: Instant,
}

struct WgcHandler {
    flags: WgcFlags,
}

impl GraphicsCaptureApiHandler for WgcHandler {
    type Flags = WgcFlags;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: windows_capture::capture::Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { flags: ctx.flags })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let width = frame.width();
        let height = frame.height();
        let pts_us = self.flags.started.elapsed().as_micros() as u64;

        if self.flags.screenshot_req.swap(false, Ordering::SeqCst)
            && let Ok(buf) = frame.buffer()
        {
            let mut scratch = Vec::new();
            let raw = buf.as_nopadding_buffer(&mut scratch);
            let _ = self
                .flags
                .screenshot_tx
                .try_send((width, height, raw.to_vec()));
        }

        let retained_tex = frame.as_raw_texture().clone();
        let token = self.flags.registry.insert(retained_tex);
        let captured = CapturedFrame {
            width,
            height,
            format: PixelFormat::Bgra8,
            pts_us,
            capture_latency_us: 700,
            payload: FrameSurfacePayload::ZeroCopyGpuHandle {
                kind: NativeGpuHandleKind::D3D11Texture2D,
                raw_handle: token,
                modifier: 0,
                stride: width * 4,
            },
        };
        let _ = self.flags.tx.try_send(captured);
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

struct WgcCaptureSession {
    control: Option<CaptureControl<WgcHandler, Box<dyn std::error::Error + Send + Sync>>>,
    rx: Receiver<CapturedFrame>,
    registry: Arc<WinSurfaceRegistry>,
    screenshot_req: Arc<AtomicBool>,
    screenshot_rx: Receiver<(u32, u32, Vec<u8>)>,
}

impl WgcCaptureSession {
    fn start(
        params: CaptureStartParams,
        registry: Arc<WinSurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        let monitor = Monitor::primary()
            .map_err(|e| DomainError::Engine(format!("주 모니터 탐색 실패: {e}")))?;
        let (tx, rx) = bounded(4);
        let (screenshot_tx, screenshot_rx) = bounded(1);
        let screenshot_req = Arc::new(AtomicBool::new(false));

        let interval = Duration::from_micros(1_000_000 / params.fps.max(1) as u64);
        let settings = Settings::new(
            monitor,
            if params.capture_cursor {
                CursorCaptureSettings::WithCursor
            } else {
                CursorCaptureSettings::WithoutCursor
            },
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Custom(interval),
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            WgcFlags {
                tx,
                registry: Arc::clone(&registry),
                screenshot_req: Arc::clone(&screenshot_req),
                screenshot_tx,
                started: Instant::now(),
            },
        );

        let control = WgcHandler::start_free_threaded(settings)
            .map_err(|e| DomainError::Engine(format!("WGC Free-Threaded 시작 실패: {e}")))?;

        Ok(Self {
            control: Some(control),
            rx,
            registry,
            screenshot_req,
            screenshot_rx,
        })
    }
}

impl CaptureSession for WgcCaptureSession {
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
        self.screenshot_req.store(true, Ordering::SeqCst);
        Ok(self
            .screenshot_rx
            .recv_timeout(Duration::from_millis(400))
            .ok())
    }

    fn active_engine_label(&self) -> String {
        "Windows Graphics Capture".to_string()
    }

    fn stop(&mut self) {
        if let Some(ctrl) = self.control.take() {
            let _ = ctrl.stop();
        }
        self.registry.clear();
    }
}

struct WindowsHardwareEncoderSession {
    params: EncoderStartParams,
    registry: Arc<WinSurfaceRegistry>,
    _device: Option<ID3D11Device>,
    _context: Option<ID3D11DeviceContext>,
    _dxgi_manager: Option<IMFDXGIDeviceManager>,
    mft: Option<IMFTransform>,
    _event_gen: Option<IMFMediaEventGenerator>,
    mft_provides_samples: bool,
    output_buf_size: u32,
}

unsafe impl Send for WindowsHardwareEncoderSession {}

impl WindowsHardwareEncoderSession {
    fn new(
        params: EncoderStartParams,
        adapter_index: u32,
        registry: Arc<WinSurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        unsafe {
            let _ = MFStartup(MF_VERSION, 0);
            let adapter = CreateDXGIFactory1::<IDXGIFactory1>()
                .ok()
                .and_then(|f| f.EnumAdapters1(adapter_index).ok());

            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let _ = D3D11CreateDevice(
                adapter.as_ref().map(|a| a.cast().ok()).flatten().as_ref(),
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            );

            let mut dxgi_manager: Option<IMFDXGIDeviceManager> = None;
            if let Some(dev) = &device {
                if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                    let _ = mt.SetMultithreadProtected(true);
                }
                let mut token = 0u32;
                let mut mgr: Option<IMFDXGIDeviceManager> = None;
                if MFCreateDXGIDeviceManager(&mut token, &mut mgr).is_ok()
                    && let Some(m) = mgr
                {
                    let _ = m.ResetDevice(dev, token);
                    dxgi_manager = Some(m);
                }
            }

            let out_subtype = match params.profile.codec {
                VideoCodec::Av1 => MFVideoFormat_AV1,
                VideoCodec::Hevc | VideoCodec::ProRes => MFVideoFormat_HEVC,
                VideoCodec::H264 => MFVideoFormat_H264,
            };

            let (mft, event_gen, mft_provides_samples, output_buf_size) =
                activate_hardware_mft(&params, out_subtype, dxgi_manager.as_ref());

            Ok(Self {
                params,
                registry,
                _device: device,
                _context: context,
                _dxgi_manager: dxgi_manager,
                mft,
                _event_gen: event_gen,
                mft_provides_samples,
                output_buf_size,
            })
        }
    }
}

impl VideoEncoderSession for WindowsHardwareEncoderSession {
    fn encode_frame(
        &mut self,
        frame: &CapturedFrame,
        _force_keyframe: bool,
    ) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        let Some(mft) = &self.mft else {
            return Err(DomainError::UnsupportedHardware(
                "NVIDIA 또는 AMD Radeon 하드웨어 인코더 MFT를 찾지 못했습니다".to_string(),
            ));
        };

        let FrameSurfacePayload::ZeroCopyGpuHandle { raw_handle, .. } = &frame.payload else {
            return Ok(Vec::new());
        };
        let Some(tex) = self.registry.take(*raw_handle) else {
            return Ok(Vec::new());
        };

        let duration_us = 1_000_000 / self.params.fps.max(1) as u64;
        unsafe {
            let surf_buf: IMFMediaBuffer =
                MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &tex, 0, false)
                    .map_err(|e| DomainError::Engine(format!("DXGI 서피스 래핑 실패: {e}")))?;
            let sample: IMFSample = MFCreateSample()
                .map_err(|e| DomainError::Engine(format!("IMFSample 생성 실패: {e}")))?;
            sample
                .AddBuffer(&surf_buf)
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            let _ = sample.SetSampleTime((frame.pts_us * 10) as i64);
            let _ = sample.SetSampleDuration((duration_us * 10) as i64);

            let _ = mft.ProcessInput(0, &sample, 0);
            drain_mft_outputs(
                mft,
                self.params.profile.codec,
                duration_us,
                self.mft_provides_samples,
                self.output_buf_size,
            )
        }
    }

    fn drain_packets(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        let Some(mft) = &self.mft else {
            return Ok(Vec::new());
        };
        let duration_us = 1_000_000 / self.params.fps.max(1) as u64;
        unsafe {
            drain_mft_outputs(
                mft,
                self.params.profile.codec,
                duration_us,
                self.mft_provides_samples,
                self.output_buf_size,
            )
        }
    }

    fn flush(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        let Some(mft) = &self.mft else {
            return Ok(Vec::new());
        };
        let duration_us = 1_000_000 / self.params.fps.max(1) as u64;
        unsafe {
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
            drain_mft_outputs(
                mft,
                self.params.profile.codec,
                duration_us,
                self.mft_provides_samples,
                self.output_buf_size,
            )
        }
    }

    fn active_backend_label(&self) -> String {
        self.params.profile.display_name.clone()
    }
}

unsafe fn activate_hardware_mft(
    params: &EncoderStartParams,
    out_subtype: GUID,
    dxgi_manager: Option<&IMFDXGIDeviceManager>,
) -> (
    Option<IMFTransform>,
    Option<IMFMediaEventGenerator>,
    bool,
    u32,
) {
    let out_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: out_subtype,
    };
    let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER;

    let ok = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            None,
            Some(&out_info),
            &mut activates_ptr,
            &mut count,
        )
    };
    if ok.is_err() || count == 0 || activates_ptr.is_null() {
        return (None, None, false, 0);
    }

    let mut chosen: Option<IMFTransform> = None;
    for i in 0..count as usize {
        let act_opt = unsafe { std::ptr::read(activates_ptr.add(i)) };
        if let Some(act) = act_opt {
            if chosen.is_none()
                && let Ok(transform) = unsafe { act.ActivateObject::<IMFTransform>() }
            {
                chosen = Some(transform);
            }
            let _ = unsafe { act.ShutdownObject() };
        }
    }
    unsafe {
        CoTaskMemFree(Some(activates_ptr as *const std::ffi::c_void));
    }

    let Some(mft) = chosen else {
        return (None, None, false, 0);
    };

    if let Ok(attrs) = unsafe { mft.GetAttributes() } {
        let _ = unsafe { attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) };
        let _ = unsafe { attrs.SetUINT32(&MF_SA_D3D11_AWARE, 1) };
    }
    if let Some(mgr) = dxgi_manager {
        let _ = unsafe { mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize) };
    }

    let packed_size = ((params.width as u64) << 32) | (params.height as u64);
    let packed_fps = ((params.fps.max(1) as u64) << 32) | 1u64;

    if let Ok(out_type) = unsafe { MFCreateMediaType() } {
        let _ = unsafe { out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video) };
        let _ = unsafe { out_type.SetGUID(&MF_MT_SUBTYPE, &out_subtype) };
        let _ = unsafe {
            out_type.SetUINT32(
                &MF_MT_AVG_BITRATE,
                params.bitrate_bps.min(u32::MAX as u64) as u32,
            )
        };
        let _ = unsafe {
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
        };
        let _ = unsafe { out_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size) };
        let _ = unsafe { out_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps) };
        let _ = unsafe { mft.SetOutputType(0, &out_type, 0) };
    }

    if let Ok(in_type) = unsafe { MFCreateMediaType() } {
        let _ = unsafe { in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video) };
        let _ = unsafe { in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12) };
        let _ = unsafe {
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
        };
        let _ = unsafe { in_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size) };
        let _ = unsafe { in_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps) };
        let _ = unsafe { mft.SetInputType(0, &in_type, 0) };
    }

    let stream_info = unsafe { mft.GetOutputStreamInfo(0) }.ok();
    let provides = stream_info
        .map(|s| (s.dwFlags & 0x0000_0100) != 0)
        .unwrap_or(false);
    let buf_size = stream_info.map(|s| s.cbSize.max(65_536)).unwrap_or(262_144);

    let _ = unsafe { mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0) };
    let _ = unsafe { mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0) };
    let event_gen = mft.cast::<IMFMediaEventGenerator>().ok();
    (Some(mft), event_gen, provides, buf_size)
}

unsafe fn drain_mft_outputs(
    mft: &IMFTransform,
    codec: VideoCodec,
    duration_us: u64,
    mft_provides_samples: bool,
    output_buf_size: u32,
) -> Result<Vec<EncodedVideoPacket>, DomainError> {
    let mut packets = Vec::new();
    for _ in 0..8 {
        let alloc_sample = if mft_provides_samples {
            None
        } else {
            let s = unsafe { MFCreateSample() }.ok();
            if let (Some(sample), Ok(buf)) =
                (s.as_ref(), unsafe { MFCreateMemoryBuffer(output_buf_size) })
            {
                let _ = unsafe { sample.AddBuffer(&buf) };
            }
            s
        };

        let mut output_buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: std::mem::ManuallyDrop::new(alloc_sample),
            dwStatus: 0,
            pEvents: std::mem::ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        let hr = unsafe { mft.ProcessOutput(0, &mut output_buffers, &mut status) };

        let out_sample = unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pSample) };
        let _events = unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pEvents) };

        match hr {
            Ok(()) => {
                if let Some(sample) = out_sample
                    && let Ok(buf) = unsafe { sample.ConvertToContiguousBuffer() }
                {
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    let mut cur_len = 0u32;
                    if unsafe { buf.Lock(&mut ptr, None, Some(&mut cur_len)) }.is_ok() {
                        let copied = if !ptr.is_null() && cur_len > 0 {
                            Some(
                                unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) }
                                    .to_vec(),
                            )
                        } else {
                            None
                        };
                        let _ = unsafe { buf.Unlock() };
                        if let Some(bytes) = copied {
                            let pts_us =
                                unsafe { sample.GetSampleTime() }.unwrap_or(0).max(0) as u64 / 10;
                            let is_keyframe =
                                unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }
                                    .unwrap_or(0)
                                    != 0;
                            packets.push(EncodedVideoPacket {
                                codec,
                                pts_us,
                                dts_us: pts_us,
                                duration_us,
                                is_keyframe,
                                codec_config: None,
                                data: Arc::from(bytes),
                            });
                        }
                    }
                }
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
            Err(_) => break,
        }
    }
    Ok(packets)
}

fn probe_dxgi_adapters() -> Vec<DetectedAdapter> {
    let mut out = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return out;
    };
    let mut idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        if let Ok(desc) = unsafe { adapter.GetDesc1() }
            && (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0
        {
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..end]);
            out.push(DetectedAdapter {
                adapter_index: idx,
                vendor_id: desc.VendorId,
                name,
            });
        }
        idx += 1;
    }
    out
}

fn probe_primary_display_mode() -> (u32, u32, u32) {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    if ok.as_bool() && mode.dmPelsWidth >= 320 && mode.dmPelsHeight >= 240 {
        (
            mode.dmPelsWidth,
            mode.dmPelsHeight,
            mode.dmDisplayFrequency.max(60),
        )
    } else {
        (2560, 1440, 240)
    }
}

fn query_process_name(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()? };
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok.is_ok() {
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
    } else {
        None
    }
}

fn enumerate_process_modules(pid: u32) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(snap) =
        (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) })
    else {
        return out;
    };
    let mut entry = MODULEENTRY32W {
        dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Module32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szModule
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szModule.len());
            out.push(String::from_utf16_lossy(&entry.szModule[..end]));
            if unsafe { Module32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snap);
    }
    out
}

struct WindowsMfAacEncoder {
    mft: IMFTransform,
    sample_rate: u32,
    channels: u16,
    pcm_i16_queue: Vec<i16>,
    base_pts_us: Option<u64>,
    encoded_sample_frames: u64,
    out_buf_size: u32,
    com_initialized: bool,
}

impl Drop for WindowsMfAacEncoder {
    fn drop(&mut self) {
        if self.com_initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

unsafe impl Send for WindowsMfAacEncoder {}

impl WindowsMfAacEncoder {
    fn new(params: AudioEncoderStartParams) -> Result<Self, DomainError> {
        let sample_rate = if params.sample_rate == 44_100 {
            44_100
        } else {
            48_000
        };
        let channels = params.channels.clamp(1, 2);
        let avg_bytes_per_sec = match params.bitrate_bps / 8 {
            0..=14_000 => 12_000,
            14_001..=18_000 => 16_000,
            18_001..=22_000 => 20_000,
            _ => 24_000,
        };

        unsafe {
            let com_initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            MFStartup(MF_VERSION, 0).map_err(|e| {
                DomainError::Engine(format!("Media Foundation 오디오 초기화 실패: {e}"))
            })?;

            let in_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Audio,
                guidSubtype: MFAudioFormat_PCM,
            };
            let out_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Audio,
                guidSubtype: MFAudioFormat_AAC,
            };
            let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            MFTEnumEx(
                MFT_CATEGORY_AUDIO_ENCODER,
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                Some(&in_info),
                Some(&out_info),
                &mut activates_ptr,
                &mut count,
            )
            .map_err(|e| DomainError::Engine(format!("Windows AAC 인코더 검색 실패: {e}")))?;

            if count == 0 || activates_ptr.is_null() {
                return Err(DomainError::UnsupportedHardware(
                    "Windows AAC 인코더 MFT를 찾지 못했습니다".to_string(),
                ));
            }
            let mut mft_opt: Option<IMFTransform> = None;
            for i in 0..count as usize {
                let item = std::ptr::read(activates_ptr.add(i));
                if let Some(act) = item {
                    if mft_opt.is_none()
                        && let Ok(mft) = act.ActivateObject::<IMFTransform>()
                    {
                        mft_opt = Some(mft);
                    }
                    let _ = act.ShutdownObject();
                }
            }
            CoTaskMemFree(Some(activates_ptr as *const std::ffi::c_void));

            let mft = mft_opt.ok_or_else(|| {
                DomainError::UnsupportedHardware(
                    "Windows AAC MFT 활성화에 실패했습니다".to_string(),
                )
            })?;

            let out_type = MFCreateMediaType()
                .map_err(|e| DomainError::Engine(format!("AAC 출력 미디어 타입 실패: {e}")))?;
            let _ = out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
            let _ = out_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC);
            let _ = out_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
            let _ = out_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate);
            let _ = out_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels as u32);
            let _ = out_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg_bytes_per_sec);
            let _ = out_type.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0);
            let _ = out_type.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29);
            mft.SetOutputType(0, &out_type, 0)
                .map_err(|e| DomainError::Engine(format!("AAC 출력 타입 설정 실패: {e}")))?;

            let in_type = MFCreateMediaType()
                .map_err(|e| DomainError::Engine(format!("PCM 입력 미디어 타입 실패: {e}")))?;
            let block_align = (channels as u32) * 2;
            let _ = in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
            let _ = in_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM);
            let _ = in_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
            let _ = in_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate);
            let _ = in_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels as u32);
            let _ = in_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align);
            let _ = in_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sample_rate * block_align);
            mft.SetInputType(0, &in_type, 0)
                .map_err(|e| DomainError::Engine(format!("PCM 입력 타입 설정 실패: {e}")))?;

            let out_info_stream = mft.GetOutputStreamInfo(0).unwrap_or_default();
            let out_buf_size = out_info_stream.cbSize.max(4096);
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

            Ok(Self {
                mft,
                sample_rate,
                channels,
                pcm_i16_queue: Vec::with_capacity(4096 * channels as usize),
                base_pts_us: None,
                encoded_sample_frames: 0,
                out_buf_size,
                com_initialized,
            })
        }
    }

    fn drain_mft_outputs(&mut self, track_index: u8) -> Vec<EncodedAudioPacket> {
        let mut packets = Vec::new();
        loop {
            let Ok(out_sample) = (unsafe { MFCreateSample() }) else {
                break;
            };
            let Ok(out_buf) = (unsafe { MFCreateMemoryBuffer(self.out_buf_size) }) else {
                break;
            };
            let _ = unsafe { out_sample.AddBuffer(&out_buf) };
            let mut out_data = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(out_sample.clone())),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            };
            let mut status = 0u32;
            let hr = unsafe {
                self.mft
                    .ProcessOutput(0, std::slice::from_mut(&mut out_data), &mut status)
            };
            unsafe {
                let _ = std::mem::ManuallyDrop::take(&mut out_data.pSample);
                let _ = std::mem::ManuallyDrop::take(&mut out_data.pEvents);
            }
            if let Err(err) = hr {
                if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                    break;
                }
                break;
            }
            if let Ok(contiguous) = unsafe { out_sample.ConvertToContiguousBuffer() } {
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut max_len = 0u32;
                let mut cur_len = 0u32;
                if unsafe { contiguous.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len)) }
                    .is_ok()
                {
                    if !ptr.is_null() && cur_len > 0 {
                        let data = unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) };
                        let base = self.base_pts_us.unwrap_or(0);
                        let pts_us = base
                            + (self.encoded_sample_frames * 1_000_000) / self.sample_rate as u64;
                        let duration_us = (1024_u64 * 1_000_000) / self.sample_rate as u64;
                        self.encoded_sample_frames += 1024;
                        packets.push(EncodedAudioPacket {
                            codec: AudioCodec::Aac,
                            pts_us,
                            duration_us,
                            sample_frames: 1024,
                            track_index,
                            sample_rate: self.sample_rate,
                            channels: self.channels,
                            data: Arc::from(data),
                        });
                    }
                    let _ = unsafe { contiguous.Unlock() };
                }
            }
        }
        packets
    }

    fn feed_queued_chunks(
        &mut self,
        track_index: u8,
    ) -> Result<Vec<EncodedAudioPacket>, DomainError> {
        let ch = self.channels as usize;
        let chunk_samples = 1024 * ch;
        let mut out = Vec::new();
        while self.pcm_i16_queue.len() >= chunk_samples {
            let chunk: Vec<i16> = self.pcm_i16_queue.drain(..chunk_samples).collect();
            let byte_len = (chunk.len() * 2) as u32;
            unsafe {
                let buf = MFCreateMemoryBuffer(byte_len)
                    .map_err(|e| DomainError::Engine(format!("AAC 입력 버퍼 실패: {e}")))?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                buf.Lock(&mut ptr, None, None)
                    .map_err(|e| DomainError::Engine(format!("AAC 입력 잠금 실패: {e}")))?;
                std::ptr::copy_nonoverlapping(chunk.as_ptr() as *const u8, ptr, byte_len as usize);
                let _ = buf.SetCurrentLength(byte_len);
                let _ = buf.Unlock();
                let sample = MFCreateSample()
                    .map_err(|e| DomainError::Engine(format!("AAC 샘플 생성 실패: {e}")))?;
                let _ = sample.AddBuffer(&buf);
                let _ = sample.SetSampleTime(
                    ((self.encoded_sample_frames * 10_000_000) / self.sample_rate as u64) as i64,
                );
                let _ = sample
                    .SetSampleDuration(((1024_u64 * 10_000_000) / self.sample_rate as u64) as i64);
                let _ = self.mft.ProcessInput(0, &sample, 0);
            }
            out.extend(self.drain_mft_outputs(track_index));
        }
        Ok(out)
    }
}

impl AudioEncoderSession for WindowsMfAacEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Aac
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
        self.pcm_i16_queue.reserve(samples.len());
        for &s in samples {
            let clamped = s.clamp(-1.0, 1.0);
            self.pcm_i16_queue.push((clamped * 32767.0).round() as i16);
        }
        self.feed_queued_chunks(track_index)
    }

    fn flush(&mut self, track_index: u8) -> Result<Vec<EncodedAudioPacket>, DomainError> {
        let ch = self.channels as usize;
        if !self.pcm_i16_queue.is_empty() {
            let rem = self.pcm_i16_queue.len() % (1024 * ch);
            if rem > 0 {
                self.pcm_i16_queue
                    .resize(self.pcm_i16_queue.len() + (1024 * ch - rem), 0);
            }
        }
        let mut packets = self.feed_queued_chunks(track_index)?;
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        packets.extend(self.drain_mft_outputs(track_index));
        Ok(packets)
    }
}
