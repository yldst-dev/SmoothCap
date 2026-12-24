use crate::bitstream::{BitstreamNormalizer, bgra_to_nv12_scaled};
use crossbeam_channel::{Receiver, bounded};
use libloading::Library;
use parking_lot::Mutex;
use smoothcap_domain::{
    AudioCodec, AudioEncoderSession, AudioEncoderStartParams, CaptureBackendKind, CaptureSession,
    CaptureSourceInfo, CaptureStartParams, CapturedFrame, DetectedGame, DomainError,
    EncodedAudioPacket, EncodedVideoPacket, EncoderBackendKind, EncoderProfile, EncoderStartParams,
    FrameSurfacePayload, HardwareCapabilities, NativeGpuHandleKind, PermissionStatus, PixelFormat,
    PlatformAdapter, RateControlMode, VideoCodec, VideoEncoderSession, detect_anti_cheat_modules,
};
use smoothcap_hook_win::injector::{HookIpcConsumer, inject_hook_dll};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAP_READ_WRITE,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_SHARED, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Resource, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
    ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
    ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_NV12,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIDevice, IDXGIFactory1, IDXGIOutput1,
    IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW,
    HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMaxBitRate,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQuality,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoEncodeQP,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
    IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaEventGenerator, IMFSample, IMFTransform,
    METransformDrainComplete, METransformHaveOutput, METransformNeedInput, MF_E_BUFFERTOOSMALL,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION,
    MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_PCM,
    MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Audio, MFMediaType_Video, MFSampleExtension_CleanPoint, MFStartup,
    MFT_CATEGORY_AUDIO_ENCODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_ASYNCMFT,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
    MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO, MFTEnumEx,
    MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, eAVEncCommonRateControlMode_CBR,
    eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncCommonRateControlMode_Quality,
    eAVEncH264VProfile_High, eAVEncH265VProfile_Main_420_8,
};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    SetCurrentProcessExplicitAppUserModelID, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, GCLP_HICON, GCLP_HICONSM, GetForegroundWindow, GetSystemMetrics,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HICON, ICON_BIG, ICON_SMALL,
    IMAGE_FLAGS, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SW_SHOWNORMAL, SendMessageW, SetClassLongPtrW, WM_SETICON,
};
use windows::core::{BOOL, GUID, HSTRING, IInspectable, Interface, PCWSTR, PWSTR, w};

const PCI_VENDOR_NVIDIA: u32 = 0x10DE;
const PCI_VENDOR_AMD: u32 = 0x1002;
const PCI_VENDOR_INTEL: u32 = 0x8086;

const WGC_FRAME_POOL_BUFFERS: i32 = 2;
const OWNED_BGRA_RING_SLOTS: usize = 8;
const NV12_OUTPUT_RING_SLOTS: usize = 8;
const SURFACE_REGISTRY_CAPACITY: usize = 16;

static MAIN_WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
static APP_ID_INITIALIZED: OnceLock<()> = OnceLock::new();
static MF_INITIALIZED: OnceLock<bool> = OnceLock::new();
static FALLBACK_ICONS: OnceLock<Mutex<Vec<isize>>> = OnceLock::new();

enum ThreadComState {
    WinRt,
    Com,
    AlreadyInitialized,
}

struct ThreadComGuard(ThreadComState);

impl Drop for ThreadComGuard {
    fn drop(&mut self) {
        unsafe {
            match self.0 {
                ThreadComState::WinRt => RoUninitialize(),
                ThreadComState::Com => CoUninitialize(),
                ThreadComState::AlreadyInitialized => {}
            }
        }
    }
}

thread_local! {
    static THREAD_WINRT_GUARD: ThreadComGuard = init_thread_winrt_mta();
}

fn init_thread_winrt_mta() -> ThreadComGuard {
    unsafe {
        if RoInitialize(RO_INIT_MULTITHREADED).is_ok() {
            ThreadComGuard(ThreadComState::WinRt)
        } else if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
            ThreadComGuard(ThreadComState::Com)
        } else {
            ThreadComGuard(ThreadComState::AlreadyInitialized)
        }
    }
}

fn ensure_thread_winrt_mta() {
    THREAD_WINRT_GUARD.with(|_| {});
}

fn ensure_mf_started() -> Result<(), DomainError> {
    ensure_thread_winrt_mta();
    let ok = *MF_INITIALIZED.get_or_init(|| unsafe { MFStartup(MF_VERSION, 0).is_ok() });
    if ok {
        Ok(())
    } else {
        Err(DomainError::Engine(
            "Windows Media Foundation 초기화에 실패했습니다".to_string(),
        ))
    }
}

/// Runs Media Foundation / COM probing on a dedicated short-lived MTA thread so callers on the
/// main UI thread never have their COM apartment switched to MTA before GPUI calls `OleInitialize`.
fn run_on_mta_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    thread::spawn(move || {
        ensure_thread_winrt_mta();
        f()
    })
    .join()
    .ok()
}

pub fn init_app_identity() {
    APP_ID_INITIALIZED.get_or_init(|| unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("com.smoothcap.recorder"));
    });
}

pub fn register_and_apply_window_icon(raw_hwnd: isize, ico_bytes: &[u8]) {
    if raw_hwnd == 0 {
        return;
    }
    init_app_identity();
    MAIN_WINDOW_HWND.store(raw_hwnd, Ordering::Release);

    let hwnd = HWND(raw_hwnd as *mut std::ffi::c_void);
    let big_w = unsafe { GetSystemMetrics(SM_CXICON) }.max(32);
    let big_h = unsafe { GetSystemMetrics(SM_CYICON) }.max(32);
    let small_w = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let small_h = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);

    let big_icon = load_resource_icon(big_w, big_h)
        .or_else(|| create_icon_from_ico_bytes(ico_bytes, big_w, big_h));
    let small_icon = load_resource_icon(small_w, small_h)
        .or_else(|| create_icon_from_ico_bytes(ico_bytes, small_w, small_h))
        .or(big_icon);

    unsafe {
        if let Some(big) = big_icon {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big.0 as isize)),
            );
            SetClassLongPtrW(hwnd, GCLP_HICON, big.0 as isize);
        }
        if let Some(small) = small_icon {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small.0 as isize)),
            );
            SetClassLongPtrW(hwnd, GCLP_HICONSM, small.0 as isize);
        }
    }
}

fn load_resource_icon(cx: i32, cy: i32) -> Option<HICON> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let handle = LoadImageW(
            Some(module.into()),
            PCWSTR(1 as _),
            IMAGE_ICON,
            cx,
            cy,
            LR_SHARED,
        )
        .ok()?;
        if handle.is_invalid() {
            None
        } else {
            Some(HICON(handle.0))
        }
    }
}

fn create_icon_from_ico_bytes(ico_bytes: &[u8], cx: i32, cy: i32) -> Option<HICON> {
    // Parse ICONDIR (6 bytes) + ICONDIRENTRY (16 bytes each) and pick the closest icon image.
    if ico_bytes.len() < 22 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico_bytes[0], ico_bytes[1]]);
    let ico_type = u16::from_le_bytes([ico_bytes[2], ico_bytes[3]]);
    let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return None;
    }

    let mut best_slice: Option<&[u8]> = None;
    let mut best_score = i32::MAX;
    for i in 0..count {
        let off = 6 + i * 16;
        if off + 16 > ico_bytes.len() {
            break;
        }
        let w = match ico_bytes[off] {
            0 => 256,
            v => v as i32,
        };
        let bytes_in_res = u32::from_le_bytes([
            ico_bytes[off + 8],
            ico_bytes[off + 9],
            ico_bytes[off + 10],
            ico_bytes[off + 11],
        ]) as usize;
        let img_offset = u32::from_le_bytes([
            ico_bytes[off + 12],
            ico_bytes[off + 13],
            ico_bytes[off + 14],
            ico_bytes[off + 15],
        ]) as usize;
        let Some(img_end) = img_offset.checked_add(bytes_in_res) else {
            continue;
        };
        if img_end > ico_bytes.len() || bytes_in_res == 0 {
            continue;
        }
        // Prefer exact match or smallest image >= desired size, else largest available.
        let score = if w >= cx { w - cx } else { 1000 + (cx - w) };
        if score < best_score {
            best_score = score;
            best_slice = Some(&ico_bytes[img_offset..img_end]);
        }
    }

    let img_bytes = best_slice?;
    let icon = unsafe {
        CreateIconFromResourceEx(img_bytes, true, 0x0003_0000, cx, cy, IMAGE_FLAGS(0)).ok()?
    };
    FALLBACK_ICONS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .push(icon.0 as isize);
    Some(icon)
}

struct DetectedAdapter {
    adapter_index: u32,
    vendor_id: u32,
    name: String,
}

struct SendD3dTexture(ID3D11Texture2D);
unsafe impl Send for SendD3dTexture {}

/// Shared multithread-protected D3D11 device + DXGI device manager used by BOTH
/// Windows Graphics Capture and Media Foundation hardware encoding so textures
/// never cross D3D11 device boundaries.
struct SharedD3d11Context {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    dxgi_manager: IMFDXGIDeviceManager,
}

unsafe impl Send for SharedD3d11Context {}
unsafe impl Sync for SharedD3d11Context {}

impl SharedD3d11Context {
    fn create(adapter_index: u32) -> Result<Self, DomainError> {
        ensure_mf_started()?;
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory1>()
                .ok()
                .and_then(|f| f.EnumAdapters1(adapter_index).ok());

            let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            let (device, context) = create_d3d11_device_with_fallback(
                adapter.as_ref().and_then(|a| a.cast().ok()).as_ref(),
                &feature_levels,
            )?;

            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }

            let mut reset_token = 0u32;
            let mut mgr: Option<IMFDXGIDeviceManager> = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr)
                .map_err(|e| DomainError::Engine(format!("DXGI 디바이스 매니저 생성 실패: {e}")))?;
            let dxgi_manager = mgr.ok_or_else(|| {
                DomainError::Engine("DXGI 디바이스 매니저 핸들이 비어 있습니다".to_string())
            })?;
            dxgi_manager
                .ResetDevice(&device, reset_token)
                .map_err(|e| {
                    DomainError::Engine(format!("DXGI 디바이스 매니저 바인딩 실패: {e}"))
                })?;

            Ok(Self {
                device,
                context,
                dxgi_manager,
            })
        }
    }

    fn is_healthy(&self) -> bool {
        unsafe { self.device.GetDeviceRemovedReason().is_ok() }
    }

    fn create_winrt_device(&self) -> Result<IDirect3DDevice, DomainError> {
        let dxgi_device: IDXGIDevice = self
            .device
            .cast()
            .map_err(|e| DomainError::Engine(format!("IDXGIDevice 변환 실패: {e}")))?;
        let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
            .map_err(|e| DomainError::Engine(format!("WinRT Direct3D 디바이스 생성 실패: {e}")))?;
        inspectable
            .cast::<IDirect3DDevice>()
            .map_err(|e| DomainError::Engine(format!("IDirect3DDevice 캐스팅 실패: {e}")))
    }
}

unsafe fn create_d3d11_device_with_fallback(
    adapter: Option<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>,
    feature_levels: &[D3D_FEATURE_LEVEL],
) -> Result<(ID3D11Device, ID3D11DeviceContext), DomainError> {
    let flag_attempts = [
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    ];

    let mut last_err = None;
    for flags in flag_attempts {
        if let Some(adp) = adapter
            && let Ok(pair) = unsafe {
                try_create_d3d11(Some(adp), D3D_DRIVER_TYPE_UNKNOWN, flags, feature_levels)
            }
        {
            return Ok(pair);
        }
        match unsafe { try_create_d3d11(None, D3D_DRIVER_TYPE_HARDWARE, flags, feature_levels) } {
            Ok(pair) => return Ok(pair),
            Err(e) => last_err = Some(e),
        }
    }

    Err(DomainError::Engine(format!(
        "Direct3D 11 디바이스 생성 실패: {}",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "알 수 없는 오류".to_string())
    )))
}

unsafe fn try_create_d3d11(
    adapter: Option<&windows::Win32::Graphics::Dxgi::IDXGIAdapter>,
    driver_type: windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
    feature_levels: &[D3D_FEATURE_LEVEL],
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    unsafe {
        D3D11CreateDevice(
            adapter,
            driver_type,
            HMODULE::default(),
            flags,
            Some(feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(windows::core::Error::empty()),
    }
}

struct WinSurfaceRegistry {
    next_id: AtomicU64,
    pending: Mutex<VecDeque<(u64, SendD3dTexture)>>,
}

impl WinSurfaceRegistry {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            pending: Mutex::new(VecDeque::with_capacity(SURFACE_REGISTRY_CAPACITY)),
        }
    }

    fn insert(&self, tex: ID3D11Texture2D) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.pending.lock();
        while guard.len() >= SURFACE_REGISTRY_CAPACITY {
            guard.pop_front();
        }
        guard.push_back((id, SendD3dTexture(tex)));
        id
    }

    fn remove(&self, id: u64) {
        let mut guard = self.pending.lock();
        if let Some(pos) = guard.iter().position(|(k, _)| *k == id) {
            guard.remove(pos);
        }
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
    shared_d3d: Mutex<Option<Arc<SharedD3d11Context>>>,
    probed_mfts: OnceLock<ProbedVideoMfts>,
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
        init_app_identity();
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
            None => (0, "DirectX 11 GPU".to_string()),
        };

        let (native_width, native_height, max_hz) = probe_primary_display_mode();
        Self {
            registry: Arc::new(WinSurfaceRegistry::new()),
            shared_d3d: Mutex::new(None),
            probed_mfts: OnceLock::new(),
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

    fn get_or_create_shared_d3d(&self) -> Result<Arc<SharedD3d11Context>, DomainError> {
        let mut guard = self.shared_d3d.lock();
        if let Some(existing) = guard.as_ref()
            && existing.is_healthy()
        {
            return Ok(Arc::clone(existing));
        }
        let created = Arc::new(SharedD3d11Context::create(self.primary_adapter_index)?);
        *guard = Some(Arc::clone(&created));
        Ok(created)
    }
}

impl Default for WindowsPlatformAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformAdapter for WindowsPlatformAdapter {
    fn probe_capabilities(&self) -> HardwareCapabilities {
        let probed = *self
            .probed_mfts
            .get_or_init(|| run_on_mta_thread(probe_all_video_mfts).unwrap_or_default());

        let mut encoders = Vec::new();
        if self.has_nvidia {
            if probed.hevc.nvidia {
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
            }
            if probed.h264.nvidia {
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
            if probed.av1.nvidia {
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
            }
        }
        if self.has_amd_radeon {
            if probed.hevc.amd {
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
            }
            if probed.h264.amd {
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
            if probed.av1.amd {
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
            }
        }
        if self.has_intel {
            if probed.hevc.intel {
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
            if probed.h264.intel {
                encoders.push(EncoderProfile {
                    id: "qsv-h264".to_string(),
                    display_name: "Intel QuickSync H.264".to_string(),
                    backend: EncoderBackendKind::IntelQuickSync,
                    codec: VideoCodec::H264,
                    hardware_accelerated: true,
                    supports_split_frame: false,
                    max_width: 4096,
                    max_height: 4096,
                    max_fps: 240,
                });
            }
            if probed.av1.intel {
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
            }
        }
        if encoders.is_empty() {
            if probed.hevc.any_hw() {
                encoders.push(EncoderProfile {
                    id: "mft-hevc".to_string(),
                    display_name: "Hardware HEVC (MFT)".to_string(),
                    backend: EncoderBackendKind::SoftwareFallback,
                    codec: VideoCodec::Hevc,
                    hardware_accelerated: true,
                    supports_split_frame: false,
                    max_width: 3840,
                    max_height: 2160,
                    max_fps: 240,
                });
            }
            if probed.av1.any_hw() {
                encoders.push(EncoderProfile {
                    id: "mft-av1".to_string(),
                    display_name: "Hardware AV1 (MFT)".to_string(),
                    backend: EncoderBackendKind::SoftwareFallback,
                    codec: VideoCodec::Av1,
                    hardware_accelerated: true,
                    supports_split_frame: false,
                    max_width: 7680,
                    max_height: 4320,
                    max_fps: 240,
                });
            }
            encoders.push(EncoderProfile {
                id: "mft-h264".to_string(),
                display_name: if probed.h264.any_hw() {
                    "Hardware H.264 (MFT)".to_string()
                } else {
                    "Windows H.264 (MFT)".to_string()
                },
                backend: EncoderBackendKind::SoftwareFallback,
                codec: VideoCodec::H264,
                hardware_accelerated: probed.h264.any_hw(),
                supports_split_frame: false,
                max_width: 4096,
                max_height: 2304,
                max_fps: 240,
            });
        }

        let available_sources =
            probe_windows_display_sources(self.native_width, self.native_height, self.max_hz);
        let (native_width, native_height, max_display_hz) = available_sources
            .first()
            .map(|d| (d.width, d.height, d.refresh_hz))
            .unwrap_or((self.native_width, self.native_height, self.max_hz));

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
            available_sources,
            mic_devices: Vec::new(),
            max_display_hz,
            native_width,
            native_height,
            permissions: PermissionStatus::default(),
        }
    }

    fn list_displays(&self) -> Vec<CaptureSourceInfo> {
        probe_windows_display_sources(self.native_width, self.native_height, self.max_hz)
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
        } else if modules.iter().any(|m| m.eq_ignore_ascii_case("d3d9.dll")) {
            "DirectX 9"
        } else if modules
            .iter()
            .any(|m| m.eq_ignore_ascii_case("opengl32.dll"))
        {
            "OpenGL"
        } else {
            "DXGI"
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
        let shared_d3d = self.get_or_create_shared_d3d()?;

        if params.mode == CaptureBackendKind::WindowsDx12Hook
            && params.allow_low_level_hook
            && let Some(pid) = params.target_pid
        {
            let modules = enumerate_process_modules(pid);
            let is_dx_process = modules.iter().any(|m| {
                m.eq_ignore_ascii_case("d3d11.dll")
                    || m.eq_ignore_ascii_case("d3d12.dll")
                    || m.eq_ignore_ascii_case("dxgi.dll")
            });
            if is_dx_process {
                if let Some(dll_path) = locate_windows_hook_dll() {
                    let _ = inject_hook_dll(pid, &dll_path, true, &modules);
                }
                if let Ok(consumer) = HookIpcConsumer::attach(pid, true, &modules) {
                    return Ok(Box::new(WindowsHookCaptureSession {
                        consumer,
                        shared_d3d,
                        last_shared_frame: None,
                        staging: None,
                        start: Instant::now(),
                    }));
                }
            }
        }

        // Prefer DXGI Desktop Duplication in Auto mode (for SDR) because WGC monitor capture
        // stalls on OpenGL and legacy DirectX exclusive-fullscreen games (e.g. osu!). If
        // DuplicateOutput is unavailable (hybrid-GPU display on another adapter, HDR, or RDP),
        // seamlessly fall back to Windows Graphics Capture.
        let try_dxgi_duplication = params.mode == CaptureBackendKind::WindowsDxgiDuplication
            || (params.mode == CaptureBackendKind::Auto && !params.hdr);
        if try_dxgi_duplication
            && let Ok(dupl) = DxgiDuplicationCaptureSession::start(
                &params,
                Arc::clone(&shared_d3d),
                Arc::clone(&self.registry),
            )
        {
            return Ok(Box::new(dupl));
        }

        Ok(Box::new(WgcCaptureSession::start(
            params,
            shared_d3d,
            Arc::clone(&self.registry),
        )?))
    }

    fn create_encoder(
        &self,
        params: EncoderStartParams,
    ) -> Result<Box<dyn VideoEncoderSession>, DomainError> {
        let shared_d3d = self.get_or_create_shared_d3d()?;
        Ok(Box::new(WindowsHardwareEncoderSession::new(
            params,
            shared_d3d,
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
        let clean = strip_windows_verbatim_prefix(path);
        let wide: Vec<u16> = clean.encode_utf16().chain(std::iter::once(0)).collect();
        let rc = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if (rc.0 as isize) > 32 {
            return Ok(());
        }
        std::process::Command::new("explorer.exe")
            .arg(&clean)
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
    let dir_owned = initial_dir.to_path_buf();
    let owner_raw = MAIN_WINDOW_HWND.load(Ordering::Acquire);

    // Run IFileOpenDialog on a dedicated STA thread so COM apartment mode never collides
    // with MTA background executor threads.
    std::thread::spawn(move || unsafe {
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

            if dir_owned.exists() {
                let wide_dir: Vec<u16> = dir_owned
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

            let owner = if owner_raw != 0 {
                Some(HWND(owner_raw as *mut std::ffi::c_void))
            } else {
                None
            };
            if dialog.Show(owner).is_err() {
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
    })
    .join()
    .map_err(|_| DomainError::Engine("폴더 선택 스레드가 예기치 않게 종료되었습니다".to_string()))?
}

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.into_owned()
    }
}

fn locate_windows_hook_dll() -> Option<PathBuf> {
    if let Some(embedded) = crate::ensure_windows_hook_dll_available()
        && embedded.is_file()
    {
        return Some(embedded);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("smoothcap_hook_win.dll");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    None
}

#[derive(Debug, Clone)]
struct WindowsMonitorInfo {
    hmonitor: isize,
    device_name: String,
    is_primary: bool,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    refresh_hz: u32,
}

unsafe extern "system" fn enum_monitor_cb(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<WindowsMonitorInfo>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _ as *mut _) }.as_bool() {
        let end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let device_name = String::from_utf16_lossy(&info.szDevice[..end]);
        let mut mode = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let has_mode = unsafe {
            EnumDisplaySettingsW(
                PCWSTR(info.szDevice.as_ptr()),
                ENUM_CURRENT_SETTINGS,
                &mut mode,
            )
        }
        .as_bool();
        let rect = info.monitorInfo.rcMonitor;
        let width = if has_mode && mode.dmPelsWidth >= 320 {
            mode.dmPelsWidth
        } else {
            (rect.right - rect.left).max(320) as u32
        };
        let height = if has_mode && mode.dmPelsHeight >= 240 {
            mode.dmPelsHeight
        } else {
            (rect.bottom - rect.top).max(240) as u32
        };
        let refresh_hz = if has_mode && mode.dmDisplayFrequency > 0 {
            mode.dmDisplayFrequency
        } else {
            60
        };
        let is_primary = (info.monitorInfo.dwFlags & 1) != 0;
        list.push(WindowsMonitorInfo {
            hmonitor: hmonitor.0 as isize,
            device_name,
            is_primary,
            left: rect.left,
            top: rect.top,
            width,
            height,
            refresh_hz,
        });
    }
    BOOL(1)
}

fn probe_windows_monitors() -> Vec<WindowsMonitorInfo> {
    let mut monitors: Vec<WindowsMonitorInfo> = Vec::new();
    let ptr = &mut monitors as *mut Vec<WindowsMonitorInfo> as isize;
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitor_cb), LPARAM(ptr));
    }
    monitors.sort_by(|a, b| {
        (!a.is_primary)
            .cmp(&(!b.is_primary))
            .then_with(|| a.left.cmp(&b.left))
            .then_with(|| a.top.cmp(&b.top))
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    monitors
}

fn probe_windows_display_sources(
    fallback_w: u32,
    fallback_h: u32,
    fallback_hz: u32,
) -> Vec<CaptureSourceInfo> {
    let monitors = probe_windows_monitors();
    if monitors.is_empty() {
        return vec![CaptureSourceInfo {
            id: "primary-monitor".to_string(),
            title: format!("모니터 1 (주 모니터)  {fallback_w}x{fallback_h} {fallback_hz}Hz"),
            is_display: true,
            width: fallback_w,
            height: fallback_h,
            refresh_hz: fallback_hz,
        }];
    }
    monitors
        .iter()
        .enumerate()
        .map(|(idx, m)| CaptureSourceInfo {
            id: format!("win-display:{}", m.device_name),
            title: if m.is_primary {
                format!(
                    "모니터 {} (주 모니터)  {}x{} {}Hz",
                    idx + 1,
                    m.width,
                    m.height,
                    m.refresh_hz
                )
            } else {
                format!(
                    "모니터 {}  {}x{} {}Hz",
                    idx + 1,
                    m.width,
                    m.height,
                    m.refresh_hz
                )
            },
            is_display: true,
            width: m.width,
            height: m.height,
            refresh_hz: m.refresh_hz,
        })
        .collect()
}

fn resolve_windows_monitor<'a>(
    monitors: &'a [WindowsMonitorInfo],
    source_id: Option<&str>,
) -> Option<&'a WindowsMonitorInfo> {
    if let Some(id) = source_id {
        if let Some(dev_name) = id.strip_prefix("win-display:")
            && let Some(found) = monitors
                .iter()
                .find(|m| m.device_name.eq_ignore_ascii_case(dev_name))
        {
            return Some(found);
        }
        if id == "primary-monitor"
            && let Some(primary) = monitors.iter().find(|m| m.is_primary)
        {
            return Some(primary);
        }
        if let Some(idx_str) = id.strip_prefix("monitor-")
            && let Ok(idx) = idx_str.parse::<usize>()
            && let Some(found) = monitors.get(idx)
        {
            return Some(found);
        }
    }
    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
}

fn resolve_monitor_handle(source_id: Option<&str>) -> HMONITOR {
    let monitors = probe_windows_monitors();
    if let Some(m) = resolve_windows_monitor(&monitors, source_id) {
        return HMONITOR(m.hmonitor as *mut std::ffi::c_void);
    }
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

struct WindowsHookCaptureSession {
    consumer: HookIpcConsumer,
    shared_d3d: Arc<SharedD3d11Context>,
    last_shared_frame: Option<(u32, u32, DXGI_FORMAT, u64)>,
    staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    start: Instant,
}

unsafe impl Send for WindowsHookCaptureSession {}

impl CaptureSession for WindowsHookCaptureSession {
    fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>, DomainError> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
        while Instant::now() < deadline {
            if let Some(desc) = self.consumer.poll_frame() {
                self.last_shared_frame = Some((
                    desc.width,
                    desc.height,
                    DXGI_FORMAT(desc.format as i32),
                    desc.shared_handle,
                ));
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
        let Some((w, h, fmt, raw_handle)) = self.last_shared_frame else {
            return Ok(None);
        };
        if raw_handle == 0 {
            return Ok(None);
        }
        let mut tex_opt: Option<ID3D11Texture2D> = None;
        let open_res = unsafe {
            self.shared_d3d
                .device
                .OpenSharedResource(HANDLE(raw_handle as *mut std::ffi::c_void), &mut tex_opt)
        };
        if open_res.is_err() {
            return Ok(None);
        }
        let Some(tex) = tex_opt else {
            return Ok(None);
        };
        Ok(copy_texture_to_bgra_bytes(
            &self.shared_d3d.device,
            &self.shared_d3d.context,
            &tex,
            &mut self.staging,
            w,
            h,
            fmt,
        )
        .map(|bgra| (w, h, bgra)))
    }

    fn active_engine_label(&self) -> String {
        "DirectX 12 / DX11 Hook".to_string()
    }

    fn stop(&mut self) {
        self.staging = None;
    }
}

type LatestSnapshotTexture = Option<(u32, u32, DXGI_FORMAT, SendD3dTexture)>;
type SharedLatestTexture = Arc<Mutex<LatestSnapshotTexture>>;

struct DxgiDuplicationCaptureSession {
    shared_d3d: Arc<SharedD3d11Context>,
    halt: Arc<AtomicBool>,
    rx: Receiver<CapturedFrame>,
    registry: Arc<WinSurfaceRegistry>,
    latest_tex: SharedLatestTexture,
    screenshot_staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    worker: Option<JoinHandle<()>>,
    stopped: bool,
}

unsafe impl Send for DxgiDuplicationCaptureSession {}

#[derive(Default)]
struct DxgiPointerOverlay {
    visible: bool,
    x: i32,
    y: i32,
    shape_info: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    shape_buf: Vec<u8>,
    staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
}

impl DxgiPointerOverlay {
    fn reset_shape(&mut self) {
        self.visible = false;
        self.shape_buf.clear();
        self.shape_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
    }

    fn update_from_frame(
        &mut self,
        dupl: &IDXGIOutputDuplication,
        frame_info: &DXGI_OUTDUPL_FRAME_INFO,
    ) {
        if frame_info.LastMouseUpdateTime == 0 {
            return;
        }
        self.visible = frame_info.PointerPosition.Visible.as_bool();
        self.x = frame_info.PointerPosition.Position.x;
        self.y = frame_info.PointerPosition.Position.y;

        let req_len = frame_info.PointerShapeBufferSize;
        if req_len > 0 {
            self.shape_buf.resize(req_len as usize, 0);
            let mut out_size = 0u32;
            let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
            let res = unsafe {
                dupl.GetFramePointerShape(
                    req_len,
                    self.shape_buf.as_mut_ptr() as *mut std::ffi::c_void,
                    &mut out_size,
                    &mut info,
                )
            };
            if res.is_ok() {
                self.shape_buf.truncate(out_size as usize);
                self.shape_info = info;
            } else {
                self.shape_buf.clear();
            }
        }
    }

    fn composite_onto(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        target_tex: &ID3D11Texture2D,
        frame_w: u32,
        frame_h: u32,
        format: DXGI_FORMAT,
    ) {
        if !self.visible || self.shape_buf.is_empty() {
            return;
        }
        let is_rgba = match format {
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => false,
            DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => true,
            _ => return,
        };

        let shape_w = self.shape_info.Width as i32;
        let shape_h = if self.shape_info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32
        {
            (self.shape_info.Height / 2) as i32
        } else {
            self.shape_info.Height as i32
        };
        if shape_w <= 0 || shape_h <= 0 {
            return;
        }

        let left = self.x.max(0);
        let top = self.y.max(0);
        let right = (self.x + shape_w).min(frame_w as i32);
        let bottom = (self.y + shape_h).min(frame_h as i32);
        if right <= left || bottom <= top {
            return;
        }

        let draw_w = (right - left) as u32;
        let draw_h = (bottom - top) as u32;
        let src_off_x = (left - self.x) as u32;
        let src_off_y = (top - self.y) as u32;

        let needs_staging = !matches!(
            self.staging.as_ref(),
            Some((sw, sh, sfmt, _)) if *sw >= draw_w && *sh >= draw_h && *sfmt == format
        );
        if needs_staging {
            let alloc_w = draw_w.max(64);
            let alloc_h = draw_h.max(64);
            let desc = D3D11_TEXTURE2D_DESC {
                Width: alloc_w,
                Height: alloc_h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: (D3D11_CPU_ACCESS_READ | D3D11_CPU_ACCESS_WRITE).0 as u32,
                MiscFlags: 0,
            };
            let mut tex_opt: Option<ID3D11Texture2D> = None;
            if unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex_opt)) }.is_err() {
                return;
            }
            let Some(tex) = tex_opt else {
                return;
            };
            self.staging = Some((alloc_w, alloc_h, format, tex));
        }

        let Some((_, _, _, staging)) = self.staging.as_ref() else {
            return;
        };

        let read_box = D3D11_BOX {
            left: left as u32,
            top: top as u32,
            front: 0,
            right: right as u32,
            bottom: bottom as u32,
            back: 1,
        };
        unsafe {
            context.CopySubresourceRegion(staging, 0, 0, 0, 0, target_tex, 0, Some(&read_box));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if context
                .Map(staging, 0, D3D11_MAP_READ_WRITE, 0, Some(&mut mapped))
                .is_err()
            {
                return;
            }
            if !mapped.pData.is_null() && (mapped.RowPitch as usize) >= (draw_w as usize) * 4 {
                let total_bytes = (mapped.RowPitch as usize) * (draw_h as usize);
                let dst_slice =
                    std::slice::from_raw_parts_mut(mapped.pData as *mut u8, total_bytes);
                blend_dxgi_pointer_pixels(
                    dst_slice,
                    mapped.RowPitch as usize,
                    draw_w,
                    draw_h,
                    &self.shape_buf,
                    self.shape_info.Type,
                    self.shape_info.Pitch,
                    shape_h as u32,
                    src_off_x,
                    src_off_y,
                    is_rgba,
                );
            }
            context.Unmap(staging, 0);

            let write_box = D3D11_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: draw_w,
                bottom: draw_h,
                back: 1,
            };
            context.CopySubresourceRegion(
                target_tex,
                0,
                left as u32,
                top as u32,
                0,
                staging,
                0,
                Some(&write_box),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_dxgi_pointer_pixels(
    dst: &mut [u8],
    dst_pitch: usize,
    draw_w: u32,
    draw_h: u32,
    shape: &[u8],
    shape_type: u32,
    shape_pitch: u32,
    monochrome_height: u32,
    src_off_x: u32,
    src_off_y: u32,
    dst_is_rgba: bool,
) {
    let mono_ty = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    let color_ty = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32;
    let masked_ty = DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;

    for row in 0..draw_h {
        let sy = src_off_y + row;
        let dst_row = (row as usize) * dst_pitch;
        for col in 0..draw_w {
            let sx = src_off_x + col;
            let d_idx = dst_row + (col as usize) * 4;
            if d_idx + 4 > dst.len() {
                continue;
            }
            if shape_type == mono_ty {
                let and_idx = (sy as usize) * (shape_pitch as usize) + (sx as usize) / 8;
                let xor_idx = ((sy + monochrome_height) as usize) * (shape_pitch as usize)
                    + (sx as usize) / 8;
                if xor_idx >= shape.len() || and_idx >= shape.len() {
                    continue;
                }
                let mask = 0x80u8 >> (sx & 7);
                let and_bit = (shape[and_idx] & mask) != 0;
                let xor_bit = (shape[xor_idx] & mask) != 0;
                match (and_bit, xor_bit) {
                    (false, false) => {
                        dst[d_idx] = 0;
                        dst[d_idx + 1] = 0;
                        dst[d_idx + 2] = 0;
                        dst[d_idx + 3] = 255;
                    }
                    (false, true) => {
                        dst[d_idx] = 255;
                        dst[d_idx + 1] = 255;
                        dst[d_idx + 2] = 255;
                        dst[d_idx + 3] = 255;
                    }
                    (true, true) => {
                        dst[d_idx] = !dst[d_idx];
                        dst[d_idx + 1] = !dst[d_idx + 1];
                        dst[d_idx + 2] = !dst[d_idx + 2];
                        dst[d_idx + 3] = 255;
                    }
                    (true, false) => {}
                }
            } else if shape_type == color_ty || shape_type == masked_ty {
                let s_idx = (sy as usize) * (shape_pitch as usize) + (sx as usize) * 4;
                if s_idx + 4 > shape.len() {
                    continue;
                }
                let (c0, c1, c2) = if dst_is_rgba {
                    (shape[s_idx + 2], shape[s_idx + 1], shape[s_idx])
                } else {
                    (shape[s_idx], shape[s_idx + 1], shape[s_idx + 2])
                };
                let alpha = shape[s_idx + 3];
                if shape_type == masked_ty {
                    if alpha != 0 {
                        dst[d_idx] ^= c0;
                        dst[d_idx + 1] ^= c1;
                        dst[d_idx + 2] ^= c2;
                    } else {
                        dst[d_idx] = c0;
                        dst[d_idx + 1] = c1;
                        dst[d_idx + 2] = c2;
                    }
                    dst[d_idx + 3] = 255;
                } else if alpha == 255 {
                    dst[d_idx] = c0;
                    dst[d_idx + 1] = c1;
                    dst[d_idx + 2] = c2;
                    dst[d_idx + 3] = 255;
                } else if alpha > 0 {
                    let a = alpha as u32;
                    let inv = 255 - a;
                    dst[d_idx] = ((c0 as u32 * a + dst[d_idx] as u32 * inv + 127) / 255) as u8;
                    dst[d_idx + 1] =
                        ((c1 as u32 * a + dst[d_idx + 1] as u32 * inv + 127) / 255) as u8;
                    dst[d_idx + 2] =
                        ((c2 as u32 * a + dst[d_idx + 2] as u32 * inv + 127) / 255) as u8;
                    dst[d_idx + 3] = 255;
                }
            }
        }
    }
}

struct CrossDeviceSharedBgraRing {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    slots: Vec<(ID3D11Texture2D, ID3D11Texture2D)>,
    cursor: usize,
}

impl CrossDeviceSharedBgraRing {
    fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            slots: Vec::new(),
            cursor: 0,
        }
    }

    fn next_pair(
        &mut self,
        cap_device: &ID3D11Device,
        enc_device: &ID3D11Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Option<(ID3D11Texture2D, ID3D11Texture2D)> {
        if self.slots.len() != OWNED_BGRA_RING_SLOTS
            || self.width != width
            || self.height != height
            || self.format != format
        {
            self.slots.clear();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
            };
            for _ in 0..OWNED_BGRA_RING_SLOTS {
                let mut cap_tex_opt: Option<ID3D11Texture2D> = None;
                if unsafe { cap_device.CreateTexture2D(&desc, None, Some(&mut cap_tex_opt)) }
                    .is_ok()
                    && let Some(cap_tex) = cap_tex_opt
                    && let Ok(res) = cap_tex.cast::<IDXGIResource>()
                    && let Ok(shared_handle) = unsafe { res.GetSharedHandle() }
                {
                    let mut enc_tex_opt: Option<ID3D11Texture2D> = None;
                    if unsafe { enc_device.OpenSharedResource(shared_handle, &mut enc_tex_opt) }
                        .is_ok()
                        && let Some(enc_tex) = enc_tex_opt
                    {
                        self.slots.push((cap_tex, enc_tex));
                    }
                }
            }
            self.width = width;
            self.height = height;
            self.format = format;
            self.cursor = 0;
        }
        if self.slots.is_empty() {
            return None;
        }
        let (cap_tex, enc_tex) = &self.slots[self.cursor % self.slots.len()];
        self.cursor = self.cursor.wrapping_add(1);
        Some((cap_tex.clone(), enc_tex.clone()))
    }
}

impl DxgiDuplicationCaptureSession {
    fn create_dedicated_capture_device(
        shared_device: &ID3D11Device,
    ) -> Result<(ID3D11Device, ID3D11DeviceContext), DomainError> {
        let dxgi_device: IDXGIDevice = shared_device
            .cast()
            .map_err(|e| DomainError::Engine(format!("IDXGIDevice 조회 실패: {e}")))?;
        let dev_adapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| DomainError::Engine(format!("DXGI 어댑터 조회 실패: {e}")))?;
        let feature_levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        unsafe {
            try_create_d3d11(
                Some(&dev_adapter),
                D3D_DRIVER_TYPE_UNKNOWN,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                &feature_levels,
            )
        }
        .map_err(|e| DomainError::Engine(format!("DXGI 캡처 전용 D3D11 디바이스 생성 실패: {e}")))
    }

    fn create_output_duplication(
        device: &ID3D11Device,
        target_device_name: Option<&str>,
    ) -> Result<IDXGIOutputDuplication, DomainError> {
        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| DomainError::Engine(format!("IDXGIDevice 조회 실패: {e}")))?;
        let dev_adapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| DomainError::Engine(format!("DXGI 어댑터 조회 실패: {e}")))?;
        let target_luid = unsafe { dev_adapter.GetDesc() }.ok().map(|d| d.AdapterLuid);

        // Create a fresh DXGI factory so output handles stay valid after fullscreen display mode
        // switches or monitor hotplug events instead of reusing stale cached outputs.
        let adapter = if let Some(luid) = target_luid
            && let Ok(factory) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }
        {
            let mut fresh_adapter = None;
            let mut a_idx = 0u32;
            while let Ok(cand) = unsafe { factory.EnumAdapters1(a_idx) } {
                if let Ok(desc) = unsafe { cand.GetDesc1() }
                    && desc.AdapterLuid.LowPart == luid.LowPart
                    && desc.AdapterLuid.HighPart == luid.HighPart
                    && let Ok(base) = cand.cast::<windows::Win32::Graphics::Dxgi::IDXGIAdapter>()
                {
                    fresh_adapter = Some(base);
                    break;
                }
                a_idx += 1;
            }
            fresh_adapter.unwrap_or(dev_adapter)
        } else {
            dev_adapter
        };

        let mut first_output: Option<IDXGIOutput1> = None;
        let mut matched_output: Option<IDXGIOutput1> = None;
        let mut idx = 0u32;
        while let Ok(output) = unsafe { adapter.EnumOutputs(idx) } {
            if let Ok(out1) = output.cast::<IDXGIOutput1>() {
                if first_output.is_none() {
                    first_output = Some(out1.clone());
                }
                if let Some(want) = target_device_name
                    && let Ok(desc) = unsafe { out1.GetDesc() }
                {
                    let end = desc
                        .DeviceName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.DeviceName.len());
                    let name = String::from_utf16_lossy(&desc.DeviceName[..end]);
                    if name.eq_ignore_ascii_case(want) {
                        matched_output = Some(out1);
                        break;
                    }
                }
            }
            idx += 1;
        }

        let output1 = if target_device_name.is_some() {
            matched_output.ok_or_else(|| {
                DomainError::UnsupportedHardware(
                    "선택한 모니터가 현재 DXGI 어댑터에 연결되어 있지 않습니다".to_string(),
                )
            })?
        } else {
            first_output.ok_or_else(|| {
                DomainError::UnsupportedHardware("DXGI 출력 모니터를 찾지 못했습니다".to_string())
            })?
        };
        unsafe { output1.DuplicateOutput(device) }.map_err(|e| {
            DomainError::UnsupportedHardware(format!("DXGI Desktop Duplication 초기화 실패: {e}"))
        })
    }

    fn start(
        params: &CaptureStartParams,
        shared_d3d: Arc<SharedD3d11Context>,
        registry: Arc<WinSurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        ensure_thread_winrt_mta();
        let monitors = probe_windows_monitors();
        let target_device_name = resolve_windows_monitor(&monitors, params.source_id.as_deref())
            .map(|m| m.device_name.clone());

        // Use a dedicated D3D11 device on the same GPU adapter for IDXGIOutputDuplication so
        // AcquireNextFrame() never contends on shared_d3d's ID3D11Multithread lock while
        // VideoProcessorBlt and hardware NVENC MFT encode at 240 FPS.
        let (cap_dev, cap_ctx) = Self::create_dedicated_capture_device(&shared_d3d.device)?;
        let initial_dupl =
            Self::create_output_duplication(&cap_dev, target_device_name.as_deref())?;

        let (tx, rx) = bounded(4);
        let halt = Arc::new(AtomicBool::new(false));
        let latest_tex: SharedLatestTexture = Arc::new(Mutex::new(None));
        let capture_cursor = params.capture_cursor;

        let w_halt = Arc::clone(&halt);
        let w_d3d = Arc::clone(&shared_d3d);
        let w_registry = Arc::clone(&registry);
        let w_latest = Arc::clone(&latest_tex);
        let cap_dev_send = SendWinRt(cap_dev);
        let cap_ctx_send = SendWinRt(cap_ctx);
        let dupl_send = SendWinRt(initial_dupl);
        let worker = thread::spawn(move || {
            ensure_thread_winrt_mta();
            let mut cap_device = cap_dev_send.0;
            let mut cap_context = cap_ctx_send.0;
            let mut dupl_opt = Some(dupl_send.0);
            let mut ring = CrossDeviceSharedBgraRing::new();
            let mut snapshot_pair: Option<(
                u32,
                u32,
                DXGI_FORMAT,
                ID3D11Texture2D,
                ID3D11Texture2D,
            )> = None;
            let mut pointer = DxgiPointerOverlay::default();
            let mut emitted_first = false;
            let started = Instant::now();

            while !w_halt.load(Ordering::Acquire) {
                let Some(dupl) = dupl_opt.as_ref() else {
                    if unsafe { cap_device.GetDeviceRemovedReason() }.is_err()
                        && let Ok((new_dev, new_ctx)) =
                            Self::create_dedicated_capture_device(&w_d3d.device)
                    {
                        cap_device = new_dev;
                        cap_context = new_ctx;
                        ring = CrossDeviceSharedBgraRing::new();
                        snapshot_pair = None;
                        pointer = DxgiPointerOverlay::default();
                    }
                    match Self::create_output_duplication(
                        &cap_device,
                        target_device_name.as_deref(),
                    ) {
                        Ok(d) => {
                            dupl_opt = Some(d);
                            pointer.reset_shape();
                            emitted_first = false;
                            continue;
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(30));
                            continue;
                        }
                    }
                };

                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut desktop_res: Option<IDXGIResource> = None;
                let res = unsafe { dupl.AcquireNextFrame(16, &mut frame_info, &mut desktop_res) };
                match res {
                    Ok(()) => {
                        if capture_cursor {
                            pointer.update_from_frame(dupl, &frame_info);
                        }
                        let has_frame_update = frame_info.LastPresentTime != 0
                            || (capture_cursor && frame_info.LastMouseUpdateTime != 0)
                            || !emitted_first;
                        // Under brief encoder backpressure, skip copying into the encoder ring so
                        // we never overwrite an in-flight queued slot (tearing/out-of-order frames).
                        let queue_has_room = !tx.is_full() || !emitted_first;

                        let copied = if has_frame_update
                            && queue_has_room
                            && let Some(res_obj) = desktop_res.take()
                            && let Ok(src_tex) = res_obj.cast::<ID3D11Texture2D>()
                        {
                            let mut desc = D3D11_TEXTURE2D_DESC::default();
                            unsafe { src_tex.GetDesc(&mut desc) };
                            if desc.Width > 0
                                && desc.Height > 0
                                && let Some((cap_tex, enc_tex)) = ring.next_pair(
                                    &cap_device,
                                    &w_d3d.device,
                                    desc.Width,
                                    desc.Height,
                                    desc.Format,
                                )
                            {
                                unsafe {
                                    cap_context.CopyResource(&cap_tex, &src_tex);
                                }
                                Some((desc.Width, desc.Height, desc.Format, cap_tex, enc_tex))
                            } else {
                                None
                            }
                        } else {
                            drop(desktop_res);
                            None
                        };

                        // Release the DXGI duplication frame immediately after copying so the
                        // display compositor / exclusive-fullscreen swapchain is never held up.
                        let _ = unsafe { dupl.ReleaseFrame() };

                        if let Some((width, height, format, cap_tex, enc_tex)) = copied {
                            if capture_cursor {
                                pointer.composite_onto(
                                    &cap_device,
                                    &cap_context,
                                    &cap_tex,
                                    width,
                                    height,
                                    format,
                                );
                            }
                            update_cross_device_snapshot(
                                &cap_device,
                                &cap_context,
                                &w_d3d.device,
                                &cap_tex,
                                width,
                                height,
                                format,
                                &mut snapshot_pair,
                                &w_latest,
                            );
                            unsafe {
                                cap_context.Flush();
                            }
                            emitted_first = true;
                            let pts_us = started.elapsed().as_micros() as u64;
                            let token = w_registry.insert(enc_tex);
                            let captured = CapturedFrame {
                                width,
                                height,
                                format: PixelFormat::Bgra8,
                                pts_us,
                                capture_latency_us: 500,
                                payload: FrameSurfacePayload::ZeroCopyGpuHandle {
                                    kind: NativeGpuHandleKind::D3D11Texture2D,
                                    raw_handle: token,
                                    modifier: 0,
                                    stride: width * 4,
                                },
                            };
                            if tx.try_send(captured).is_err() {
                                w_registry.remove(token);
                            }
                        }
                    }
                    Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                    // Any non-timeout error (DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_INVALID_CALL,
                    // E_ACCESSDENIED during exclusive-fullscreen/resolution transitions or UAC)
                    // invalidates the duplication session and requires re-acquiring a fresh one.
                    Err(_) => {
                        dupl_opt = None;
                        pointer.reset_shape();
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        });

        Ok(Self {
            shared_d3d,
            halt,
            rx,
            registry,
            latest_tex,
            screenshot_staging: None,
            worker: Some(worker),
            stopped: false,
        })
    }
}

impl CaptureSession for DxgiDuplicationCaptureSession {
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
        let deadline = Instant::now() + Duration::from_millis(1000);
        loop {
            let cached = {
                let guard = self.latest_tex.lock();
                guard
                    .as_ref()
                    .map(|(w, h, fmt, tex)| (*w, *h, *fmt, tex.0.clone()))
            };
            if let Some((w, h, fmt, tex)) = cached {
                return Ok(copy_texture_to_bgra_bytes(
                    &self.shared_d3d.device,
                    &self.shared_d3d.context,
                    &tex,
                    &mut self.screenshot_staging,
                    w,
                    h,
                    fmt,
                )
                .map(|bgra| (w, h, bgra)));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn active_engine_label(&self) -> String {
        "DXGI Desktop Duplication".to_string()
    }

    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.halt.store(true, Ordering::Release);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.latest_tex.lock().take();
        self.screenshot_staging = None;
        self.registry.clear();
    }
}

impl Drop for DxgiDuplicationCaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn update_cross_device_snapshot(
    cap_device: &ID3D11Device,
    cap_context: &ID3D11DeviceContext,
    enc_device: &ID3D11Device,
    src_tex: &ID3D11Texture2D,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    cache: &mut Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D, ID3D11Texture2D)>,
    shared_latest: &Mutex<LatestSnapshotTexture>,
) {
    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { src_tex.GetDesc(&mut src_desc) };
    let needs_new = !matches!(
        cache.as_ref(),
        Some((w, h, fmt, _, _)) if *w == src_desc.Width && *h == src_desc.Height && *fmt == format
    );
    if needs_new {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: src_desc.Width,
            Height: src_desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        let mut cap_opt: Option<ID3D11Texture2D> = None;
        if unsafe { cap_device.CreateTexture2D(&desc, None, Some(&mut cap_opt)) }.is_ok()
            && let Some(cap_snap) = cap_opt
            && let Ok(res) = cap_snap.cast::<IDXGIResource>()
            && let Ok(shared_handle) = unsafe { res.GetSharedHandle() }
        {
            let mut enc_opt: Option<ID3D11Texture2D> = None;
            if unsafe { enc_device.OpenSharedResource(shared_handle, &mut enc_opt) }.is_ok()
                && let Some(enc_snap) = enc_opt
            {
                *cache = Some((src_desc.Width, src_desc.Height, format, cap_snap, enc_snap));
            }
        }
    }
    if let Some((_, _, _, cap_snap, enc_snap)) = cache.as_ref() {
        unsafe {
            cap_context.CopyResource(cap_snap, src_tex);
        }
        *shared_latest.lock() = Some((width, height, format, SendD3dTexture(enc_snap.clone())));
    }
}

#[allow(clippy::too_many_arguments)]
fn update_snapshot_texture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src_tex: &ID3D11Texture2D,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    cache: &mut Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    shared_latest: &Mutex<LatestSnapshotTexture>,
) {
    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { src_tex.GetDesc(&mut src_desc) };
    let needs_new = !matches!(
        cache.as_ref(),
        Some((w, h, fmt, _)) if *w == src_desc.Width && *h == src_desc.Height && *fmt == format
    );
    if needs_new {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: src_desc.Width,
            Height: src_desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex_opt: Option<ID3D11Texture2D> = None;
        if unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex_opt)) }.is_ok()
            && let Some(t) = tex_opt
        {
            *cache = Some((src_desc.Width, src_desc.Height, format, t));
        }
    }
    if let Some((_, _, _, snap_tex)) = cache.as_ref() {
        unsafe {
            context.CopyResource(snap_tex, src_tex);
        }
        *shared_latest.lock() = Some((width, height, format, SendD3dTexture(snap_tex.clone())));
    }
}

struct OwnedBgraRing {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    slots: Vec<ID3D11Texture2D>,
    cursor: usize,
}

unsafe impl Send for OwnedBgraRing {}

impl OwnedBgraRing {
    fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            slots: Vec::new(),
            cursor: 0,
        }
    }

    fn next_texture(
        &mut self,
        device: &ID3D11Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
    ) -> Option<ID3D11Texture2D> {
        if self.slots.len() != OWNED_BGRA_RING_SLOTS
            || self.width != width
            || self.height != height
            || self.format != format
        {
            self.slots.clear();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            for _ in 0..OWNED_BGRA_RING_SLOTS {
                let mut tex: Option<ID3D11Texture2D> = None;
                if unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_ok()
                    && let Some(t) = tex
                {
                    self.slots.push(t);
                }
            }
            self.width = width;
            self.height = height;
            self.format = format;
            self.cursor = 0;
        }
        if self.slots.is_empty() {
            return None;
        }
        let tex = self.slots[self.cursor % self.slots.len()].clone();
        self.cursor = self.cursor.wrapping_add(1);
        Some(tex)
    }
}

struct SendWinRt<T>(T);
unsafe impl<T> Send for SendWinRt<T> {}
unsafe impl<T> Sync for SendWinRt<T> {}

struct WgcCallbackState {
    last_size: SizeInt32,
    ring: OwnedBgraRing,
    staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    snapshot_tex: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
}

unsafe impl Send for WgcCallbackState {}

struct WgcCaptureSession {
    shared_d3d: Arc<SharedD3d11Context>,
    _winrt_device: SendWinRt<IDirect3DDevice>,
    _item: SendWinRt<GraphicsCaptureItem>,
    frame_pool: SendWinRt<Direct3D11CaptureFramePool>,
    session: SendWinRt<GraphicsCaptureSession>,
    frame_arrived_token: Option<i64>,
    halt: Arc<AtomicBool>,
    callback_state: Arc<Mutex<WgcCallbackState>>,
    latest_tex: SharedLatestTexture,
    screenshot_staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    rx: Receiver<CapturedFrame>,
    registry: Arc<WinSurfaceRegistry>,
    screenshot_req: Arc<AtomicBool>,
    screenshot_rx: Receiver<(u32, u32, Vec<u8>)>,
    stopped: bool,
}

unsafe impl Send for WgcCaptureSession {}

impl WgcCaptureSession {
    fn start(
        params: CaptureStartParams,
        shared_d3d: Arc<SharedD3d11Context>,
        registry: Arc<WinSurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        ensure_thread_winrt_mta();

        let supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
        if !supported {
            return Err(DomainError::UnsupportedHardware(
                "현재 Windows 버전에서 Windows Graphics Capture를 지원하지 않습니다".to_string(),
            ));
        }

        let monitor = resolve_monitor_handle(params.source_id.as_deref());
        if monitor.is_invalid() {
            return Err(DomainError::Engine(
                "선택한 모니터 탐색에 실패했습니다".to_string(),
            ));
        }

        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| DomainError::Engine(format!("WGC 인터옵 초기화 실패: {e}")))?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor) }
            .map_err(|e| DomainError::Engine(format!("모니터 캡처 대상 생성 실패: {e}")))?;
        let initial_size = item
            .Size()
            .map_err(|e| DomainError::Engine(format!("모니터 해상도 조회 실패: {e}")))?;
        if initial_size.Width <= 0 || initial_size.Height <= 0 {
            return Err(DomainError::Engine(
                "모니터 크기가 유효하지 않습니다".to_string(),
            ));
        }

        let winrt_device = shared_d3d.create_winrt_device()?;
        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            WGC_FRAME_POOL_BUFFERS,
            initial_size,
        )
        .map_err(|e| DomainError::Engine(format!("WGC Free-Threaded 프레임 풀 생성 실패: {e}")))?;

        let session = frame_pool
            .CreateCaptureSession(&item)
            .map_err(|e| DomainError::Engine(format!("WGC 캡처 세션 생성 실패: {e}")))?;

        configure_wgc_session_options(&session, params.capture_cursor, params.fps);

        let (tx, rx) = bounded(4);
        let (screenshot_tx, screenshot_rx) = bounded(1);
        let screenshot_req = Arc::new(AtomicBool::new(false));
        let halt = Arc::new(AtomicBool::new(false));
        let latest_tex: SharedLatestTexture = Arc::new(Mutex::new(None));
        let callback_state = Arc::new(Mutex::new(WgcCallbackState {
            last_size: initial_size,
            ring: OwnedBgraRing::new(),
            staging: None,
            snapshot_tex: None,
        }));

        let cb_halt = Arc::clone(&halt);
        let cb_state = Arc::clone(&callback_state);
        let cb_d3d = Arc::clone(&shared_d3d);
        let cb_winrt_dev = SendWinRt(winrt_device.clone());
        let cb_registry = Arc::clone(&registry);
        let cb_latest = Arc::clone(&latest_tex);
        let cb_shot_req = Arc::clone(&screenshot_req);
        let started = Instant::now();

        let frame_arrived_token = frame_pool
            .FrameArrived(
                &TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                    move |sender, _| {
                        let winrt_dev = &cb_winrt_dev;
                        if cb_halt.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        let Some(pool) = sender.as_ref() else {
                            return Ok(());
                        };
                        let mut state = cb_state.lock();
                        if cb_halt.load(Ordering::Acquire) {
                            return Ok(());
                        }

                        let Ok(frame) = pool.TryGetNextFrame() else {
                            return Ok(());
                        };
                        let Ok(content_size) = frame.ContentSize() else {
                            return Ok(());
                        };
                        if content_size.Width <= 0 || content_size.Height <= 0 {
                            return Ok(());
                        }

                        if content_size.Width != state.last_size.Width
                            || content_size.Height != state.last_size.Height
                        {
                            drop(frame);
                            let _ = pool.Recreate(
                                &winrt_dev.0,
                                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                                WGC_FRAME_POOL_BUFFERS,
                                content_size,
                            );
                            state.last_size = content_size;
                            return Ok(());
                        }

                        if tx.is_full()
                            && !cb_shot_req.load(Ordering::Relaxed)
                            && state.snapshot_tex.is_some()
                        {
                            drop(frame);
                            return Ok(());
                        }

                        let Ok(surface) = frame.Surface() else {
                            return Ok(());
                        };
                        let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>() else {
                            return Ok(());
                        };
                        let Ok(src_tex) = (unsafe { access.GetInterface::<ID3D11Texture2D>() })
                        else {
                            return Ok(());
                        };

                        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
                        unsafe { src_tex.GetDesc(&mut src_desc) };
                        let width = (content_size.Width as u32).min(src_desc.Width);
                        let height = (content_size.Height as u32).min(src_desc.Height);
                        if width == 0 || height == 0 {
                            return Ok(());
                        }

                        let Some(owned_tex) = state.ring.next_texture(
                            &cb_d3d.device,
                            src_desc.Width,
                            src_desc.Height,
                            src_desc.Format,
                        ) else {
                            return Ok(());
                        };

                        unsafe {
                            cb_d3d.context.CopyResource(&owned_tex, &src_tex);
                        }

                        // Release WGC's frame buffer immediately so DWM never blocks or overwrites
                        // the surface while the encoder processes our private ring texture copy.
                        drop(src_tex);
                        drop(access);
                        drop(surface);
                        drop(frame);

                        update_snapshot_texture(
                            &cb_d3d.device,
                            &cb_d3d.context,
                            &owned_tex,
                            width,
                            height,
                            src_desc.Format,
                            &mut state.snapshot_tex,
                            &cb_latest,
                        );

                        if cb_shot_req.swap(false, Ordering::SeqCst)
                            && let Some(bgra) = copy_texture_to_bgra_bytes(
                                &cb_d3d.device,
                                &cb_d3d.context,
                                &owned_tex,
                                &mut state.staging,
                                width,
                                height,
                                src_desc.Format,
                            )
                        {
                            let _ = screenshot_tx.try_send((width, height, bgra));
                        }

                        let pts_us = started.elapsed().as_micros() as u64;
                        let token = cb_registry.insert(owned_tex);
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
                        if tx.try_send(captured).is_err() {
                            cb_registry.remove(token);
                        }
                        Ok(())
                    },
                ),
            )
            .map_err(|e| DomainError::Engine(format!("WGC FrameArrived 등록 실패: {e}")))?;

        session
            .StartCapture()
            .map_err(|e| DomainError::Engine(format!("WGC 캡처 시작 실패: {e}")))?;

        Ok(Self {
            shared_d3d,
            _winrt_device: SendWinRt(winrt_device),
            _item: SendWinRt(item),
            frame_pool: SendWinRt(frame_pool),
            session: SendWinRt(session),
            frame_arrived_token: Some(frame_arrived_token),
            halt,
            callback_state,
            latest_tex,
            screenshot_staging: None,
            rx,
            registry,
            screenshot_req,
            screenshot_rx,
            stopped: false,
        })
    }
}

fn configure_wgc_session_options(session: &GraphicsCaptureSession, capture_cursor: bool, fps: u32) {
    let class_name = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
    if ApiInformation::IsPropertyPresent(&class_name, &HSTRING::from("IsCursorCaptureEnabled"))
        .unwrap_or(false)
    {
        let _ = session.SetIsCursorCaptureEnabled(capture_cursor);
    }
    if ApiInformation::IsPropertyPresent(&class_name, &HSTRING::from("IsBorderRequired"))
        .unwrap_or(false)
    {
        let _ = session.SetIsBorderRequired(false);
    }
    if ApiInformation::IsPropertyPresent(&class_name, &HSTRING::from("MinUpdateInterval"))
        .unwrap_or(false)
    {
        let interval_100ns = (10_000_000i64 / fps.clamp(1, 360) as i64).max(1);
        let _ = session.SetMinUpdateInterval(TimeSpan {
            Duration: interval_100ns,
        });
    }
}

fn copy_texture_to_bgra_bytes(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    src_tex: &ID3D11Texture2D,
    staging_cache: &mut Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Option<Vec<u8>> {
    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { src_tex.GetDesc(&mut src_desc) };
    let needs_new = !matches!(
        staging_cache.as_ref(),
        Some((w, h, fmt, _)) if *w == src_desc.Width && *h == src_desc.Height && *fmt == format
    );
    if needs_new {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: src_desc.Width,
            Height: src_desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.ok()?;
        *staging_cache = Some((src_desc.Width, src_desc.Height, format, tex?));
    }

    let (_, _, _, staging) = staging_cache.as_ref()?;
    unsafe {
        context.CopyResource(staging, src_tex);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .ok()?;

        let copy_w = width.min(src_desc.Width) as usize;
        let copy_h = height.min(src_desc.Height) as usize;
        let row_bytes = copy_w * 4;
        let pitch = mapped.RowPitch as usize;
        let mut out = Vec::with_capacity(row_bytes * copy_h);
        if !mapped.pData.is_null() && pitch >= row_bytes {
            let base = mapped.pData as *const u8;
            for y in 0..copy_h {
                let row = std::slice::from_raw_parts(base.add(y * pitch), row_bytes);
                out.extend_from_slice(row);
            }
        }
        context.Unmap(staging, 0);
        if out.len() == row_bytes * copy_h {
            Some(out)
        } else {
            None
        }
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
        let cached = {
            let guard = self.latest_tex.lock();
            guard
                .as_ref()
                .map(|(w, h, fmt, tex)| (*w, *h, *fmt, tex.0.clone()))
        };
        if let Some((w, h, fmt, tex)) = cached
            && let Some(bgra) = copy_texture_to_bgra_bytes(
                &self.shared_d3d.device,
                &self.shared_d3d.context,
                &tex,
                &mut self.screenshot_staging,
                w,
                h,
                fmt,
            )
        {
            return Ok(Some((w, h, bgra)));
        }

        self.screenshot_req.store(true, Ordering::SeqCst);
        if let Ok(shot) = self.screenshot_rx.recv_timeout(Duration::from_millis(1500)) {
            return Ok(Some(shot));
        }

        let cached_retry = {
            let guard = self.latest_tex.lock();
            guard
                .as_ref()
                .map(|(w, h, fmt, tex)| (*w, *h, *fmt, tex.0.clone()))
        };
        if let Some((w, h, fmt, tex)) = cached_retry {
            return Ok(copy_texture_to_bgra_bytes(
                &self.shared_d3d.device,
                &self.shared_d3d.context,
                &tex,
                &mut self.screenshot_staging,
                w,
                h,
                fmt,
            )
            .map(|bgra| (w, h, bgra)));
        }
        Ok(None)
    }

    fn active_engine_label(&self) -> String {
        let _ = self.shared_d3d.is_healthy();
        "Windows Graphics Capture".to_string()
    }

    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.halt.store(true, Ordering::Release);
        // Wait for any active FrameArrived callback to finish before tearing down WinRT objects.
        let mut state = self.callback_state.lock();
        if let Some(token) = self.frame_arrived_token.take() {
            let _ = self.frame_pool.0.RemoveFrameArrived(token);
        }
        let _ = self.session.0.Close();
        let _ = self.frame_pool.0.Close();
        state.ring.slots.clear();
        state.staging = None;
        state.snapshot_tex = None;
        drop(state);
        self.latest_tex.lock().take();
        self.screenshot_staging = None;
        self.registry.clear();
    }
}

impl Drop for WgcCaptureSession {
    fn drop(&mut self) {
        self.stop();
    }
}

struct D3d11BgraToNv12Processor {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    nv12_ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    cursor: usize,
    frame_index: u32,
}

unsafe impl Send for D3d11BgraToNv12Processor {}

impl D3d11BgraToNv12Processor {
    fn create(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
        fps: u32,
    ) -> Result<Self, DomainError> {
        let video_device: ID3D11VideoDevice = device.cast().map_err(|e| {
            DomainError::UnsupportedHardware(format!("ID3D11VideoDevice 미지원: {e}"))
        })?;
        let video_context: ID3D11VideoContext = context.cast().map_err(|e| {
            DomainError::UnsupportedHardware(format!("ID3D11VideoContext 미지원: {e}"))
        })?;

        let rate = DXGI_RATIONAL {
            Numerator: fps.max(1),
            Denominator: 1,
        };
        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: src_w,
            InputHeight: src_h,
            OutputFrameRate: rate,
            OutputWidth: dst_w,
            OutputHeight: dst_h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };

        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content_desc) }
            .map_err(|e| DomainError::Engine(format!("비디오 프로세서 열거자 생성 실패: {e}")))?;
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|e| DomainError::Engine(format!("비디오 프로세서 생성 실패: {e}")))?;

        // Input: Full-range RGB (0-255), BT.709 matrix.
        // Output: Studio-range YCbCr (16-235), BT.709 matrix.
        let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: (1 << 2) | (2 << 4),
        };
        let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
            _bitfield: (1 << 2) | (1 << 4),
        };
        unsafe {
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &in_cs);
            video_context.VideoProcessorSetOutputColorSpace(&processor, &out_cs);
        }

        let mut nv12_ring = Vec::with_capacity(NV12_OUTPUT_RING_SLOTS);
        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: dst_w,
            Height: dst_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };

        for _ in 0..NV12_OUTPUT_RING_SLOTS {
            let mut tex_opt: Option<ID3D11Texture2D> = None;
            unsafe { device.CreateTexture2D(&tex_desc, None, Some(&mut tex_opt)) }
                .map_err(|e| DomainError::Engine(format!("NV12 출력 텍스처 생성 실패: {e}")))?;
            let tex = tex_opt.ok_or_else(|| {
                DomainError::Engine("NV12 텍스처 핸들이 비어 있습니다".to_string())
            })?;
            let res: ID3D11Resource = tex
                .cast()
                .map_err(|e| DomainError::Engine(format!("NV12 리소스 변환 실패: {e}")))?;
            let mut out_view_opt: Option<ID3D11VideoProcessorOutputView> = None;
            unsafe {
                video_device.CreateVideoProcessorOutputView(
                    &res,
                    &enumerator,
                    &out_view_desc,
                    Some(&mut out_view_opt),
                )
            }
            .map_err(|e| DomainError::Engine(format!("NV12 출력 뷰 생성 실패: {e}")))?;
            let out_view = out_view_opt.ok_or_else(|| {
                DomainError::Engine("NV12 출력 뷰 핸들이 비어 있습니다".to_string())
            })?;
            nv12_ring.push((tex, out_view));
        }

        Ok(Self {
            video_device,
            video_context,
            enumerator,
            processor,
            src_w,
            src_h,
            dst_w,
            dst_h,
            nv12_ring,
            cursor: 0,
            frame_index: 0,
        })
    }

    fn convert(&mut self, src_tex: &ID3D11Texture2D) -> Result<ID3D11Texture2D, DomainError> {
        let src_res: ID3D11Resource = src_tex
            .cast()
            .map_err(|e| DomainError::Engine(format!("입력 텍스처 리소스 변환 실패: {e}")))?;
        let in_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut in_view_opt: Option<ID3D11VideoProcessorInputView> = None;
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                &src_res,
                &self.enumerator,
                &in_view_desc,
                Some(&mut in_view_opt),
            )
        }
        .map_err(|e| DomainError::Engine(format!("비디오 입력 뷰 생성 실패: {e}")))?;
        let in_view = in_view_opt.ok_or_else(|| {
            DomainError::Engine("비디오 입력 뷰 핸들이 비어 있습니다".to_string())
        })?;

        let idx = self.cursor % self.nv12_ring.len();
        self.cursor = self.cursor.wrapping_add(1);
        let (out_tex, out_view) = &self.nv12_ring[idx];

        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            OutputIndex: 0,
            InputFrameOrField: 0,
            PastFrames: 0,
            FutureFrames: 0,
            ppPastSurfaces: std::ptr::null_mut(),
            pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
            ppFutureSurfaces: std::ptr::null_mut(),
            ppPastSurfacesRight: std::ptr::null_mut(),
            pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
            ppFutureSurfacesRight: std::ptr::null_mut(),
        };

        let blt_res = unsafe {
            self.video_context.VideoProcessorBlt(
                &self.processor,
                out_view,
                self.frame_index,
                std::slice::from_ref(&stream),
            )
        };
        unsafe {
            let _ = std::mem::ManuallyDrop::take(&mut stream.pInputSurface);
            let _ = std::mem::ManuallyDrop::take(&mut stream.pInputSurfaceRight);
        }
        blt_res.map_err(|e| DomainError::Engine(format!("GPU BGRA->NV12 변환 실패: {e}")))?;

        self.frame_index = self.frame_index.wrapping_add(1);
        Ok(out_tex.clone())
    }
}

struct ActivatedMft {
    activate: IMFActivate,
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    codec_api: Option<ICodecAPI>,
    is_async: bool,
    uses_d3d11: bool,
    mft_provides_samples: bool,
    output_buf_size: u32,
}

struct WindowsHardwareEncoderSession {
    params: EncoderStartParams,
    shared_d3d: Arc<SharedD3d11Context>,
    registry: Arc<WinSurfaceRegistry>,
    mft: Option<IMFTransform>,
    event_gen: Option<IMFMediaEventGenerator>,
    codec_api: Option<ICodecAPI>,
    activate: Option<IMFActivate>,
    is_async: bool,
    uses_d3d11: bool,
    mft_provides_samples: bool,
    output_buf_size: u32,
    pending_need_input: usize,
    pending_have_output: usize,
    video_processor: Option<D3d11BgraToNv12Processor>,
    gpu_processor_unavailable: bool,
    cpu_staging: Option<(u32, u32, DXGI_FORMAT, ID3D11Texture2D)>,
    cpu_nv12_buf: Vec<u8>,
    normalizer: BitstreamNormalizer,
}

unsafe impl Send for WindowsHardwareEncoderSession {}

impl Drop for WindowsHardwareEncoderSession {
    fn drop(&mut self) {
        // Release MFT interfaces before shutting down the IMFActivate object so hardware
        // MFTs tear down cleanly without leaving dangling GPU resources.
        self.event_gen = None;
        self.codec_api = None;
        self.mft = None;
        if let Some(act) = self.activate.take() {
            unsafe {
                let _ = act.ShutdownObject();
            }
        }
    }
}

impl WindowsHardwareEncoderSession {
    fn new(
        params: EncoderStartParams,
        shared_d3d: Arc<SharedD3d11Context>,
        registry: Arc<WinSurfaceRegistry>,
    ) -> Result<Self, DomainError> {
        ensure_mf_started()?;

        let out_subtype = match params.profile.codec {
            VideoCodec::Av1 => MFVideoFormat_AV1,
            VideoCodec::Hevc | VideoCodec::ProRes => MFVideoFormat_HEVC,
            VideoCodec::H264 => MFVideoFormat_H264,
        };

        let activated = unsafe {
            activate_video_mft(&params, out_subtype, Some(&shared_d3d.dxgi_manager))
        }
        .ok_or_else(|| {
            DomainError::UnsupportedHardware(format!(
                "{} 인코더 MFT를 초기화하지 못했습니다. 다른 비디오 인코더(H.264/HEVC)를 선택해 주십시오",
                params.profile.display_name
            ))
        })?;

        Ok(Self {
            normalizer: BitstreamNormalizer::new(params.profile.codec),
            params,
            shared_d3d,
            registry,
            mft: Some(activated.mft),
            event_gen: activated.event_gen,
            codec_api: activated.codec_api,
            activate: Some(activated.activate),
            is_async: activated.is_async,
            uses_d3d11: activated.uses_d3d11,
            mft_provides_samples: activated.mft_provides_samples,
            output_buf_size: activated.output_buf_size,
            pending_need_input: 0,
            pending_have_output: 0,
            video_processor: None,
            gpu_processor_unavailable: false,
            cpu_staging: None,
            cpu_nv12_buf: Vec::new(),
        })
    }

    fn mft(&self) -> Result<&IMFTransform, DomainError> {
        self.mft.as_ref().ok_or_else(|| {
            DomainError::Engine("비디오 인코더 MFT가 이미 종료되었습니다".to_string())
        })
    }

    fn build_input_sample_from_bgra(
        &mut self,
        bgra: &[u8],
        stride: usize,
        src_w: u32,
        src_h: u32,
        pts_us: u64,
        duration_us: u64,
    ) -> Result<IMFSample, DomainError> {
        let dst_w = (self.params.width & !1).max(2);
        let dst_h = (self.params.height & !1).max(2);

        bgra_to_nv12_scaled(
            bgra,
            stride,
            src_w,
            src_h,
            dst_w,
            dst_h,
            &mut self.cpu_nv12_buf,
        );

        let byte_len = self.cpu_nv12_buf.len() as u32;
        unsafe {
            let buf = MFCreateMemoryBuffer(byte_len)
                .map_err(|e| DomainError::Engine(format!("NV12 메모리 버퍼 실패: {e}")))?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)
                .map_err(|e| DomainError::Engine(format!("NV12 버퍼 잠금 실패: {e}")))?;
            std::ptr::copy_nonoverlapping(self.cpu_nv12_buf.as_ptr(), ptr, self.cpu_nv12_buf.len());
            let _ = buf.SetCurrentLength(byte_len);
            let _ = buf.Unlock();

            let sample = MFCreateSample()
                .map_err(|e| DomainError::Engine(format!("IMFSample 생성 실패: {e}")))?;
            sample
                .AddBuffer(&buf)
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            let _ = sample.SetSampleTime((pts_us * 10) as i64);
            let _ = sample.SetSampleDuration((duration_us * 10) as i64);
            Ok(sample)
        }
    }

    fn build_input_sample(
        &mut self,
        src_tex: &ID3D11Texture2D,
        pts_us: u64,
        duration_us: u64,
    ) -> Result<IMFSample, DomainError> {
        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { src_tex.GetDesc(&mut src_desc) };

        let dst_w = (self.params.width & !1).max(2);
        let dst_h = (self.params.height & !1).max(2);

        if self.uses_d3d11 && !self.gpu_processor_unavailable {
            let needs_recreate = !matches!(
                self.video_processor.as_ref(),
                Some(vp)
                    if vp.src_w == src_desc.Width
                        && vp.src_h == src_desc.Height
                        && vp.dst_w == dst_w
                        && vp.dst_h == dst_h
            );
            if needs_recreate {
                match D3d11BgraToNv12Processor::create(
                    &self.shared_d3d.device,
                    &self.shared_d3d.context,
                    src_desc.Width,
                    src_desc.Height,
                    dst_w,
                    dst_h,
                    self.params.fps,
                ) {
                    Ok(vp) => self.video_processor = Some(vp),
                    Err(_) => {
                        self.video_processor = None;
                        self.gpu_processor_unavailable = true;
                    }
                }
            }

            if let Some(vp) = self.video_processor.as_mut()
                && let Ok(nv12_tex) = vp.convert(src_tex)
            {
                unsafe {
                    let surf_buf: IMFMediaBuffer =
                        MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &nv12_tex, 0, false)
                            .map_err(|e| {
                                DomainError::Engine(format!("NV12 DXGI 서피스 래핑 실패: {e}"))
                            })?;
                    let sample: IMFSample = MFCreateSample()
                        .map_err(|e| DomainError::Engine(format!("IMFSample 생성 실패: {e}")))?;
                    sample
                        .AddBuffer(&surf_buf)
                        .map_err(|e| DomainError::Engine(e.to_string()))?;
                    let _ = sample.SetSampleTime((pts_us * 10) as i64);
                    let _ = sample.SetSampleDuration((duration_us * 10) as i64);
                    return Ok(sample);
                }
            }
        }

        // CPU staging fallback for non-D3D11-aware / software MFTs.
        let bgra = copy_texture_to_bgra_bytes(
            &self.shared_d3d.device,
            &self.shared_d3d.context,
            src_tex,
            &mut self.cpu_staging,
            src_desc.Width,
            src_desc.Height,
            src_desc.Format,
        )
        .ok_or_else(|| DomainError::Engine("BGRA 프레임 읽기 실패".to_string()))?;

        self.build_input_sample_from_bgra(
            &bgra,
            (src_desc.Width * 4) as usize,
            src_desc.Width,
            src_desc.Height,
            pts_us,
            duration_us,
        )
    }

    fn pump_async_events(&mut self) -> bool {
        let Some(event_gen) = self.event_gen.as_ref() else {
            return false;
        };
        let mut drain_complete = false;
        for _ in 0..64 {
            match unsafe { event_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(ev) => {
                    if let Ok(ev_type) = unsafe { ev.GetType() } {
                        let ev_i32 = ev_type as i32;
                        if ev_i32 == METransformNeedInput.0 {
                            self.pending_need_input = self.pending_need_input.saturating_add(1);
                        } else if ev_i32 == METransformHaveOutput.0 {
                            self.pending_have_output = self.pending_have_output.saturating_add(1);
                        } else if ev_i32 == METransformDrainComplete.0 {
                            drain_complete = true;
                        }
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                Err(_) => break,
            }
        }
        drain_complete
    }

    fn pull_one_output(&mut self, duration_us: u64) -> Option<EncodedVideoPacket> {
        let mft = self.mft.clone()?;
        for _attempt in 0..2 {
            let alloc_sample = if self.mft_provides_samples {
                None
            } else {
                let s = unsafe { MFCreateSample() }.ok();
                if let (Some(sample), Ok(buf)) = (s.as_ref(), unsafe {
                    MFCreateMemoryBuffer(self.output_buf_size)
                }) {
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

            let out_sample =
                unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pSample) };
            let _events = unsafe { std::mem::ManuallyDrop::take(&mut output_buffers[0].pEvents) };

            match hr {
                Ok(()) => {
                    let sample = out_sample?;
                    let buf = unsafe { sample.ConvertToContiguousBuffer() }.ok()?;
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    let mut cur_len = 0u32;
                    unsafe { buf.Lock(&mut ptr, None, Some(&mut cur_len)) }.ok()?;
                    let copied = if !ptr.is_null() && cur_len > 0 {
                        Some(unsafe { std::slice::from_raw_parts(ptr, cur_len as usize) }.to_vec())
                    } else {
                        None
                    };
                    let _ = unsafe { buf.Unlock() };
                    let bytes = copied?;
                    let pts_us = unsafe { sample.GetSampleTime() }.unwrap_or(0).max(0) as u64 / 10;
                    let clean_point = unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }
                        .unwrap_or(0)
                        != 0;
                    let unit = self.normalizer.process_sample(&bytes, clean_point)?;
                    return Some(EncodedVideoPacket {
                        codec: self.params.profile.codec,
                        pts_us,
                        dts_us: pts_us,
                        duration_us,
                        is_keyframe: unit.is_keyframe,
                        codec_config: unit.codec_config,
                        data: unit.data,
                    });
                }
                Err(e) if e.code() == MF_E_BUFFERTOOSMALL && !self.mft_provides_samples => {
                    self.output_buf_size =
                        (self.output_buf_size.saturating_mul(2)).clamp(262_144, 16 * 1024 * 1024);
                    continue;
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    unsafe {
                        if let Ok(new_type) = mft.GetOutputAvailableType(0, 0) {
                            let _ = mft.SetOutputType(0, &new_type, 0);
                            if let Ok(info) = mft.GetOutputStreamInfo(0) {
                                self.mft_provides_samples = (info.dwFlags & 0x0000_0300) != 0;
                                self.output_buf_size = info.cbSize.max(262_144);
                            }
                        }
                    }
                    if !self.is_async {
                        continue;
                    }
                    return None;
                }
                Err(_) => return None,
            }
        }
        None
    }

    fn drain_available_outputs(&mut self, duration_us: u64) -> Vec<EncodedVideoPacket> {
        let mut packets = Vec::new();
        if self.is_async {
            self.pump_async_events();
            while self.pending_have_output > 0 {
                self.pending_have_output -= 1;
                if let Some(pkt) = self.pull_one_output(duration_us) {
                    packets.push(pkt);
                }
                self.pump_async_events();
            }
        } else {
            for _ in 0..8 {
                let before = packets.len();
                if let Some(pkt) = self.pull_one_output(duration_us) {
                    packets.push(pkt);
                }
                if packets.len() == before {
                    break;
                }
            }
        }
        packets
    }
}

impl VideoEncoderSession for WindowsHardwareEncoderSession {
    fn encode_frame(
        &mut self,
        frame: &CapturedFrame,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        ensure_thread_winrt_mta();

        let duration_us = 1_000_000 / self.params.fps.max(1) as u64;
        let sample = match &frame.payload {
            FrameSurfacePayload::ZeroCopyGpuHandle {
                kind: NativeGpuHandleKind::D3D11Texture2D,
                raw_handle,
                ..
            } => {
                let Some(tex) = self.registry.take(*raw_handle) else {
                    return Ok(Vec::new());
                };
                self.build_input_sample(&tex, frame.pts_us, duration_us)?
            }
            FrameSurfacePayload::ZeroCopyGpuHandle {
                kind: NativeGpuHandleKind::DxgiSharedNtHandle,
                raw_handle,
                ..
            } => {
                if *raw_handle == 0 {
                    return Ok(Vec::new());
                }
                let mut tex_opt: Option<ID3D11Texture2D> = None;
                let opened = unsafe {
                    self.shared_d3d.device.OpenSharedResource(
                        HANDLE(*raw_handle as *mut std::ffi::c_void),
                        &mut tex_opt,
                    )
                };
                if opened.is_err() {
                    return Ok(Vec::new());
                }
                let Some(tex) = tex_opt else {
                    return Ok(Vec::new());
                };
                self.build_input_sample(&tex, frame.pts_us, duration_us)?
            }
            FrameSurfacePayload::CpuStagingBgra { stride, bytes } => self
                .build_input_sample_from_bgra(
                    bytes,
                    *stride as usize,
                    frame.width,
                    frame.height,
                    frame.pts_us,
                    duration_us,
                )?,
            FrameSurfacePayload::ZeroCopyGpuHandle { .. } => return Ok(Vec::new()),
        };

        let mut packets = Vec::new();
        let mft = self.mft()?.clone();

        if self.is_async {
            let wait_start = Instant::now();
            let deadline = wait_start + Duration::from_millis(25);
            loop {
                self.pump_async_events();
                while self.pending_have_output > 0 {
                    self.pending_have_output -= 1;
                    if let Some(pkt) = self.pull_one_output(duration_us) {
                        packets.push(pkt);
                    }
                    self.pump_async_events();
                }
                if self.pending_need_input > 0 || Instant::now() >= deadline {
                    break;
                }
                if wait_start.elapsed() < Duration::from_millis(3) {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }

            if self.pending_need_input == 0 {
                // Encoder queue is temporarily full; return any drained packets and skip stalling.
                return Ok(packets);
            }

            if force_keyframe && let Some(api) = self.codec_api.as_ref() {
                let val = VARIANT::from(1u32);
                let _ = unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &val) };
            }

            self.pending_need_input -= 1;
            let hr = unsafe { mft.ProcessInput(0, &sample, 0) };
            if let Err(err) = hr
                && err.code() != MF_E_NOTACCEPTING
            {
                return Err(DomainError::Engine(format!("MFT 입력 실패: {err}")));
            }
            packets.extend(self.drain_available_outputs(duration_us));
            Ok(packets)
        } else {
            if force_keyframe && let Some(api) = self.codec_api.as_ref() {
                let val = VARIANT::from(1u32);
                let _ = unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &val) };
            }

            match unsafe { mft.ProcessInput(0, &sample, 0) } {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    packets.extend(self.drain_available_outputs(duration_us));
                    let _ = unsafe { mft.ProcessInput(0, &sample, 0) };
                }
                Err(e) => {
                    return Err(DomainError::Engine(format!("MFT 입력 실패: {e}")));
                }
            }
            packets.extend(self.drain_available_outputs(duration_us));
            Ok(packets)
        }
    }

    fn drain_packets(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        ensure_thread_winrt_mta();
        let duration_us = 1_000_000 / self.params.fps.max(1) as u64;
        Ok(self.drain_available_outputs(duration_us))
    }

    fn flush(&mut self) -> Result<Vec<EncodedVideoPacket>, DomainError> {
        ensure_thread_winrt_mta();
        let duration_us = 1_000_000 / self.params.fps.max(1) as u64;
        let mft = self.mft()?.clone();
        unsafe {
            let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }

        let mut packets = Vec::new();
        if self.is_async {
            let deadline = Instant::now() + Duration::from_millis(500);
            loop {
                let done = self.pump_async_events();
                while self.pending_have_output > 0 {
                    self.pending_have_output -= 1;
                    if let Some(pkt) = self.pull_one_output(duration_us) {
                        packets.push(pkt);
                    }
                }
                if done || Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        } else {
            for _ in 0..32 {
                let Some(pkt) = self.pull_one_output(duration_us) else {
                    break;
                };
                packets.push(pkt);
            }
        }
        Ok(packets)
    }

    fn active_backend_label(&self) -> String {
        self.params.profile.display_name.clone()
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct ProbedCodecMfts {
    nvidia: bool,
    amd: bool,
    intel: bool,
    generic_hw: bool,
}

impl ProbedCodecMfts {
    fn any_hw(self) -> bool {
        self.nvidia || self.amd || self.intel || self.generic_hw
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct ProbedVideoMfts {
    h264: ProbedCodecMfts,
    hevc: ProbedCodecMfts,
    av1: ProbedCodecMfts,
}

fn read_mft_friendly_name(act: &IMFActivate) -> String {
    let mut name_ptr = PWSTR::null();
    let mut name_len = 0u32;
    let ok = unsafe {
        act.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut name_ptr, &mut name_len)
    };
    if ok.is_ok() && !name_ptr.is_null() {
        let s = unsafe { name_ptr.to_string() }.unwrap_or_default();
        unsafe {
            CoTaskMemFree(Some(name_ptr.0 as *const std::ffi::c_void));
        }
        s
    } else {
        String::new()
    }
}

fn classify_mft_backend(friendly_name: &str) -> Option<EncoderBackendKind> {
    let lower = friendly_name.to_ascii_lowercase();
    if lower.contains("nvidia") || lower.contains("nvenc") {
        Some(EncoderBackendKind::NvidiaNvenc)
    } else if lower.contains("amd") || lower.contains("amf") || lower.contains("radeon") {
        Some(EncoderBackendKind::AmdAmf)
    } else if lower.contains("intel") || lower.contains("qsv") || lower.contains("quicksync") {
        Some(EncoderBackendKind::IntelQuickSync)
    } else {
        None
    }
}

fn probe_all_video_mfts() -> ProbedVideoMfts {
    if ensure_mf_started().is_err() {
        return ProbedVideoMfts::default();
    }
    ProbedVideoMfts {
        h264: probe_codec_hw_mfts(MFVideoFormat_H264),
        hevc: probe_codec_hw_mfts(MFVideoFormat_HEVC),
        av1: probe_codec_hw_mfts(MFVideoFormat_AV1),
    }
}

fn probe_codec_hw_mfts(out_subtype: GUID) -> ProbedCodecMfts {
    let mut probed = ProbedCodecMfts::default();
    let out_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: out_subtype,
    };
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;

    let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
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
    if ok.is_err() || activates_ptr.is_null() {
        return probed;
    }

    for i in 0..count as usize {
        if let Some(act) = unsafe { std::ptr::read(activates_ptr.add(i)) } {
            let name = read_mft_friendly_name(&act);
            // Verify the hardware MFT can actually activate on this system (e.g. skip
            // dormant iGPU MFTs with no active display that fail ActivateObject).
            if let Ok(mft) = unsafe { act.ActivateObject::<IMFTransform>() } {
                drop(mft);
                let _ = unsafe { act.ShutdownObject() };
                match classify_mft_backend(&name) {
                    Some(EncoderBackendKind::NvidiaNvenc) => probed.nvidia = true,
                    Some(EncoderBackendKind::AmdAmf) => probed.amd = true,
                    Some(EncoderBackendKind::IntelQuickSync) => probed.intel = true,
                    _ => probed.generic_hw = true,
                }
            }
        }
    }
    unsafe {
        CoTaskMemFree(Some(activates_ptr as *const std::ffi::c_void));
    }
    probed
}

unsafe fn activate_video_mft(
    params: &EncoderStartParams,
    out_subtype: GUID,
    dxgi_manager: Option<&IMFDXGIDeviceManager>,
) -> Option<ActivatedMft> {
    let flag_passes = [
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
    ];

    for flags in flag_passes {
        if let Some(activated) =
            unsafe { try_activate_mft_pass(params, out_subtype, flags, dxgi_manager) }
        {
            return Some(activated);
        }
    }
    None
}

unsafe fn try_activate_mft_pass(
    params: &EncoderStartParams,
    out_subtype: GUID,
    flags: windows::Win32::Media::MediaFoundation::MFT_ENUM_FLAG,
    dxgi_manager: Option<&IMFDXGIDeviceManager>,
) -> Option<ActivatedMft> {
    let out_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: out_subtype,
    };
    let mut activates_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;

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
        return None;
    }

    let mut candidates = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        if let Some(act) = unsafe { std::ptr::read(activates_ptr.add(i)) } {
            let name = read_mft_friendly_name(&act);
            let backend = classify_mft_backend(&name);
            let priority = if backend == Some(params.profile.backend) {
                0u8
            } else if backend.is_some() {
                1u8
            } else {
                2u8
            };
            candidates.push((priority, act));
        }
    }
    unsafe {
        CoTaskMemFree(Some(activates_ptr as *const std::ffi::c_void));
    }

    candidates.sort_by_key(|(prio, _)| *prio);

    for (_, act) in candidates {
        let Ok(mft) = (unsafe { act.ActivateObject::<IMFTransform>() }) else {
            continue;
        };
        if let Some(configured) =
            unsafe { configure_video_mft(act.clone(), mft, params, out_subtype, dxgi_manager) }
        {
            // Keep `act` alive inside `ActivatedMft` — calling `ShutdownObject()` while the MFT
            // is in use terminates hardware MFTs with MF_E_SHUTDOWN (0xC00D3E85).
            return Some(configured);
        }
        // Only tear down candidates whose activation succeeded but configuration failed.
        let _ = unsafe { act.ShutdownObject() };
    }
    None
}

unsafe fn configure_video_mft(
    activate: IMFActivate,
    mft: IMFTransform,
    params: &EncoderStartParams,
    out_subtype: GUID,
    dxgi_manager: Option<&IMFDXGIDeviceManager>,
) -> Option<ActivatedMft> {
    let mut is_async = false;
    let mut d3d11_aware = false;
    if let Ok(attrs) = unsafe { mft.GetAttributes() } {
        is_async = unsafe { attrs.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0) != 0;
        if is_async {
            unsafe { attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }.ok()?;
        }
        d3d11_aware = unsafe { attrs.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0) != 0;
    }

    let uses_d3d11 = if d3d11_aware && let Some(mgr) = dxgi_manager {
        unsafe { mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize) }.is_ok()
    } else {
        false
    };

    let bitrate = params.bitrate_bps.clamp(500_000, u32::MAX as u64) as u32;
    let vbv_buffer_bytes = (bitrate / 8).max(262_144);
    let codec_api = mft.cast::<ICodecAPI>().ok();
    if let Some(api) = codec_api.as_ref() {
        let low_latency = VARIANT::from(true);
        let _ = unsafe { api.SetValue(&CODECAPI_AVLowLatencyMode, &low_latency) };
        match params.rate_control {
            RateControlMode::Cbr => {
                let _ = unsafe {
                    api.SetValue(
                        &CODECAPI_AVEncCommonRateControlMode,
                        &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
                    )
                };
                let _ = unsafe {
                    api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate))
                };
                let _ = unsafe {
                    api.SetValue(
                        &CODECAPI_AVEncCommonBufferSize,
                        &VARIANT::from(vbv_buffer_bytes),
                    )
                };
            }
            RateControlMode::Vbr => {
                let _ = unsafe {
                    api.SetValue(
                        &CODECAPI_AVEncCommonRateControlMode,
                        &VARIANT::from(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32),
                    )
                };
                let _ = unsafe {
                    api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate))
                };
                let max_br = ((bitrate as u64).saturating_mul(5) / 4).min(u32::MAX as u64) as u32;
                let _ = unsafe {
                    api.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &VARIANT::from(max_br))
                };
                let _ = unsafe {
                    api.SetValue(
                        &CODECAPI_AVEncCommonBufferSize,
                        &VARIANT::from(vbv_buffer_bytes),
                    )
                };
            }
            RateControlMode::Cqp(q) => {
                let qp = q.min(51) as u64;
                let quality = ((51u32.saturating_sub(qp as u32)) * 100 / 51).clamp(1, 100);
                let _ = unsafe {
                    api.SetValue(
                        &CODECAPI_AVEncCommonRateControlMode,
                        &VARIANT::from(eAVEncCommonRateControlMode_Quality.0 as u32),
                    )
                };
                let _ =
                    unsafe { api.SetValue(&CODECAPI_AVEncCommonQuality, &VARIANT::from(quality)) };
                let packed_qp = qp | (qp << 16) | (qp << 32);
                let _ = unsafe {
                    api.SetValue(&CODECAPI_AVEncVideoEncodeQP, &VARIANT::from(packed_qp))
                };
                let _ = unsafe {
                    api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate))
                };
            }
        }
        let gop = params.keyframe_interval_frames.max(1);
        let _ = unsafe { api.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(gop)) };
    }

    let dst_w = (params.width & !1).max(2);
    let dst_h = (params.height & !1).max(2);
    let packed_size = ((dst_w as u64) << 32) | (dst_h as u64);
    let packed_fps = ((params.fps.max(1) as u64) << 32) | 1u64;

    let out_type = unsafe { MFCreateMediaType() }.ok()?;
    let _ = unsafe { out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video) };
    let _ = unsafe { out_type.SetGUID(&MF_MT_SUBTYPE, &out_subtype) };
    let _ = unsafe { out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate) };
    let _ =
        unsafe { out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32) };
    let _ = unsafe { out_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size) };
    let _ = unsafe { out_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps) };
    match params.profile.codec {
        VideoCodec::H264 => {
            let _ = unsafe {
                out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)
            };
        }
        VideoCodec::Hevc | VideoCodec::ProRes => {
            let _ = unsafe {
                out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH265VProfile_Main_420_8.0 as u32)
            };
        }
        VideoCodec::Av1 => {}
    }
    unsafe { mft.SetOutputType(0, &out_type, 0) }.ok()?;

    let in_type = unsafe { MFCreateMediaType() }.ok()?;
    let _ = unsafe { in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video) };
    let _ = unsafe { in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12) };
    let _ =
        unsafe { in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32) };
    let _ = unsafe { in_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size) };
    let _ = unsafe { in_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps) };
    unsafe { mft.SetInputType(0, &in_type, 0) }.ok()?;

    let stream_info = unsafe { mft.GetOutputStreamInfo(0) }.ok();
    let mft_provides_samples = stream_info
        .map(|s| (s.dwFlags & 0x0000_0300) != 0)
        .unwrap_or(false);
    let output_buf_size = stream_info
        .map(|s| s.cbSize.max(262_144))
        .unwrap_or(524_288);

    let event_gen = if is_async {
        Some(mft.cast::<IMFMediaEventGenerator>().ok()?)
    } else {
        None
    };

    unsafe {
        let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
        let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    }

    Some(ActivatedMft {
        activate,
        mft,
        event_gen,
        codec_api,
        is_async,
        uses_d3d11,
        mft_provides_samples,
        output_buf_size,
    })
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
    mft: Option<IMFTransform>,
    activate: Option<IMFActivate>,
    sample_rate: u32,
    channels: u16,
    pcm_i16_queue: Vec<i16>,
    base_pts_us: Option<u64>,
    encoded_sample_frames: u64,
    out_buf_size: u32,
}

unsafe impl Send for WindowsMfAacEncoder {}

impl Drop for WindowsMfAacEncoder {
    fn drop(&mut self) {
        self.mft = None;
        if let Some(act) = self.activate.take() {
            unsafe {
                let _ = act.ShutdownObject();
            }
        }
    }
}

impl WindowsMfAacEncoder {
    fn new(params: AudioEncoderStartParams) -> Result<Self, DomainError> {
        ensure_mf_started()?;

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
            let mut activated_pair: Option<(IMFActivate, IMFTransform)> = None;
            for i in 0..count as usize {
                let item = std::ptr::read(activates_ptr.add(i));
                if let Some(act) = item
                    && activated_pair.is_none()
                    && let Ok(mft) = act.ActivateObject::<IMFTransform>()
                {
                    activated_pair = Some((act, mft));
                }
            }
            CoTaskMemFree(Some(activates_ptr as *const std::ffi::c_void));

            let (activate, mft) = activated_pair.ok_or_else(|| {
                DomainError::UnsupportedHardware(
                    "Windows AAC MFT 활성화에 실패했습니다".to_string(),
                )
            })?;

            let configure_res: Result<u32, DomainError> = (|| {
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
                let _ =
                    in_type.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sample_rate * block_align);
                mft.SetInputType(0, &in_type, 0)
                    .map_err(|e| DomainError::Engine(format!("PCM 입력 타입 설정 실패: {e}")))?;

                let out_info_stream = mft.GetOutputStreamInfo(0).unwrap_or_default();
                let out_buf_size = out_info_stream.cbSize.max(4096);
                let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
                let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
                Ok(out_buf_size)
            })();

            let out_buf_size = match configure_res {
                Ok(sz) => sz,
                Err(err) => {
                    drop(mft);
                    let _ = activate.ShutdownObject();
                    return Err(err);
                }
            };

            Ok(Self {
                mft: Some(mft),
                activate: Some(activate),
                sample_rate,
                channels,
                pcm_i16_queue: Vec::with_capacity(4096 * channels as usize),
                base_pts_us: None,
                encoded_sample_frames: 0,
                out_buf_size,
            })
        }
    }

    fn drain_mft_outputs(&mut self, track_index: u8) -> Vec<EncodedAudioPacket> {
        let Some(mft) = self.mft.clone() else {
            return Vec::new();
        };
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
            let hr =
                unsafe { mft.ProcessOutput(0, std::slice::from_mut(&mut out_data), &mut status) };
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
        let Some(mft) = self.mft.clone() else {
            return Err(DomainError::Engine(
                "AAC 인코더 MFT가 이미 종료되었습니다".to_string(),
            ));
        };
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
                let _ = mft.ProcessInput(0, &sample, 0);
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
        ensure_thread_winrt_mta();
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
        ensure_thread_winrt_mta();
        let ch = self.channels as usize;
        if !self.pcm_i16_queue.is_empty() {
            let rem = self.pcm_i16_queue.len() % (1024 * ch);
            if rem > 0 {
                self.pcm_i16_queue
                    .resize(self.pcm_i16_queue.len() + (1024 * ch - rem), 0);
            }
        }
        let mut packets = self.feed_queued_chunks(track_index)?;
        if let Some(mft) = self.mft.as_ref() {
            unsafe {
                let _ = mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
            }
        }
        packets.extend(self.drain_mft_outputs(track_index));
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

    #[test]
    fn probe_capabilities_does_not_block_ole_initialize_on_caller_thread() {
        // Regression test for RPC_E_CHANGED_MODE (0x80010106) startup crash when GPUI calls
        // OleInitialize(STA) on the main thread after RecorderController::new() probes hardware.
        let handle = thread::spawn(|| {
            let adapter = WindowsPlatformAdapter::new();
            let caps = adapter.probe_capabilities();
            assert!(!caps.available_encoders.is_empty());
            unsafe {
                OleInitialize(None)
                    .expect("OleInitialize(STA) must succeed after probe_capabilities");
                OleUninitialize();
            }
        });
        handle.join().expect("COM apartment test thread panicked");
    }

    #[test]
    fn strips_windows_verbatim_path_prefixes() {
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\demo\Videos\clip.mp4")),
            r"C:\Users\demo\Videos\clip.mp4"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\clip.mp4")),
            r"\\server\share\clip.mp4"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"C:\Videos\SmoothCap")),
            r"C:\Videos\SmoothCap"
        );
    }

    #[test]
    fn classifies_mft_vendor_names_accurately() {
        assert_eq!(
            classify_mft_backend("NVIDIA H.264 Encoder MFT"),
            Some(EncoderBackendKind::NvidiaNvenc)
        );
        assert_eq!(
            classify_mft_backend("AMDh265Encoder"),
            Some(EncoderBackendKind::AmdAmf)
        );
        assert_eq!(
            classify_mft_backend("Intel® Quick Sync Video H.264 Encoder MFT"),
            Some(EncoderBackendKind::IntelQuickSync)
        );
        assert_eq!(classify_mft_backend("Microsoft HEVC DX12 Encoder"), None);
    }

    #[test]
    fn resolves_windows_multi_monitor_identifiers() {
        let monitors = vec![
            WindowsMonitorInfo {
                hmonitor: 101,
                device_name: r"\\.\DISPLAY1".to_string(),
                is_primary: true,
                left: 0,
                top: 0,
                width: 3840,
                height: 2160,
                refresh_hz: 120,
            },
            WindowsMonitorInfo {
                hmonitor: 202,
                device_name: r"\\.\DISPLAY2".to_string(),
                is_primary: false,
                left: 3840,
                top: 0,
                width: 2560,
                height: 1440,
                refresh_hz: 240,
            },
        ];

        assert_eq!(
            resolve_windows_monitor(&monitors, Some(r"win-display:\\.\DISPLAY2"))
                .map(|m| m.hmonitor),
            Some(202)
        );
        assert_eq!(
            resolve_windows_monitor(&monitors, Some("monitor-1")).map(|m| m.hmonitor),
            Some(202)
        );
        assert_eq!(
            resolve_windows_monitor(&monitors, Some("primary-monitor")).map(|m| m.hmonitor),
            Some(101)
        );
        assert_eq!(
            resolve_windows_monitor(&monitors, Some(r"win-display:\\.\DISPLAY9"))
                .map(|m| m.hmonitor),
            Some(101)
        );
    }

    #[test]
    fn blends_dxgi_color_and_monochrome_cursor_shapes() {
        // 2x1 BGRA surface initialized to (100, 100, 100, 255)
        let mut dst = vec![100u8, 100, 100, 255, 100, 100, 100, 255];
        // Color cursor: pixel 0 opaque blue (255,0,0,255), pixel 1 transparent (0,255,0,0)
        let color_shape = [255u8, 0, 0, 255, 0, 255, 0, 0];
        blend_dxgi_pointer_pixels(
            &mut dst,
            8,
            2,
            1,
            &color_shape,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32,
            8,
            1,
            0,
            0,
            false,
        );
        assert_eq!(&dst[0..4], &[255, 0, 0, 255]);
        assert_eq!(&dst[4..8], &[100, 100, 100, 255]);

        // Monochrome cursor: pixel 0 = white (AND=0, XOR=1), pixel 1 = invert (AND=1, XOR=1)
        let mut dst2 = vec![10u8, 20, 30, 255, 10, 20, 30, 255];
        let mono_shape = [0b0100_0000u8, 0b1100_0000u8];
        blend_dxgi_pointer_pixels(
            &mut dst2,
            8,
            2,
            1,
            &mono_shape,
            DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            1,
            1,
            0,
            0,
            false,
        );
        assert_eq!(&dst2[0..4], &[255, 255, 255, 255]);
        assert_eq!(&dst2[4..8], &[!10u8, !20u8, !30u8, 255]);
    }
}
