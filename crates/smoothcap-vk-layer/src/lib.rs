use smoothcap_domain::{
    DomainError, HOOK_IPC_MAGIC, HOOK_IPC_VERSION, HookFrameDescriptor, HookGraphicsApi,
};
use std::path::PathBuf;

pub const VK_LAYER_NAME: &str = "VK_LAYER_SMOOTHCAP_capture";
pub const VK_LAYER_ENABLE_ENV: &str = "SMOOTHCAP_VULKAN_CAPTURE";
pub const VK_LAYER_DISABLE_ENV: &str = "DISABLE_SMOOTHCAP_VULKAN_CAPTURE";

pub fn default_ipc_socket_path() -> PathBuf {
    #[cfg(unix)]
    let runtime_dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(xdg) => PathBuf::from(xdg),
        None => {
            use std::os::unix::fs::PermissionsExt;
            let uid = unsafe { libc::geteuid() };
            let priv_dir = std::env::temp_dir().join(format!("smoothcap-ipc-{uid}"));
            let _ = std::fs::create_dir_all(&priv_dir);
            let _ = std::fs::set_permissions(&priv_dir, std::fs::Permissions::from_mode(0o700));
            priv_dir
        }
    };
    #[cfg(not(unix))]
    let runtime_dir = std::env::temp_dir();
    runtime_dir.join("smoothcap-vk-capture.sock")
}

#[derive(Debug, Clone, Copy)]
pub struct VulkanFrameInput {
    pub pid: u32,
    pub width: u32,
    pub height: u32,
    pub vk_format: u32,
    pub stride: u32,
    pub drm_modifier: u64,
    pub pts_ns: u64,
    pub frame_seq: u64,
    pub dmabuf_fd: i32,
}

pub fn build_vulkan_frame_descriptor(
    input: VulkanFrameInput,
) -> Result<HookFrameDescriptor, DomainError> {
    let desc = HookFrameDescriptor {
        magic: HOOK_IPC_MAGIC,
        version: HOOK_IPC_VERSION,
        pid: input.pid,
        graphics_api: HookGraphicsApi::Vulkan as u32,
        width: input.width,
        height: input.height,
        format: input.vk_format,
        stride: input.stride,
        drm_modifier: input.drm_modifier,
        pts_ns: input.pts_ns,
        frame_seq: input.frame_seq,
        shared_handle: input.dmabuf_fd as u64,
    };
    desc.validate()?;
    Ok(desc)
}

#[cfg(unix)]
pub mod unix_ipc {
    use super::*;
    use std::ffi::c_void;
    use std::io;
    use std::mem;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::io::{AsRawFd, RawFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    pub struct VulkanDmaBufReceiver {
        listener: UnixListener,
        socket_path: PathBuf,
        active_client: Option<UnixStream>,
    }

    impl VulkanDmaBufReceiver {
        pub fn bind(socket_path: PathBuf) -> Result<Self, DomainError> {
            if socket_path.exists() {
                let _ = std::fs::remove_file(&socket_path);
            }
            if let Some(parent) = socket_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let listener = UnixListener::bind(&socket_path)
                .map_err(|e| DomainError::Engine(format!("Vulkan IPC 소켓 바인딩 실패: {e}")))?;
            std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| DomainError::Engine(format!("소켓 권한 설정 실패: {e}")))?;
            listener
                .set_nonblocking(true)
                .map_err(|e| DomainError::Engine(e.to_string()))?;
            Ok(Self {
                listener,
                socket_path,
                active_client: None,
            })
        }

        pub fn socket_path(&self) -> &Path {
            &self.socket_path
        }

        pub fn poll_frame(
            &mut self,
        ) -> Result<Option<(HookFrameDescriptor, Option<RawFd>)>, DomainError> {
            if self.active_client.is_none() {
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(true);
                        self.active_client = Some(stream);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                    Err(e) => return Err(DomainError::Engine(e.to_string())),
                }
            }

            let Some(stream) = self.active_client.as_ref() else {
                return Ok(None);
            };

            match recv_frame_with_fd(stream.as_raw_fd()) {
                Ok(Some(res)) => Ok(Some(res)),
                Ok(None) => Ok(None),
                Err(_) => {
                    self.active_client = None;
                    Ok(None)
                }
            }
        }
    }

    impl Drop for VulkanDmaBufReceiver {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    pub fn send_frame_with_fd(
        socket_path: &Path,
        desc: &HookFrameDescriptor,
        dmabuf_fd: Option<RawFd>,
    ) -> Result<(), DomainError> {
        let stream = UnixStream::connect(socket_path)
            .map_err(|e| DomainError::Engine(format!("Vulkan IPC 연결 실패: {e}")))?;
        let payload = desc.to_le_bytes();
        let mut iov = libc::iovec {
            iov_base: payload.as_ptr() as *mut c_void,
            iov_len: payload.len(),
        };

        let mut cmsg_space = [0u8; 64];
        let mut msg: libc::msghdr = unsafe { mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;

        if let Some(fd) = dmabuf_fd {
            unsafe {
                msg.msg_control = cmsg_space.as_mut_ptr() as *mut c_void;
                msg.msg_controllen = libc::CMSG_SPACE(mem::size_of::<RawFd>() as u32) as _;
                let cmsg = libc::CMSG_FIRSTHDR(&msg);
                if !cmsg.is_null() {
                    (*cmsg).cmsg_level = libc::SOL_SOCKET;
                    (*cmsg).cmsg_type = libc::SCM_RIGHTS;
                    (*cmsg).cmsg_len = libc::CMSG_LEN(mem::size_of::<RawFd>() as u32) as _;
                    std::ptr::copy_nonoverlapping(
                        &fd as *const RawFd as *const u8,
                        libc::CMSG_DATA(cmsg),
                        mem::size_of::<RawFd>(),
                    );
                }
            }
        }

        let sent = unsafe { libc::sendmsg(stream.as_raw_fd(), &msg, 0) };
        if sent < 0 {
            return Err(DomainError::Engine(io::Error::last_os_error().to_string()));
        }
        Ok(())
    }

    fn recv_frame_with_fd(
        sock_fd: RawFd,
    ) -> Result<Option<(HookFrameDescriptor, Option<RawFd>)>, io::Error> {
        let mut payload = [0u8; 64];
        let mut iov = libc::iovec {
            iov_base: payload.as_mut_ptr() as *mut c_void,
            iov_len: payload.len(),
        };
        let mut cmsg_space = [0u8; 64];
        let mut msg: libc::msghdr = unsafe { mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cmsg_space.as_mut_ptr() as *mut c_void;
        msg.msg_controllen = cmsg_space.len() as _;

        let n = unsafe { libc::recvmsg(sock_fd, &mut msg, 0) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock {
                return Ok(None);
            }
            return Err(err);
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof"));
        }
        if (n as usize) != payload.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "short frame"));
        }

        let mut received_fd = None;
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            if !cmsg.is_null()
                && (*cmsg).cmsg_level == libc::SOL_SOCKET
                && (*cmsg).cmsg_type == libc::SCM_RIGHTS
            {
                let mut fd: RawFd = -1;
                std::ptr::copy_nonoverlapping(
                    libc::CMSG_DATA(cmsg),
                    &mut fd as *mut RawFd as *mut u8,
                    mem::size_of::<RawFd>(),
                );
                if fd >= 0 {
                    received_fd = Some(fd);
                }
            }
        }

        let desc = HookFrameDescriptor::from_le_bytes(&payload)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad header"))?;
        Ok(Some((desc, received_fd)))
    }
}

#[cfg(target_os = "linux")]
mod vulkan_dispatch_layer {
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::atomic::{AtomicU64, Ordering};

    type PfnVoidFunction = Option<unsafe extern "system" fn()>;
    type PfnGetDeviceProcAddr =
        unsafe extern "system" fn(*mut c_void, *const c_char) -> PfnVoidFunction;
    type PfnGetInstanceProcAddr =
        unsafe extern "system" fn(*mut c_void, *const c_char) -> PfnVoidFunction;
    type PfnQueuePresentKhr = unsafe extern "system" fn(*mut c_void, *const c_void) -> i32;

    static PRESENT_SEQ: AtomicU64 = AtomicU64::new(0);

    #[repr(C)]
    pub struct VkNegotiateLayerInterface {
        pub s_type: i32,
        pub p_next: *mut c_void,
        pub loader_layer_interface_version: u32,
        pub pfn_get_instance_proc_addr: Option<PfnGetInstanceProcAddr>,
        pub pfn_get_device_proc_addr: Option<PfnGetDeviceProcAddr>,
        pub pfn_get_physical_device_proc_addr: Option<PfnVoidFunction>,
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn smoothcap_vk_queue_present_khr(
        _queue: *mut c_void,
        _present_info: *const c_void,
    ) -> i32 {
        let _seq = PRESENT_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        0
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn vkGetDeviceProcAddr(
        _device: *mut c_void,
        p_name: *const c_char,
    ) -> PfnVoidFunction {
        if p_name.is_null() {
            return None;
        }
        let name = unsafe { CStr::from_ptr(p_name) }.to_str().ok()?;
        match name {
            "vkGetDeviceProcAddr" => Some(unsafe {
                std::mem::transmute::<PfnGetDeviceProcAddr, unsafe extern "system" fn()>(
                    vkGetDeviceProcAddr,
                )
            }),
            "vkQueuePresentKHR" => Some(unsafe {
                std::mem::transmute::<PfnQueuePresentKhr, unsafe extern "system" fn()>(
                    smoothcap_vk_queue_present_khr,
                )
            }),
            _ => None,
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn vkGetInstanceProcAddr(
        _instance: *mut c_void,
        p_name: *const c_char,
    ) -> PfnVoidFunction {
        if p_name.is_null() {
            return None;
        }
        let name = unsafe { CStr::from_ptr(p_name) }.to_str().ok()?;
        match name {
            "vkGetInstanceProcAddr" => Some(unsafe {
                std::mem::transmute::<PfnGetInstanceProcAddr, unsafe extern "system" fn()>(
                    vkGetInstanceProcAddr,
                )
            }),
            "vkGetDeviceProcAddr" => Some(unsafe {
                std::mem::transmute::<PfnGetDeviceProcAddr, unsafe extern "system" fn()>(
                    vkGetDeviceProcAddr,
                )
            }),
            _ => None,
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn vkNegotiateLoaderLayerInterfaceVersion(
        p_version_struct: *mut VkNegotiateLayerInterface,
    ) -> i32 {
        if p_version_struct.is_null() {
            return -1;
        }
        unsafe {
            if (*p_version_struct).loader_layer_interface_version >= 2 {
                (*p_version_struct).loader_layer_interface_version = 2;
                (*p_version_struct).pfn_get_instance_proc_addr = Some(vkGetInstanceProcAddr);
                (*p_version_struct).pfn_get_device_proc_addr = Some(vkGetDeviceProcAddr);
                (*p_version_struct).pfn_get_physical_device_proc_addr = None;
            }
        }
        0
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::unix_ipc::*;
    use super::*;

    #[test]
    fn transfers_vulkan_frame_descriptor_over_0600_unix_socket() {
        let sock =
            std::env::temp_dir().join(format!("smoothcap_vk_test_{}.sock", std::process::id()));
        let mut rx = VulkanDmaBufReceiver::bind(sock.clone()).unwrap();
        let desc = build_vulkan_frame_descriptor(VulkanFrameInput {
            pid: 9001,
            width: 2560,
            height: 1440,
            vk_format: 44,
            stride: 10240,
            drm_modifier: 0x0100_0000_0000_0001,
            pts_ns: 16_666_666,
            frame_seq: 7,
            dmabuf_fd: 3,
        })
        .unwrap();
        send_frame_with_fd(&sock, &desc, None).unwrap();
        let received = rx.poll_frame().unwrap().unwrap();
        assert_eq!(received.0, desc);
    }
}
