use crate::error::DomainError;

pub const HOOK_IPC_MAGIC: u32 = 0x534D_4350;
pub const HOOK_IPC_VERSION: u32 = 1;
pub const HOOK_RING_SLOTS: usize = 4;

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookGraphicsApi {
    Unknown = 0,
    Direct3D11 = 1,
    Direct3D12 = 2,
    Vulkan = 3,
    OpenGl = 4,
}

impl HookGraphicsApi {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Direct3D11,
            2 => Self::Direct3D12,
            3 => Self::Vulkan,
            4 => Self::OpenGl,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Direct3D11 => "DirectX 11",
            Self::Direct3D12 => "DirectX 12",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL",
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookFrameDescriptor {
    pub magic: u32,
    pub version: u32,
    pub pid: u32,
    pub graphics_api: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub stride: u32,
    pub drm_modifier: u64,
    pub pts_ns: u64,
    pub frame_seq: u64,
    pub shared_handle: u64,
}

impl HookFrameDescriptor {
    pub const WIRE_SIZE: usize = std::mem::size_of::<Self>();

    pub fn validate(&self) -> Result<(), DomainError> {
        if self.magic != HOOK_IPC_MAGIC || self.version != HOOK_IPC_VERSION {
            return Err(DomainError::Engine(
                "잘못된 후킹 IPC 프레임 헤더입니다".to_string(),
            ));
        }
        if !(64..=16384).contains(&self.width) || !(64..=16384).contains(&self.height) {
            return Err(DomainError::InvalidResolution(self.width, self.height));
        }
        Ok(())
    }

    pub fn to_le_bytes(&self) -> [u8; 64] {
        let mut buf = [0u8; 64];
        buf[0..4].copy_from_slice(&self.magic.to_le_bytes());
        buf[4..8].copy_from_slice(&self.version.to_le_bytes());
        buf[8..12].copy_from_slice(&self.pid.to_le_bytes());
        buf[12..16].copy_from_slice(&self.graphics_api.to_le_bytes());
        buf[16..20].copy_from_slice(&self.width.to_le_bytes());
        buf[20..24].copy_from_slice(&self.height.to_le_bytes());
        buf[24..28].copy_from_slice(&self.format.to_le_bytes());
        buf[28..32].copy_from_slice(&self.stride.to_le_bytes());
        buf[32..40].copy_from_slice(&self.drm_modifier.to_le_bytes());
        buf[40..48].copy_from_slice(&self.pts_ns.to_le_bytes());
        buf[48..56].copy_from_slice(&self.frame_seq.to_le_bytes());
        buf[56..64].copy_from_slice(&self.shared_handle.to_le_bytes());
        buf
    }

    pub fn from_le_bytes(buf: &[u8; 64]) -> Result<Self, DomainError> {
        let desc = Self {
            magic: u32::from_le_bytes(buf[0..4].try_into().unwrap()),
            version: u32::from_le_bytes(buf[4..8].try_into().unwrap()),
            pid: u32::from_le_bytes(buf[8..12].try_into().unwrap()),
            graphics_api: u32::from_le_bytes(buf[12..16].try_into().unwrap()),
            width: u32::from_le_bytes(buf[16..20].try_into().unwrap()),
            height: u32::from_le_bytes(buf[20..24].try_into().unwrap()),
            format: u32::from_le_bytes(buf[24..28].try_into().unwrap()),
            stride: u32::from_le_bytes(buf[28..32].try_into().unwrap()),
            drm_modifier: u64::from_le_bytes(buf[32..40].try_into().unwrap()),
            pts_ns: u64::from_le_bytes(buf[40..48].try_into().unwrap()),
            frame_seq: u64::from_le_bytes(buf[48..56].try_into().unwrap()),
            shared_handle: u64::from_le_bytes(buf[56..64].try_into().unwrap()),
        };
        desc.validate()?;
        Ok(desc)
    }
}

const KNOWN_KERNEL_ANTICHEAT_SIGNATURES: &[(&str, &str)] = &[
    ("easyanticheat", "EasyAntiCheat"),
    ("vgk", "Riot Vanguard"),
    ("vgc", "Riot Vanguard"),
    ("bedaisy", "BattlEye"),
    ("beservice", "BattlEye"),
    ("faceit", "FACEIT Anti-Cheat"),
    ("ricochet", "RICOCHET"),
    ("ace-base", "Anti-Cheat Expert"),
    ("xhunter1", "XIGNCODE3"),
    ("mhyprot", "HoYoverse Anti-Cheat"),
    ("blackcipher", "Nexon Game Security"),
    ("gameguard", "nProtect GameGuard"),
];

pub fn detect_anti_cheat_modules(loaded_names: &[String]) -> Option<String> {
    for raw in loaded_names {
        let lower = raw.to_ascii_lowercase();
        for (needle, label) in KNOWN_KERNEL_ANTICHEAT_SIGNATURES {
            if lower.contains(needle) {
                return Some((*label).to_string());
            }
        }
    }
    None
}

pub fn ensure_hook_injection_safe(
    allow_low_level_hook: bool,
    loaded_modules: &[String],
) -> Result<(), DomainError> {
    if !allow_low_level_hook {
        return Err(DomainError::UnsupportedHardware(
            "저수준 후킹 옵션이 비활성화되어 있습니다".to_string(),
        ));
    }
    if let Some(ac) = detect_anti_cheat_modules(loaded_modules) {
        return Err(DomainError::AntiCheatBlocked(ac));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_hook_frame_descriptor() {
        let desc = HookFrameDescriptor {
            magic: HOOK_IPC_MAGIC,
            version: HOOK_IPC_VERSION,
            pid: 4242,
            graphics_api: HookGraphicsApi::Direct3D12 as u32,
            width: 2560,
            height: 1440,
            format: 87,
            stride: 10240,
            drm_modifier: 0,
            pts_ns: 123_456_789,
            frame_seq: 99,
            shared_handle: 0xDEAD_BEEF,
        };
        let bytes = desc.to_le_bytes();
        let decoded = HookFrameDescriptor::from_le_bytes(&bytes).unwrap();
        assert_eq!(desc, decoded);
    }

    #[test]
    fn blocks_injection_when_kernel_anticheat_present() {
        let mods = vec!["dxgi.dll".to_string(), "EasyAntiCheat_EOS.dll".to_string()];
        let err = ensure_hook_injection_safe(true, &mods).unwrap_err();
        assert_eq!(
            err,
            DomainError::AntiCheatBlocked("EasyAntiCheat".to_string())
        );
    }
}
