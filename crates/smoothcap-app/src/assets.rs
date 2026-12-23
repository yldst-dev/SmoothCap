use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

pub const APP_ICON_SVG_PATH: &str = "icons/app-icon.svg";
pub const APP_ICON_PNG_PATH: &str = "icons/app-icon.png";
pub const APP_ICON_SVG_BYTES: &[u8] = include_bytes!("../assets/app-icon.svg");
pub const APP_ICON_PNG_BYTES: &[u8] = include_bytes!("../assets/app-icon.png");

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
    }
}
