use crate::assets::APP_ICON_SVG_PATH;
use crate::state::{ActiveTab, SmoothCapApp};
use crate::theme::{APP_FONT_FAMILY, SmoothCapPalette};
use crate::views::{library_tab, record_tab, settings_tab};
use gpui_kit::assets::IconName;
use gpui_kit::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, WindowControlArea, div, img, px, svg,
};
use smoothcap_domain::RecordingState;
use smoothcap_domain::calculator::{estimate_recording_hours, format_bytes_human};

impl Render for SmoothCapApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.displays_sync_needed {
            self.sync_display_select(window, cx);
        }
        let content = match self.active_tab {
            ActiveTab::Record => record_tab::render(self, cx),
            ActiveTab::Library => library_tab::render(self, cx),
            ActiveTab::Settings => settings_tab::render(self, cx),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .font_family(APP_FONT_FAMILY)
            .bg(SmoothCapPalette::frame_gutter())
            .text_color(SmoothCapPalette::text_primary())
            .child(render_workspace_bar(self, window, cx))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .p(px(3.0))
                    .overflow_hidden()
                    .child(content),
            )
            .child(render_status_bar(self))
    }
}

fn render_workspace_bar(
    app: &SmoothCapApp,
    window: &mut Window,
    cx: &mut Context<SmoothCapApp>,
) -> impl IntoElement {
    let is_macos = cfg!(target_os = "macos");
    let is_windows = cfg!(windows);
    let left_pad = if is_macos { px(82.0) } else { px(12.0) };
    let is_recording = matches!(app.state, RecordingState::Recording { .. });
    let needs_permission = !app.capabilities.permissions.screen_capture_granted;

    let tabs = [
        (ActiveTab::Record, "ws-tab-record", "캡처"),
        (ActiveTab::Library, "ws-tab-library", "라이브러리"),
        (ActiveTab::Settings, "ws-tab-settings", "환경설정"),
    ];

    let mut workspace_nav = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .h_full()
        .gap(px(2.0));
    for (tab, id, label) in tabs {
        let active = app.active_tab == tab;
        workspace_nav = workspace_nav.child(
            div()
                .id(id)
                .cursor_pointer()
                .flex()
                .flex_shrink_0()
                .items_center()
                .h_full()
                .px(px(12.0))
                .whitespace_nowrap()
                .border_b_2()
                .border_color(if active {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::chrome_bg()
                })
                .bg(if active {
                    SmoothCapPalette::panel_bg()
                } else {
                    SmoothCapPalette::chrome_bg()
                })
                .hover(|s| {
                    if active {
                        s
                    } else {
                        s.bg(SmoothCapPalette::panel_header_bg())
                    }
                })
                .text_size(px(12.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    SmoothCapPalette::text_primary()
                } else {
                    SmoothCapPalette::text_secondary()
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_tab = tab;
                    if tab == ActiveTab::Library {
                        this.controller.refresh_library();
                        this.clips = this.controller.clips();
                    }
                    cx.notify();
                }))
                .child(label),
        );
    }

    let (disp_w, disp_h, disp_hz) = app
        .capabilities
        .active_display_metrics(app.config.selected_source_id.as_deref());
    let status_text = if is_recording {
        let (rec_str, _, _, _) = app.status_badge_parts();
        rec_str
    } else {
        match &app.detected_game {
            Some(g) => format!(
                "{}  {}x{} {}Hz",
                g.display_title, g.width, g.height, g.refresh_hz
            ),
            None => format!(
                "{} 준비됨  {}x{} {}Hz",
                app.capabilities.os_name, disp_w, disp_h, disp_hz
            ),
        }
    };

    let mut right_group = div().flex().items_center().h_full().min_w_0().gap(px(8.0));

    if let Some(msg) = app.toast_message.clone() {
        right_group = right_group.child(
            div()
                .flex()
                .items_center()
                .h_full()
                .max_w(px(210.0))
                .min_w_0()
                .overflow_hidden()
                .window_control_area(WindowControlArea::Drag)
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(SmoothCapPalette::spectrum_blue_value())
                        .child(msg),
                ),
        );
    }

    if needs_permission {
        right_group = right_group.child(
            div()
                .id("grant-permission-btn")
                .cursor_pointer()
                .flex_shrink_0()
                .whitespace_nowrap()
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(3.0))
                .bg(SmoothCapPalette::tally_red_bg())
                .border_1()
                .border_color(SmoothCapPalette::tally_red())
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(SmoothCapPalette::text_primary())
                .on_click(cx.listener(|this, _, _, cx| this.request_permissions(cx)))
                .child("화면 권한 허용"),
        );
    }

    right_group = right_group.child(if is_recording {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded(px(3.0))
                    .bg(SmoothCapPalette::tally_red_bg())
                    .border_1()
                    .border_color(SmoothCapPalette::tally_red())
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(7.0))
                            .rounded(px(999.0))
                            .bg(SmoothCapPalette::tally_red()),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(SmoothCapPalette::tally_red())
                            .child(status_text),
                    ),
            )
            .into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .h_full()
            .max_w(px(260.0))
            .min_w_0()
            .gap(px(6.0))
            .window_control_area(WindowControlArea::Drag)
            .child(
                svg()
                    .path(IconName::CircleCheck.path())
                    .flex_shrink_0()
                    .size(px(13.0))
                    .text_color(SmoothCapPalette::meter_green()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(SmoothCapPalette::text_secondary())
                    .child(status_text),
            )
            .into_any_element()
    });

    if !is_macos {
        let is_maximized = window.is_maximized();
        let mut min_btn = div()
            .id("win-minimize")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(24.0))
            .rounded(px(3.0))
            .hover(|s| s.bg(SmoothCapPalette::control_hover()))
            .child(
                svg()
                    .path(IconName::WindowMinimize.path())
                    .flex_shrink_0()
                    .size(px(13.0))
                    .text_color(SmoothCapPalette::text_secondary()),
            );

        let mut max_btn = div()
            .id("win-maximize")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(24.0))
            .rounded(px(3.0))
            .hover(|s| s.bg(SmoothCapPalette::control_hover()))
            .child(
                svg()
                    .path(if is_maximized {
                        IconName::WindowRestore.path()
                    } else {
                        IconName::WindowMaximize.path()
                    })
                    .flex_shrink_0()
                    .size(px(13.0))
                    .text_color(SmoothCapPalette::text_secondary()),
            );

        let mut close_btn = div()
            .id("win-close")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(24.0))
            .rounded(px(3.0))
            .hover(|s| s.bg(SmoothCapPalette::tally_red_solid()))
            .child(
                svg()
                    .path(IconName::WindowClose.path())
                    .flex_shrink_0()
                    .size(px(13.0))
                    .text_color(SmoothCapPalette::text_secondary()),
            );

        if is_windows {
            // Native Win32 caption hit-test areas enable maximize/restore toggle and
            // Windows 11 Snap Layouts without intercepting WM_NCLBUTTONUP.
            min_btn = min_btn.window_control_area(WindowControlArea::Min);
            max_btn = max_btn.window_control_area(WindowControlArea::Max);
            close_btn = close_btn.window_control_area(WindowControlArea::Close);
        } else {
            min_btn = min_btn.on_click(|_, window, _| window.minimize_window());
            max_btn = max_btn.on_click(|_, window, _| window.zoom_window());
            close_btn = close_btn.on_click(|_, _, cx| cx.quit());
        }

        right_group = right_group.child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .pl(px(4.0))
                .gap(px(2.0))
                .child(min_btn)
                .child(max_btn)
                .child(close_btn),
        );
    }

    div()
        .id("smoothcap-workspace-bar")
        .flex()
        .flex_shrink_0()
        .items_center()
        .h(px(38.0))
        .w_full()
        .overflow_hidden()
        .pl(left_pad)
        .pr(px(14.0))
        .bg(SmoothCapPalette::chrome_bg())
        .border_b_1()
        .border_color(SmoothCapPalette::border_seam())
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .h_full()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .h_full()
                        .gap(px(7.0))
                        .window_control_area(WindowControlArea::Drag)
                        .child(img(APP_ICON_SVG_PATH).flex_shrink_0().size(px(18.0)))
                        .child(
                            div()
                                .whitespace_nowrap()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(SmoothCapPalette::text_primary())
                                .child("SmoothCap"),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .h_full()
                        .window_control_area(WindowControlArea::Drag)
                        .child(
                            div()
                                .w(px(1.0))
                                .h(px(14.0))
                                .bg(SmoothCapPalette::border_subtle()),
                        ),
                )
                .child(workspace_nav),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(40.0))
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        )
        .child(right_group)
}

fn render_status_bar(app: &SmoothCapApp) -> impl IntoElement {
    let free_bytes = app.telemetry.disk_free_bytes;
    let disk_text = if free_bytes > 0 {
        let hours = estimate_recording_hours(
            free_bytes,
            app.config.bitrate_mbps,
            app.config.audio.bitrate_kbps,
        );
        format!(
            "여유 공간 {}  약 {:.1}시간 녹화 가능",
            format_bytes_human(free_bytes),
            hours
        )
    } else {
        "저장 공간 확인 중".to_string()
    };

    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .h(px(24.0))
        .w_full()
        .overflow_hidden()
        .px(px(12.0))
        .bg(SmoothCapPalette::chrome_bg())
        .border_t_1()
        .border_color(SmoothCapPalette::border_seam())
        .child(
            div()
                .whitespace_nowrap()
                .text_size(px(11.0))
                .text_color(SmoothCapPalette::text_muted())
                .child(disk_text),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(px(11.0))
                .text_color(SmoothCapPalette::text_muted())
                .child(app.capabilities.gpu_name.clone()),
        )
}
