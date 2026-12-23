use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;
use std::sync::Arc;

pub const APP_ICON_SVG_PATH: &str = "icons/app-icon.svg";
pub const APP_ICON_PNG_PATH: &str = "icons/app-icon.png";
pub const APP_ICON_SVG_BYTES: &[u8] = include_bytes!("../assets/app-icon.svg");
pub const APP_ICON_PNG_BYTES: &[u8] = include_bytes!("../assets/app-icon.png");
pub const APP_ICON_ICO_BYTES: &[u8] = include_bytes!("../assets/app-icon.ico");
pub const PRETENDARD_FONT_FAMILY: &str = "Pretendard";
pub const PRETENDARD_REGULAR_OTF_BYTES: &[u8] =
    include_bytes!("../assets/fonts/Pretendard-Regular.otf");
pub const PRETENDARD_MEDIUM_OTF_BYTES: &[u8] =
    include_bytes!("../assets/fonts/Pretendard-Medium.otf");
pub const PRETENDARD_SEMIBOLD_OTF_BYTES: &[u8] =
    include_bytes!("../assets/fonts/Pretendard-SemiBold.otf");
pub const PRETENDARD_BOLD_OTF_BYTES: &[u8] = include_bytes!("../assets/fonts/Pretendard-Bold.otf");
pub const EMBEDDED_LINUX_VK_LAYER_JSON: &[u8] =
    include_bytes!("../../smoothcap-vk-layer/manifest/VK_LAYER_SMOOTHCAP_capture.json");

/// Static Pretendard weights bundled directly inside the single-file binary.
/// Static faces are used instead of Pretendard Variable because GPUI renders
/// variable fonts at their default weight rather than applying requested weights.
pub fn embedded_font_bytes() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(PRETENDARD_REGULAR_OTF_BYTES),
        Cow::Borrowed(PRETENDARD_MEDIUM_OTF_BYTES),
        Cow::Borrowed(PRETENDARD_SEMIBOLD_OTF_BYTES),
        Cow::Borrowed(PRETENDARD_BOLD_OTF_BYTES),
    ]
}

pub fn decode_window_icon_rgba() -> Option<Arc<image::RgbaImage>> {
    image::load_from_memory_with_format(APP_ICON_PNG_BYTES, image::ImageFormat::Png)
        .ok()
        .map(|img| Arc::new(img.into_rgba8()))
}

pub fn embedded_win_hook_dll() -> Option<&'static [u8]> {
    #[cfg(smoothcap_has_embedded_hook_dll)]
    {
        Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/embedded_hook_win.dll"
        )))
    }
    #[cfg(not(smoothcap_has_embedded_hook_dll))]
    {
        None
    }
}

pub fn embedded_linux_vk_layer_so() -> Option<&'static [u8]> {
    #[cfg(smoothcap_has_embedded_vk_layer)]
    {
        Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/embedded_vk_layer.so"
        )))
    }
    #[cfg(not(smoothcap_has_embedded_vk_layer))]
    {
        None
    }
}

gpui_kit::assets::icon_assets!(
    SmoothCapIcons,
    [
        Camera,
        Check,
        CircleCheck,
        Folder,
        FolderOpen,
        Mic,
        MicOff,
        Play,
        RefreshCw,
        RotateCcw,
        Scissors,
        ShieldCheck,
        Trash,
        Volume2,
        VolumeX,
        WindowClose,
        WindowMaximize,
        WindowMinimize,
        WindowRestore,
    ]
);

#[derive(Clone, Copy, Debug, Default)]
pub struct SmoothCapAssets;

impl AssetSource for SmoothCapAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            APP_ICON_SVG_PATH => return Ok(Some(Cow::Borrowed(APP_ICON_SVG_BYTES))),
            APP_ICON_PNG_PATH => return Ok(Some(Cow::Borrowed(APP_ICON_PNG_BYTES))),
            _ => {}
        }
        if let Ok(Some(bytes)) = SmoothCapIcons.load(path) {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = SmoothCapIcons.list(path)?;
        if path.is_empty() || path == "icons" {
            for extra in [APP_ICON_SVG_PATH, APP_ICON_PNG_PATH] {
                let entry = SharedString::from(extra);
                if !items.contains(&entry) {
                    items.push(entry);
                }
            }
        }
        if let Ok(defaults) = gpui_kit::assets::Assets.list(path) {
            for item in defaults {
                if !items.contains(&item) {
                    items.push(item);
                }
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn loads_every_required_smoothcap_svg_icon() {
        let required = [
            IconName::Camera.path(),
            IconName::Check.path(),
            IconName::CircleCheck.path(),
            IconName::Folder.path(),
            IconName::FolderOpen.path(),
            IconName::Mic.path(),
            IconName::MicOff.path(),
            IconName::Play.path(),
            IconName::RefreshCw.path(),
            IconName::RotateCcw.path(),
            IconName::Scissors.path(),
            IconName::ShieldCheck.path(),
            IconName::Trash.path(),
            IconName::Volume2.path(),
            IconName::VolumeX.path(),
            IconName::ChevronDown.path(),
        ];
        for path in required {
            let bytes = SmoothCapAssets
                .load(path.as_ref())
                .expect("asset load error")
                .expect("missing icon asset");
            assert!(
                bytes.windows(4).any(|w| w == b"<svg"),
                "invalid svg content for {path}"
            );
        }

        let app_svg = SmoothCapAssets
            .load(APP_ICON_SVG_PATH)
            .expect("app svg load error")
            .expect("missing app svg");
        let svg_text = std::str::from_utf8(&app_svg).expect("utf8 svg");
        assert!(svg_text.contains("#E2E5EA"));
        assert!(svg_text.contains("#8B93A0"));
        assert!(svg_text.contains("#D94B43"));

        let app_png = SmoothCapAssets
            .load(APP_ICON_PNG_PATH)
            .expect("app png load error")
            .expect("missing app png");
        assert!(app_png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Verify Windows ICO header & multi-resolution icon directory
        assert!(APP_ICON_ICO_BYTES.len() >= 22);
        assert_eq!(
            u16::from_le_bytes([APP_ICON_ICO_BYTES[0], APP_ICON_ICO_BYTES[1]]),
            0
        );
        assert_eq!(
            u16::from_le_bytes([APP_ICON_ICO_BYTES[2], APP_ICON_ICO_BYTES[3]]),
            1
        );
        let icon_count = u16::from_le_bytes([APP_ICON_ICO_BYTES[4], APP_ICON_ICO_BYTES[5]]);
        assert!(icon_count >= 4, "ICO should contain multiple icon sizes");

        let rgba = decode_window_icon_rgba().expect("window icon PNG should decode to RGBA");
        assert_eq!(rgba.width(), 512);
        assert_eq!(rgba.height(), 512);
    }

    fn sfnt_table<'a>(data: &'a [u8], target_tag: &[u8; 4]) -> Option<&'a [u8]> {
        if data.len() < 12 {
            return None;
        }
        let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            if rec + 16 > data.len() {
                break;
            }
            if &data[rec..rec + 4] == target_tag {
                let offset = u32::from_be_bytes([
                    data[rec + 8],
                    data[rec + 9],
                    data[rec + 10],
                    data[rec + 11],
                ]) as usize;
                let length = u32::from_be_bytes([
                    data[rec + 12],
                    data[rec + 13],
                    data[rec + 14],
                    data[rec + 15],
                ]) as usize;
                return data.get(offset..offset.checked_add(length)?);
            }
        }
        None
    }

    fn sfnt_win_en_name(data: &[u8], target_name_id: u16) -> Option<String> {
        let name_tbl = sfnt_table(data, b"name")?;
        if name_tbl.len() < 6 {
            return None;
        }
        let count = u16::from_be_bytes([name_tbl[2], name_tbl[3]]) as usize;
        let string_offset = u16::from_be_bytes([name_tbl[4], name_tbl[5]]) as usize;
        for i in 0..count {
            let rec = 6 + i * 12;
            if rec + 12 > name_tbl.len() {
                break;
            }
            let platform = u16::from_be_bytes([name_tbl[rec], name_tbl[rec + 1]]);
            let encoding = u16::from_be_bytes([name_tbl[rec + 2], name_tbl[rec + 3]]);
            let language = u16::from_be_bytes([name_tbl[rec + 4], name_tbl[rec + 5]]);
            let name_id = u16::from_be_bytes([name_tbl[rec + 6], name_tbl[rec + 7]]);
            let length = u16::from_be_bytes([name_tbl[rec + 8], name_tbl[rec + 9]]) as usize;
            let offset = u16::from_be_bytes([name_tbl[rec + 10], name_tbl[rec + 11]]) as usize;
            if platform == 3 && encoding == 1 && language == 0x0409 && name_id == target_name_id {
                let start = string_offset.checked_add(offset)?;
                let raw = name_tbl.get(start..start.checked_add(length)?)?;
                let units: Vec<u16> = raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes(*c))
                    .collect();
                return String::from_utf16(&units).ok();
            }
        }
        None
    }

    #[test]
    fn embeds_pretendard_static_fonts_with_expected_weights() {
        let fonts = embedded_font_bytes();
        assert_eq!(fonts.len(), 4);

        let expected_weights = [400u16, 500, 600, 700];
        let mut actual_weights = Vec::with_capacity(fonts.len());

        for bytes in &fonts {
            assert!(
                bytes.starts_with(b"OTTO"),
                "embedded Pretendard font should be OpenType/CFF (OTTO)"
            );
            assert!(
                sfnt_table(bytes, b"fvar").is_none(),
                "embedded Pretendard faces must be static, not variable fonts"
            );

            let os2 = sfnt_table(bytes, b"OS/2").expect("missing OS/2 table");
            assert!(os2.len() >= 8);
            let weight = u16::from_be_bytes([os2[4], os2[5]]);
            actual_weights.push(weight);

            let typographic_family =
                sfnt_win_en_name(bytes, 16).expect("missing typographic family name (ID 16)");
            assert_eq!(typographic_family, PRETENDARD_FONT_FAMILY);
        }

        assert_eq!(actual_weights, expected_weights);
    }
}
