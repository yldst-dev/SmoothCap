pub mod bitstream;
pub mod hotkeys;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod linux;

use crossbeam_channel::Receiver;
use smoothcap_domain::{PlatformAdapter, TrayCommand, TrayStatus};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Default)]
struct EmbeddedRuntimePayloads {
    win_hook_dll: Option<&'static [u8]>,
    linux_vk_layer_so: Option<&'static [u8]>,
    linux_vk_layer_json: Option<&'static [u8]>,
}

static EMBEDDED_PAYLOADS: OnceLock<EmbeddedRuntimePayloads> = OnceLock::new();

pub fn register_embedded_runtime_payloads(
    win_hook_dll: Option<&'static [u8]>,
    linux_vk_layer_so: Option<&'static [u8]>,
    linux_vk_layer_json: Option<&'static [u8]>,
) {
    let _ = EMBEDDED_PAYLOADS.set(EmbeddedRuntimePayloads {
        win_hook_dll,
        linux_vk_layer_so,
        linux_vk_layer_json,
    });
}

/// Extracts an embedded optional runtime file into the user's local SmoothCap runtime directory
/// only if it does not already exist with matching size.
pub(crate) fn materialize_runtime_file(filename: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() {
        return None;
    }
    let base_dir = dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("SmoothCap")
        .join("runtime");
    std::fs::create_dir_all(&base_dir).ok()?;
    let target = base_dir.join(filename);
    let already_matches = std::fs::metadata(&target)
        .map(|m| m.len() == bytes.len() as u64)
        .unwrap_or(false);
    if !already_matches {
        write_atomic_file(&target, bytes).ok()?;
    }
    Some(target)
}

fn write_atomic_file(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = target.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, target) {
        Ok(()) => Ok(()),
        Err(_) => {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(target, bytes)
        }
    }
}

pub fn ensure_windows_hook_dll_available() -> Option<PathBuf> {
    let payloads = EMBEDDED_PAYLOADS.get()?;
    let bytes = payloads.win_hook_dll?;
    materialize_runtime_file("smoothcap_hook_win.dll", bytes)
}

pub fn ensure_linux_vk_layer_available() -> Option<PathBuf> {
    let payloads = EMBEDDED_PAYLOADS.get()?;
    let so_bytes = payloads.linux_vk_layer_so?;
    let so_path = materialize_runtime_file("libsmoothcap_vk_layer.so", so_bytes)?;
    if let Some(json_bytes) = payloads.linux_vk_layer_json
        && let Ok(template) = std::str::from_utf8(json_bytes)
    {
        let rewritten = template.replace(
            "\"libsmoothcap_vk_layer.so\"",
            &format!("\"{}\"", so_path.to_string_lossy()),
        );
        let _ = materialize_runtime_file("VK_LAYER_SMOOTHCAP_capture.json", rewritten.as_bytes());
    }
    Some(so_path)
}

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
    #[cfg(windows)]
    {
        let _ = png_bytes;
        windows::init_app_identity();
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = png_bytes;
    }
}

pub fn apply_window_icon(raw_window_handle: isize, ico_bytes: &[u8]) {
    #[cfg(windows)]
    {
        windows::register_and_apply_window_icon(raw_window_handle, ico_bytes);
    }
    #[cfg(not(windows))]
    {
        let _ = (raw_window_handle, ico_bytes);
    }
}

pub struct StatusBarService {
    rx: Option<Receiver<TrayCommand>>,
}

impl StatusBarService {
    pub fn install(icon_png_bytes: &[u8]) -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                rx: macos::install_status_bar(icon_png_bytes),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = icon_png_bytes;
            Self { rx: None }
        }
    }

    pub fn poll_commands(&self) -> Vec<TrayCommand> {
        let mut out = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(cmd) = rx.try_recv() {
                out.push(cmd);
            }
        }
        out
    }

    pub fn update(&self, status: &TrayStatus) {
        #[cfg(target_os = "macos")]
        {
            macos::update_status_bar(status);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = status;
        }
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
