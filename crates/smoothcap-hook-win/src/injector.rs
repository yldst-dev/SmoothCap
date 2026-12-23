use crate::{SharedHookRingBuffer, shared_memory_name, validate_target_process_for_hook};
use smoothcap_domain::{DomainError, HookFrameDescriptor};
use std::path::Path;

#[cfg(windows)]
pub fn inject_hook_dll(
    pid: u32,
    dll_path: &Path,
    allow_low_level_hook: bool,
    loaded_modules: &[String],
) -> Result<(), DomainError> {
    use std::ffi::c_void;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Memory::{
        FILE_MAP_READ, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, OpenFileMappingW, PAGE_READWRITE,
        VirtualAllocEx, VirtualFreeEx,
    };
    use windows::Win32::System::Threading::{
        CreateRemoteThread, IsWow64Process, OpenProcess, PROCESS_CREATE_THREAD,
        PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
        WaitForSingleObject,
    };
    use windows::core::{BOOL, PCSTR, PCWSTR, s, w};

    validate_target_process_for_hook(allow_low_level_hook, loaded_modules)?;

    if pid == 0 || pid == std::process::id() {
        return Err(DomainError::Engine(
            "자기 자신 또는 잘못된 PID에는 후킹 DLL을 주입할 수 없습니다".to_string(),
        ));
    }
    if !dll_path.is_file() {
        return Err(DomainError::Engine(format!(
            "후킹 DLL 파일을 찾을 수 없습니다: {}",
            dll_path.display()
        )));
    }

    let shm_wide: Vec<u16> = shared_memory_name(pid)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    if let Ok(existing) =
        unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(shm_wide.as_ptr())) }
    {
        unsafe {
            let _ = CloseHandle(existing);
        }
        return Ok(());
    }

    let path_str = dll_path.to_string_lossy();
    let clean_path = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);
    let dll_wide: Vec<u16> = clean_path
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let byte_len = dll_wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let proc_handle = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            false,
            pid,
        )
        .map_err(|e| DomainError::Engine(format!("대상 프로세스 열기 실패 (PID {pid}): {e}")))?;

        let mut is_wow64 = BOOL(0);
        if IsWow64Process(proc_handle, &mut is_wow64).is_ok() && is_wow64.as_bool() {
            let _ = CloseHandle(proc_handle);
            return Err(DomainError::UnsupportedHardware(
                "32비트(WOW64) 프로세스에는 64비트 후킹 DLL을 주입할 수 없습니다".to_string(),
            ));
        }

        let remote_mem = VirtualAllocEx(
            proc_handle,
            None,
            byte_len,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote_mem.is_null() {
            let _ = CloseHandle(proc_handle);
            return Err(DomainError::Engine(
                "원격 프로세스 메모리 할당에 실패했습니다".to_string(),
            ));
        }

        let write_ok = WriteProcessMemory(
            proc_handle,
            remote_mem,
            dll_wide.as_ptr() as *const c_void,
            byte_len,
            None,
        );
        if let Err(e) = write_ok {
            let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
            let _ = CloseHandle(proc_handle);
            return Err(DomainError::Engine(format!("원격 메모리 쓰기 실패: {e}")));
        }

        let kernel32 = GetModuleHandleW(w!("kernel32.dll")).map_err(|e| {
            let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
            let _ = CloseHandle(proc_handle);
            DomainError::Engine(format!("kernel32.dll 핸들 조회 실패: {e}"))
        })?;
        let load_lib = GetProcAddress(kernel32, PCSTR(s!("LoadLibraryW").as_ptr()));
        let Some(load_lib_fn) = load_lib else {
            let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
            let _ = CloseHandle(proc_handle);
            return Err(DomainError::Engine(
                "LoadLibraryW 심볼 조회에 실패했습니다".to_string(),
            ));
        };
        let start_routine: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(load_lib_fn);

        let remote_thread = CreateRemoteThread(
            proc_handle,
            None,
            0,
            Some(start_routine),
            Some(remote_mem),
            0,
            None,
        );
        match remote_thread {
            Ok(th) => {
                let _ = WaitForSingleObject(th, 2000);
                let _ = CloseHandle(th);
            }
            Err(e) => {
                let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
                let _ = CloseHandle(proc_handle);
                return Err(DomainError::Engine(format!("원격 스레드 생성 실패: {e}")));
            }
        }

        let _ = VirtualFreeEx(proc_handle, remote_mem, 0, MEM_RELEASE);
        let _ = CloseHandle(proc_handle);
    }

    let deadline = Instant::now() + Duration::from_millis(600);
    while Instant::now() < deadline {
        if let Ok(h) =
            unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(shm_wide.as_ptr())) }
        {
            unsafe {
                let _ = CloseHandle(h);
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    Err(DomainError::Engine(
        "후킹 DLL 주입 후 공유 메모리 초기화를 확인하지 못했습니다".to_string(),
    ))
}

#[cfg(not(windows))]
pub fn inject_hook_dll(
    pid: u32,
    dll_path: &Path,
    allow_low_level_hook: bool,
    loaded_modules: &[String],
) -> Result<(), DomainError> {
    validate_target_process_for_hook(allow_low_level_hook, loaded_modules)?;
    let _ = (pid, dll_path);
    Err(DomainError::UnsupportedHardware(
        "Windows DX11/DX12 후킹 모듈은 Windows 환경에서만 동작합니다".to_string(),
    ))
}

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
