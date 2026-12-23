use gpui_kit::component::Theme;
use gpui_kit::{App, FontWeight, Hsla, px, rgb};

pub const APP_FONT_FAMILY: &str = crate::assets::PRETENDARD_FONT_FAMILY;

/// Registers the bundled static Pretendard fonts with GPUI's platform text system
/// and eagerly resolves all bundled weights so Pretendard is active before the
/// first window opens.
pub fn register_app_fonts(cx: &App) {
    if let Err(err) = cx
        .text_system()
        .add_fonts(crate::assets::embedded_font_bytes())
    {
        tracing::error!("Failed to register embedded Pretendard fonts: {err:#}");
        return;
    }

    for weight in [
        FontWeight::NORMAL,
        FontWeight::MEDIUM,
        FontWeight::SEMIBOLD,
        FontWeight::BOLD,
    ] {
        let mut requested = gpui_kit::font(APP_FONT_FAMILY);
        requested.weight = weight;
        let id = cx.text_system().resolve_font(&requested);
        if let Some(resolved) = cx.text_system().get_font_for_id(id)
            && !resolved.family.eq_ignore_ascii_case(APP_FONT_FAMILY)
        {
            tracing::warn!(
                requested = APP_FONT_FAMILY,
                resolved = %resolved.family,
                ?weight,
                "Embedded Pretendard font resolved to an unexpected family"
            );
        }
    }
}

pub struct SmoothCapPalette;

impl SmoothCapPalette {
    pub fn frame_gutter() -> Hsla {
        rgb(0x141414).into()
    }

    pub fn chrome_bg() -> Hsla {
        rgb(0x1b1b1b).into()
    }

    pub fn panel_header_bg() -> Hsla {
        rgb(0x1e1e1e).into()
    }

    pub fn panel_bg() -> Hsla {
        rgb(0x232323).into()
    }

    pub fn row_alt_bg() -> Hsla {
        rgb(0x262626).into()
    }

    pub fn row_hover_bg() -> Hsla {
        rgb(0x2b313a).into()
    }

    pub fn well_bg() -> Hsla {
        rgb(0x1a1a1a).into()
    }

    pub fn control_bg() -> Hsla {
        rgb(0x2e2e2e).into()
    }

    pub fn control_hover() -> Hsla {
        rgb(0x3a3a3a).into()
    }

    pub fn border_seam() -> Hsla {
        rgb(0x111111).into()
    }

    pub fn border_subtle() -> Hsla {
        rgb(0x303030).into()
    }

    pub fn border_strong() -> Hsla {
        rgb(0x3f3f3f).into()
    }

    pub fn text_primary() -> Hsla {
        rgb(0xeaeaea).into()
    }

    pub fn text_secondary() -> Hsla {
        rgb(0xa4a4a4).into()
    }

    pub fn text_muted() -> Hsla {
        rgb(0x727272).into()
    }

    pub fn spectrum_blue() -> Hsla {
        rgb(0x2680eb).into()
    }

    pub fn spectrum_blue_hover() -> Hsla {
        rgb(0x378ef0).into()
    }

    pub fn spectrum_blue_tint() -> Hsla {
        rgb(0x1d2e42).into()
    }

    pub fn spectrum_blue_value() -> Hsla {
        rgb(0x78b8ff).into()
    }

    pub fn tally_red() -> Hsla {
        rgb(0xe34850).into()
    }

    pub fn tally_red_solid() -> Hsla {
        rgb(0xc9373f).into()
    }

    pub fn tally_red_bg() -> Hsla {
        rgb(0x381d20).into()
    }

    pub fn meter_green() -> Hsla {
        rgb(0x2d9d78).into()
    }

    pub fn meter_amber() -> Hsla {
        rgb(0xe68619).into()
    }

    pub fn meter_off() -> Hsla {
        rgb(0x171717).into()
    }
}

pub fn apply_adobe_theme(cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.font_family = APP_FONT_FAMILY.into();
        theme.mono_font_family = APP_FONT_FAMILY.into();
        theme.radius = px(4.0);
        theme.radius_lg = px(5.0);

        let c = &mut theme.colors;
        c.background = SmoothCapPalette::panel_bg();
        c.foreground = SmoothCapPalette::text_primary();
        c.border = SmoothCapPalette::border_subtle();
        c.input = SmoothCapPalette::border_strong();
        c.ring = SmoothCapPalette::spectrum_blue();

        c.primary = SmoothCapPalette::spectrum_blue();
        c.primary_hover = SmoothCapPalette::spectrum_blue_hover();
        c.primary_active = SmoothCapPalette::spectrum_blue();
        c.primary_foreground = SmoothCapPalette::text_primary();

        c.secondary = SmoothCapPalette::control_bg();
        c.secondary_hover = SmoothCapPalette::control_hover();
        c.secondary_active = SmoothCapPalette::well_bg();
        c.secondary_foreground = SmoothCapPalette::text_primary();

        c.accent = SmoothCapPalette::row_hover_bg();
        c.accent_foreground = SmoothCapPalette::text_primary();

        c.muted = SmoothCapPalette::well_bg();
        c.muted_foreground = SmoothCapPalette::text_secondary();

        c.popover = SmoothCapPalette::chrome_bg();
        c.popover_foreground = SmoothCapPalette::text_primary();

        c.list = SmoothCapPalette::chrome_bg();
        c.list_hover = SmoothCapPalette::row_hover_bg();
        c.list_active = SmoothCapPalette::spectrum_blue_tint();
        c.list_active_border = SmoothCapPalette::spectrum_blue();
        c.list_even = SmoothCapPalette::panel_header_bg();
        c.list_head = SmoothCapPalette::panel_header_bg();

        c.slider_bar = SmoothCapPalette::spectrum_blue();
        c.slider_thumb = SmoothCapPalette::text_primary();

        c.switch = SmoothCapPalette::control_hover();
        c.switch_thumb = SmoothCapPalette::text_primary();

        c.tab_bar = SmoothCapPalette::chrome_bg();
        c.tab = SmoothCapPalette::chrome_bg();
        c.tab_active = SmoothCapPalette::panel_bg();
        c.tab_foreground = SmoothCapPalette::text_secondary();
        c.tab_active_foreground = SmoothCapPalette::text_primary();

        c.title_bar = SmoothCapPalette::chrome_bg();
        c.title_bar_border = SmoothCapPalette::border_seam();
        c.status_bar = SmoothCapPalette::chrome_bg();
        c.status_bar_border = SmoothCapPalette::border_seam();
        c.window_border = SmoothCapPalette::border_seam();

        c.scrollbar = SmoothCapPalette::panel_bg();
        c.scrollbar_thumb = SmoothCapPalette::border_strong();
        c.scrollbar_thumb_hover = SmoothCapPalette::text_muted();
    });
}
