#[cfg(unix)]
use crossbeam_channel::Sender;
use crossbeam_channel::{Receiver, unbounded};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use smoothcap_domain::{HotkeyBindings, HotkeyCommand};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct HotkeyService {
    _manager: Option<GlobalHotKeyManager>,
    running: Arc<AtomicBool>,
    rx: Receiver<HotkeyCommand>,
    worker: Option<JoinHandle<()>>,
    #[cfg(unix)]
    ipc_worker: Option<JoinHandle<()>>,
}

impl HotkeyService {
    pub fn start(bindings: &HotkeyBindings) -> Self {
        let (tx, rx) = unbounded();
        let running = Arc::new(AtomicBool::new(true));

        let is_wayland = cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();

        let (manager, record_id, replay_id, shot_id) = if is_wayland {
            (None, None, None, None)
        } else {
            register_desktop_hotkeys(bindings)
        };

        let run_flag = Arc::clone(&running);
        let tx_clone = tx.clone();
        let worker = Some(thread::spawn(move || {
            let receiver = GlobalHotKeyEvent::receiver();
            while run_flag.load(Ordering::Relaxed) {
                if let Ok(event) = receiver.recv_timeout(Duration::from_millis(50))
                    && event.state == HotKeyState::Pressed
                {
                    if Some(event.id) == record_id {
                        let _ = tx_clone.send(HotkeyCommand::ToggleRecord);
                    } else if Some(event.id) == replay_id {
                        let _ = tx_clone.send(HotkeyCommand::SaveReplay);
                    } else if Some(event.id) == shot_id {
                        let _ = tx_clone.send(HotkeyCommand::TakeScreenshot);
                    }
                }
            }
        }));

        #[cfg(unix)]
        let ipc_worker = Some(spawn_unix_control_socket(Arc::clone(&running), tx));

        Self {
            _manager: manager,
            running,
            rx,
            worker,
            #[cfg(unix)]
            ipc_worker,
        }
    }

    pub fn poll_commands(&self) -> Vec<HotkeyCommand> {
        let mut cmds = Vec::new();
        while let Ok(c) = self.rx.try_recv() {
            cmds.push(c);
        }
        cmds
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        #[cfg(unix)]
        if let Some(h) = self.ipc_worker.take() {
            let _ = h.join();
        }
    }
}

fn register_desktop_hotkeys(
    bindings: &HotkeyBindings,
) -> (
    Option<GlobalHotKeyManager>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
) {
    let Ok(manager) = GlobalHotKeyManager::new() else {
        return (None, None, None, None);
    };
    let rec = parse_hotkey(&bindings.toggle_record)
        .and_then(|hk| manager.register(hk).ok().map(|_| hk.id()));
    let rep = parse_hotkey(&bindings.save_replay)
        .and_then(|hk| manager.register(hk).ok().map(|_| hk.id()));
    let shot = parse_hotkey(&bindings.screenshot)
        .and_then(|hk| manager.register(hk).ok().map(|_| hk.id()));
    (Some(manager), rec, rep, shot)
}

pub fn parse_hotkey(spec: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut key_code = None;
    for raw in spec.split('+') {
        let token = raw.trim().to_ascii_uppercase();
        match token.as_str() {
            "ALT" | "OPTION" | "OPT" => mods |= Modifiers::ALT,
            "CTRL" | "CONTROL" => mods |= Modifiers::CONTROL,
            "SHIFT" => mods |= Modifiers::SHIFT,
            "CMD" | "SUPER" | "META" | "WIN" => mods |= Modifiers::META,
            "F1" => key_code = Some(Code::F1),
            "F2" => key_code = Some(Code::F2),
            "F3" => key_code = Some(Code::F3),
            "F4" => key_code = Some(Code::F4),
            "F5" => key_code = Some(Code::F5),
            "F6" => key_code = Some(Code::F6),
            "F7" => key_code = Some(Code::F7),
            "F8" => key_code = Some(Code::F8),
            "F9" => key_code = Some(Code::F9),
            "F10" => key_code = Some(Code::F10),
            "F11" => key_code = Some(Code::F11),
            "F12" => key_code = Some(Code::F12),
            "R" => key_code = Some(Code::KeyR),
            "S" => key_code = Some(Code::KeyS),
            "P" => key_code = Some(Code::KeyP),
            _ => {}
        }
    }
    let code = key_code?;
    let mods_opt = if mods.is_empty() { None } else { Some(mods) };
    Some(HotKey::new(mods_opt, code))
}

#[cfg(unix)]
fn spawn_unix_control_socket(
    running: Arc<AtomicBool>,
    tx: Sender<HotkeyCommand>,
) -> JoinHandle<()> {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    thread::spawn(move || {
        let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(xdg) => PathBuf::from(xdg),
            None => {
                let uid = unsafe { libc::geteuid() };
                let priv_dir = std::env::temp_dir().join(format!("smoothcap-ipc-{uid}"));
                let _ = std::fs::create_dir_all(&priv_dir);
                let _ = std::fs::set_permissions(&priv_dir, std::fs::Permissions::from_mode(0o700));
                priv_dir
            }
        };
        let sock_path = dir.join("smoothcap-ctl.sock");
        if sock_path.exists() {
            let _ = std::fs::remove_file(&sock_path);
        }
        let Ok(listener) = UnixListener::bind(&sock_path) else {
            return;
        };
        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        let _ = listener.set_nonblocking(true);

        while running.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = stream.read(&mut buf) {
                        let cmd = std::str::from_utf8(&buf[..n]).unwrap_or("").trim();
                        match cmd {
                            "toggle" | "record" => {
                                let _ = tx.send(HotkeyCommand::ToggleRecord);
                            }
                            "replay" => {
                                let _ = tx.send(HotkeyCommand::SaveReplay);
                            }
                            "shot" | "screenshot" => {
                                let _ = tx.send(HotkeyCommand::TakeScreenshot);
                            }
                            _ => {}
                        }
                    }
                }
                Err(_) => thread::sleep(Duration::from_millis(80)),
            }
        }
        let _ = std::fs::remove_file(&sock_path);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_smoothcap_hotkeys() {
        assert!(parse_hotkey("Alt + F9").is_some());
        assert!(parse_hotkey("Alt + F10").is_some());
        assert!(parse_hotkey("Alt + F1").is_some());
        assert!(parse_hotkey("Cmd + Shift + R").is_some());
    }
}
