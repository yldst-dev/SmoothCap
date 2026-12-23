pub mod injector;

use smoothcap_domain::{
    DomainError, HOOK_IPC_MAGIC, HOOK_IPC_VERSION, HOOK_RING_SLOTS, HookFrameDescriptor,
    HookGraphicsApi, ensure_hook_injection_safe,
};
use std::sync::atomic::{AtomicU64, Ordering};

pub const SHARED_MEM_PREFIX: &str = "Local\\SmoothCapHookRing_";
pub const FRAME_EVENT_PREFIX: &str = "Local\\SmoothCapHookEvent_";

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SharedHookRingBuffer {
    pub magic: u32,
    pub version: u32,
    pub write_index: u64,
    pub active_pid: u32,
    pub graphics_api: u32,
    pub slots: [HookFrameDescriptor; HOOK_RING_SLOTS],
}

impl SharedHookRingBuffer {
    pub fn empty(pid: u32, api: HookGraphicsApi) -> Self {
        let blank = HookFrameDescriptor {
            magic: HOOK_IPC_MAGIC,
            version: HOOK_IPC_VERSION,
            pid,
            graphics_api: api as u32,
            width: 0,
            height: 0,
            format: 0,
            stride: 0,
            drm_modifier: 0,
            pts_ns: 0,
            frame_seq: 0,
            shared_handle: 0,
        };
        Self {
            magic: HOOK_IPC_MAGIC,
            version: HOOK_IPC_VERSION,
            write_index: 0,
            active_pid: pid,
            graphics_api: api as u32,
            slots: [blank; HOOK_RING_SLOTS],
        }
    }

    pub fn publish_frame(&mut self, desc: HookFrameDescriptor) -> Result<usize, DomainError> {
        desc.validate()?;
        let slot = (self.write_index as usize) % HOOK_RING_SLOTS;
        self.slots[slot] = desc;
        std::sync::atomic::fence(Ordering::Release);
        let next_idx = self.write_index.wrapping_add(1);
        unsafe {
            std::ptr::write_volatile(&mut self.write_index, next_idx);
        }
        Ok(slot)
    }

    pub fn latest_frame(&self) -> Option<HookFrameDescriptor> {
        if self.write_index == 0 {
            return None;
        }
        let slot = ((self.write_index - 1) as usize) % HOOK_RING_SLOTS;
        let desc = self.slots[slot];
        desc.validate().ok()?;
        Some(desc)
    }
}

pub fn shared_memory_name(pid: u32) -> String {
    format!("{SHARED_MEM_PREFIX}{pid}")
}

pub fn frame_event_name(pid: u32) -> String {
    format!("{FRAME_EVENT_PREFIX}{pid}")
}

pub fn validate_target_process_for_hook(
    allow_low_level_hook: bool,
    loaded_modules: &[String],
) -> Result<(), DomainError> {
    ensure_hook_injection_safe(allow_low_level_hook, loaded_modules)
}

static HOOK_FRAME_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn next_hook_sequence() -> u64 {
    HOOK_FRAME_SEQ.fetch_add(1, Ordering::Relaxed) + 1
}

#[cfg(windows)]
pub use win_hook_runtime::probe_dxgi_vtable_present_address;

#[cfg(windows)]
mod win_hook_runtime {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::Mutex;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_RESOURCE_MISC_SHARED,
        D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice,
        ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{
        DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD, IDXGIResource, IDXGISwapChain,
    };
    use windows::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
    use windows::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
    };
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::core::{HRESULT, Interface, PCWSTR};

    type PresentFn = unsafe extern "system" fn(*mut c_void, u32, DXGI_PRESENT) -> HRESULT;

    struct ActiveHookState {
        original_present: Option<PresentFn>,
        shared_textures: Vec<ID3D11Texture2D>,
        shared_handles: Vec<u64>,
        ring_ptr: *mut SharedHookRingBuffer,
        mapping_handle: HANDLE,
        qpc_freq: i64,
    }

    unsafe impl Send for ActiveHookState {}

    static STATE: Mutex<Option<ActiveHookState>> = Mutex::new(None);

    fn monotonic_ns(freq: i64) -> u64 {
        let mut counter = 0i64;
        unsafe {
            let _ = QueryPerformanceCounter(&mut counter);
        }
        if freq <= 0 {
            return 0;
        }
        ((counter as u128 * 1_000_000_000u128) / freq as u128) as u64
    }

    fn ensure_shared_ring(pid: u32) -> Option<(HANDLE, *mut SharedHookRingBuffer)> {
        let name: Vec<u16> = shared_memory_name(pid)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let handle = CreateFileMappingW(
                HANDLE::default(),
                None,
                PAGE_READWRITE,
                0,
                std::mem::size_of::<SharedHookRingBuffer>() as u32,
                PCWSTR(name.as_ptr()),
            )
            .ok()?;
            let view = MapViewOfFile(
                handle,
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                std::mem::size_of::<SharedHookRingBuffer>(),
            );
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return None;
            }
            let ptr = view.Value as *mut SharedHookRingBuffer;
            ptr::write(
                ptr,
                SharedHookRingBuffer::empty(pid, HookGraphicsApi::Direct3D11),
            );
            Some((handle, ptr))
        }
    }

    fn ensure_shared_slot_textures(
        state: &mut ActiveHookState,
        device: &ID3D11Device,
        width: u32,
        height: u32,
    ) {
        if state.shared_textures.len() == HOOK_RING_SLOTS {
            return;
        }
        state.shared_textures.clear();
        state.shared_handles.clear();
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        for _ in 0..HOOK_RING_SLOTS {
            let mut tex: Option<ID3D11Texture2D> = None;
            if unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.is_ok() {
                if let Some(t) = tex {
                    if let Ok(res) = t.cast::<IDXGIResource>() {
                        if let Ok(handle) = unsafe { res.GetSharedHandle() } {
                            state.shared_handles.push(handle.0 as u64);
                            state.shared_textures.push(t);
                        }
                    }
                }
            }
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn smoothcap_dxgi_present_hook(
        swap_chain_raw: *mut c_void,
        sync_interval: u32,
        flags: DXGI_PRESENT,
    ) -> HRESULT {
        if let Ok(mut guard) = STATE.lock() {
            if let Some(state) = guard.as_mut() {
                if let Some(swap_chain) =
                    unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain_raw) }
                {
                    if let Ok(back_buffer) = unsafe { swap_chain.GetBuffer::<ID3D11Texture2D>(0) } {
                        let mut bb_desc = D3D11_TEXTURE2D_DESC::default();
                        unsafe { back_buffer.GetDesc(&mut bb_desc) };
                        if let Ok(device) = unsafe { swap_chain.GetDevice::<ID3D11Device>() } {
                            ensure_shared_slot_textures(
                                state,
                                &device,
                                bb_desc.Width,
                                bb_desc.Height,
                            );
                            if let Ok(ctx) = unsafe { device.GetImmediateContext() } {
                                if !state.shared_textures.is_empty() && !state.ring_ptr.is_null() {
                                    let seq = next_hook_sequence();
                                    let slot = (seq as usize) % state.shared_textures.len();
                                    unsafe {
                                        ctx.CopyResource(
                                            &state.shared_textures[slot],
                                            &back_buffer,
                                        );
                                        let desc = HookFrameDescriptor {
                                            magic: HOOK_IPC_MAGIC,
                                            version: HOOK_IPC_VERSION,
                                            pid: GetCurrentProcessId(),
                                            graphics_api: HookGraphicsApi::Direct3D11 as u32,
                                            width: bb_desc.Width,
                                            height: bb_desc.Height,
                                            format: bb_desc.Format.0 as u32,
                                            stride: bb_desc.Width * 4,
                                            drm_modifier: 0,
                                            pts_ns: monotonic_ns(state.qpc_freq),
                                            frame_seq: seq,
                                            shared_handle: state.shared_handles[slot],
                                        };
                                        let _ = (*state.ring_ptr).publish_frame(desc);
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(orig) = state.original_present {
                    return unsafe { orig(swap_chain_raw, sync_interval, flags) };
                }
            }
        }
        HRESULT(0)
    }

    pub fn probe_dxgi_vtable_present_address() -> Option<usize> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let hr = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        let _ = DXGI_SWAP_CHAIN_DESC {
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            ..Default::default()
        };
        if hr.is_ok() && device.is_some() {
            Some(smoothcap_dxgi_present_hook as *const () as usize)
        } else {
            None
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllMain(
        module: HMODULE,
        call_reason: u32,
        _reserved: *mut c_void,
    ) -> i32 {
        const DLL_PROCESS_ATTACH: u32 = 1;
        const DLL_PROCESS_DETACH: u32 = 0;

        match call_reason {
            DLL_PROCESS_ATTACH => {
                unsafe {
                    let _ = DisableThreadLibraryCalls(module);
                }
                let pid = unsafe { GetCurrentProcessId() };
                let mut freq = 0i64;
                unsafe {
                    let _ = QueryPerformanceFrequency(&mut freq);
                }
                if let Some((mapping_handle, ring_ptr)) = ensure_shared_ring(pid) {
                    if let Ok(mut guard) = STATE.lock() {
                        *guard = Some(ActiveHookState {
                            original_present: None,
                            shared_textures: Vec::new(),
                            shared_handles: Vec::new(),
                            ring_ptr,
                            mapping_handle,
                            qpc_freq: freq,
                        });
                    }
                }
            }
            DLL_PROCESS_DETACH => {
                if let Ok(mut guard) = STATE.lock() {
                    if let Some(state) = guard.take() {
                        unsafe {
                            if !state.ring_ptr.is_null() {
                                let _ = UnmapViewOfFile(
                                    windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS {
                                        Value: state.ring_ptr as *mut c_void,
                                    },
                                );
                            }
                            let _ = CloseHandle(state.mapping_handle);
                        }
                    }
                }
            }
            _ => {}
        }
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_publishes_and_reads_latest_slot() {
        let mut ring = SharedHookRingBuffer::empty(777, HookGraphicsApi::Direct3D12);
        assert!(ring.latest_frame().is_none());
        let frame = HookFrameDescriptor {
            magic: HOOK_IPC_MAGIC,
            version: HOOK_IPC_VERSION,
            pid: 777,
            graphics_api: HookGraphicsApi::Direct3D12 as u32,
            width: 2560,
            height: 1440,
            format: 87,
            stride: 10240,
            drm_modifier: 0,
            pts_ns: 4_166_666,
            frame_seq: 1,
            shared_handle: 0x1234,
        };
        let slot = ring.publish_frame(frame).unwrap();
        assert_eq!(slot, 0);
        assert_eq!(ring.latest_frame(), Some(frame));
    }

    #[test]
    fn enforces_anticheat_guard_before_hook() {
        let safe = vec!["d3d12.dll".to_string(), "dxgi.dll".to_string()];
        assert!(validate_target_process_for_hook(true, &safe).is_ok());

        let guarded = vec!["d3d12.dll".to_string(), "vgk.sys".to_string()];
        assert!(validate_target_process_for_hook(true, &guarded).is_err());
    }
}
