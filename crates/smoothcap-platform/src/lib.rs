pub mod hotkeys;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod linux;

use smoothcap_domain::PlatformAdapter;
use std::sync::Arc;

pub fn create_platform_adapter() -> Arc<dyn PlatformAdapter> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::MacOsPlatformAdapter::new())
    }
    #[cfg(windows)]
    {
        Arc::new(windows::WindowsPlatformAdapter::new())
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(linux::LinuxPlatformAdapter::new())
    }
}

pub fn set_process_app_icon(png_bytes: &[u8]) {
    #[cfg(target_os = "macos")]
    {
        macos::set_app_icon(png_bytes);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = png_bytes;
    }
}

#[cfg(unix)]
pub(crate) fn statvfs_free_bytes(path: &std::path::Path) -> u64 {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let probe = if path.exists() {
        path
    } else {
        path.parent().unwrap_or(std::path::Path::new("/"))
    };
    let Ok(cstr) = CString::new(probe.as_os_str().as_bytes()) else {
        return 0;
    };
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(cstr.as_ptr(), &mut stat) };
    if rc == 0 {
        (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64)
    } else {
        0
    }
}
