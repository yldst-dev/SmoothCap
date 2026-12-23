use crate::state::SmoothCapApp;
use crate::theme::SmoothCapPalette;
use gpui_kit::assets::IconName;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, svg,
};
use smoothcap_domain::calculator::format_bytes_human;
use std::path::PathBuf;

pub fn render(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> AnyElement {
    let mut rows = div()
        .id("library-clip-list")
        .flex()
        .flex_col()
        .flex_1()
        .overflow_y_scroll();

    if app.clips.is_empty() {
        rows = rows.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .flex_1()
                .py(px(64.0))
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(SmoothCapPalette::text_secondary())
                        .child("저장된 미디어 파일이 없습니다"),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(SmoothCapPalette::text_muted())
                        .child("녹화나 화면 캡처를 완료하면 이 목록에 표시됩니다"),
                ),
        );
    } else {
        for (idx, clip) in app.clips.iter().enumerate() {
            let clip_path = PathBuf::from(&clip.path);
            let open_path = clip_path.clone();
            let del_path = clip_path.clone();
            let trim_path = clip_path.clone();
            let dur_opt = clip.duration_secs;
            let dur_text = match dur_opt {
                Some(secs) => format!("{secs:.1}초"),
                None if clip.is_screenshot => "이미지".to_string(),
                None => "-".to_string(),
            };
            let size_text = format_bytes_human(clip.size_bytes);
            let row_bg = if idx % 2 == 0 {
                SmoothCapPalette::panel_bg()
            } else {
                SmoothCapPalette::row_alt_bg()
            };

            let mut actions = div()
                .w(px(196.0))
                .flex()
                .items_center()
                .justify_end()
                .gap(px(5.0));

            actions = actions.child(
                div()
                    .id(("open-clip", idx))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(3.0))
                    .bg(SmoothCapPalette::control_bg())
                    .border_1()
                    .border_color(SmoothCapPalette::border_strong())
                    .hover(|s| s.bg(SmoothCapPalette::spectrum_blue()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_clip(open_path.clone(), cx);
                    }))
                    .child(
                        svg()
                            .path(IconName::Play.path())
                            .flex_shrink_0()
                            .size(px(11.0))
                            .text_color(SmoothCapPalette::text_primary()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(SmoothCapPalette::text_primary())
                            .child(if clip.is_screenshot {
                                "열기"
                            } else {
                                "재생"
                            }),
                    ),
            );

            if let Some(dur) = dur_opt
                && dur > 2.0
            {
                actions = actions.child(
                    div()
                        .id(("trim-clip", idx))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(3.0))
                        .bg(SmoothCapPalette::control_bg())
                        .border_1()
                        .border_color(SmoothCapPalette::border_strong())
                        .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.quick_trim_clip(trim_path.clone(), dur, cx);
                        }))
                        .child(
                            svg()
                                .path(IconName::Scissors.path())
                                .flex_shrink_0()
                                .size(px(11.0))
                                .text_color(SmoothCapPalette::text_secondary()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(SmoothCapPalette::text_primary())
                                .child("10초 자르기"),
                        ),
                );
            }

            actions = actions.child(
                div()
                    .id(("del-clip", idx))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.0))
                    .rounded(px(3.0))
                    .bg(SmoothCapPalette::control_bg())
                    .border_1()
                    .border_color(SmoothCapPalette::border_strong())
                    .hover(|s| s.bg(SmoothCapPalette::tally_red_bg()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.delete_clip(del_path.clone(), cx);
                    }))
                    .child(
                        svg()
                            .path(IconName::Trash.path())
                            .flex_shrink_0()
                            .size(px(12.0))
                            .text_color(SmoothCapPalette::tally_red()),
                    ),
            );

            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(40.0))
                    .px(px(14.0))
                    .bg(row_bg)
                    .border_b_1()
                    .border_color(SmoothCapPalette::border_subtle())
                    .hover(|s| s.bg(SmoothCapPalette::row_hover_bg()))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(SmoothCapPalette::text_primary())
                            .child(clip.filename.clone()),
                    )
                    .child(
                        div()
                            .w(px(76.0))
                            .text_size(px(11.5))
                            .text_color(SmoothCapPalette::spectrum_blue_value())
                            .child(dur_text),
                    )
                    .child(
                        div()
                            .w(px(86.0))
                            .text_size(px(11.5))
                            .text_color(SmoothCapPalette::text_secondary())
                            .child(size_text),
                    )
                    .child(actions),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .size_full()
        .bg(SmoothCapPalette::panel_bg())
        .border_1()
        .border_color(SmoothCapPalette::border_seam())
        .child(
            div()
                .w_full()
                .h(px(2.0))
                .bg(SmoothCapPalette::spectrum_blue()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(28.0))
                .px(px(12.0))
                .bg(SmoothCapPalette::panel_header_bg())
                .border_b_1()
                .border_color(SmoothCapPalette::border_seam())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(SmoothCapPalette::text_primary())
                                .child("미디어 라이브러리"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(SmoothCapPalette::text_muted())
                                .child(format!("{}개 항목", app.clips.len())),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("btn-lib-refresh")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .h(px(22.0))
                                .px(px(8.0))
                                .rounded(px(3.0))
                                .bg(SmoothCapPalette::control_bg())
                                .border_1()
                                .border_color(SmoothCapPalette::border_strong())
                                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.controller.refresh_library();
                                    this.clips = this.controller.clips();
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path(IconName::RefreshCw.path())
                                        .flex_shrink_0()
                                        .size(px(11.0))
                                        .text_color(SmoothCapPalette::text_secondary()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(SmoothCapPalette::text_primary())
                                        .child("새로고침"),
                                ),
                        )
                        .child(
                            div()
                                .id("btn-lib-open-folder")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .h(px(22.0))
                                .px(px(8.0))
                                .rounded(px(3.0))
                                .bg(SmoothCapPalette::control_bg())
                                .border_1()
                                .border_color(SmoothCapPalette::border_strong())
                                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_output_folder(cx);
                                }))
                                .child(
                                    svg()
                                        .path(IconName::Folder.path())
                                        .flex_shrink_0()
                                        .size(px(11.0))
                                        .text_color(SmoothCapPalette::text_secondary()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(SmoothCapPalette::text_primary())
                                        .child("폴더 열기"),
                                ),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .h(px(26.0))
                .px(px(14.0))
                .bg(SmoothCapPalette::chrome_bg())
                .border_b_1()
                .border_color(SmoothCapPalette::border_subtle())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(SmoothCapPalette::text_muted())
                .child(div().flex_1().child("파일명"))
                .child(div().w(px(76.0)).child("길이"))
                .child(div().w(px(86.0)).child("크기"))
                .child(div().w(px(196.0)).flex().justify_end().child("작업")),
        )
        .child(rows)
        .into_any_element()
}
