use crate::{SharedHookRingBuffer, shared_memory_name, validate_target_process_for_hook};
use smoothcap_domain::{DomainError, HookFrameDescriptor};

pub struct HookIpcConsumer {
    pid: u32,
    last_seq: u64,
    #[cfg(windows)]
    mapping_handle: windows::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    ring_ptr: *const SharedHookRingBuffer,
}

unsafe impl Send for HookIpcConsumer {}

impl HookIpcConsumer {
    #[cfg(windows)]
    pub fn attach(
        pid: u32,
        allow_low_level_hook: bool,
        loaded_modules: &[String],
    ) -> Result<Self, DomainError> {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Memory::{FILE_MAP_READ, MapViewOfFile, OpenFileMappingW};
        use windows::core::PCWSTR;

        validate_target_process_for_hook(allow_low_level_hook, loaded_modules)?;

        let name: Vec<u16> = shared_memory_name(pid)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let mapping_handle = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name.as_ptr()))
                .map_err(|e| DomainError::Engine(format!("후킹 공유 메모리 연결 실패: {e}")))?;
            let view = MapViewOfFile(
                mapping_handle,
                FILE_MAP_READ,
                0,
                0,
                std::mem::size_of::<SharedHookRingBuffer>(),
            );
            if view.Value.is_null() {
                let _ = CloseHandle(mapping_handle);
                return Err(DomainError::Engine(
                    "후킹 공유 메모리 매핑 실패".to_string(),
                ));
            }
            Ok(Self {
                pid,
                last_seq: 0,
                mapping_handle,
                ring_ptr: view.Value as *const SharedHookRingBuffer,
            })
        }
    }

    #[cfg(not(windows))]
    pub fn attach(
        pid: u32,
        allow_low_level_hook: bool,
        loaded_modules: &[String],
    ) -> Result<Self, DomainError> {
        validate_target_process_for_hook(allow_low_level_hook, loaded_modules)?;
        let _ = (
            pid,
            shared_memory_name(pid),
            std::mem::size_of::<SharedHookRingBuffer>(),
        );
        Err(DomainError::UnsupportedHardware(
            "Windows DX11/DX12 후킹 모듈은 Windows 환경에서만 동작합니다".to_string(),
        ))
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn poll_frame(&mut self) -> Option<HookFrameDescriptor> {
        #[cfg(windows)]
        {
            if self.ring_ptr.is_null() {
                return None;
            }
            let write_idx = unsafe { std::ptr::read_volatile(&(*self.ring_ptr).write_index) };
            std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
            if write_idx == 0 {
                return None;
            }
            let slot = ((write_idx - 1) as usize) % smoothcap_domain::HOOK_RING_SLOTS;
            let frame = unsafe { std::ptr::read_volatile(&(*self.ring_ptr).slots[slot]) };
            frame.validate().ok()?;
            if frame.frame_seq > self.last_seq {
                self.last_seq = frame.frame_seq;
                return Some(frame);
            }
            None
        }
        #[cfg(not(windows))]
        {
            let _ = self.last_seq;
            None
        }
    }
}

#[cfg(windows)]
impl Drop for HookIpcConsumer {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
        unsafe {
            if !self.ring_ptr.is_null() {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.ring_ptr as *mut std::ffi::c_void,
                });
            }
            let _ = CloseHandle(self.mapping_handle);
        }
    }
}
