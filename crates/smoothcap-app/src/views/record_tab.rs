use crate::state::SmoothCapApp;
use crate::theme::SmoothCapPalette;
use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::select::Select;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px, svg,
};
use smoothcap_domain::calculator::format_bytes_human;
use smoothcap_domain::{FrameRatePreset, RecordingState, ResolutionPreset};

pub fn render(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> AnyElement {
    div()
        .flex()
        .size_full()
        .gap(px(3.0))
        .child(render_transport_pane(app, cx))
        .child(render_inspector_pane(app, cx))
        .into_any_element()
}

fn panel_header(title: &str, active_accent: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .child(div().w_full().h(px(2.0)).bg(if active_accent {
            SmoothCapPalette::spectrum_blue()
        } else {
            SmoothCapPalette::panel_header_bg()
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(28.0))
                .w_full()
                .px(px(12.0))
                .bg(SmoothCapPalette::panel_header_bg())
                .border_b_1()
                .border_color(SmoothCapPalette::border_seam())
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(SmoothCapPalette::text_primary())
                        .child(title.to_string()),
                ),
        )
}

fn hairline_divider() -> impl IntoElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(SmoothCapPalette::border_subtle())
}

fn render_transport_pane(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> impl IntoElement {
    let is_recording = matches!(app.state, RecordingState::Recording { .. });
    let is_preparing = matches!(app.state, RecordingState::Preparing);
    let (timecode, live_tc) = app.recording_timecode();
    let rec_label = if is_recording {
        "녹화 중지"
    } else if is_preparing {
        "녹화 준비 중..."
    } else {
        "녹화 시작"
    };

    let replay_on = app.replay_armed;
    let entity_replay = cx.entity().clone();
    let duration_secs = app.config.replay.duration_secs;
    let replay_btn_label = if duration_secs.is_multiple_of(60) {
        format!("리플레이 저장 ({}분)", duration_secs / 60)
    } else {
        format!("리플레이 저장 ({duration_secs}초)")
    };

    let mut replay_section = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(SmoothCapPalette::text_secondary())
                        .child("리플레이 버퍼"),
                )
                .child(
                    Switch::new("record-tab-replay-switch")
                        .small()
                        .checked(replay_on)
                        .label(if replay_on { "켜짐" } else { "꺼짐" })
                        .on_click(move |checked, _, cx| {
                            let val = *checked;
                            entity_replay.update(cx, |this, cx| {
                                this.set_replay_armed(val, cx);
                            });
                        }),
                ),
        )
        .child(
            div()
                .id("btn-save-replay")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .h(px(38.0))
                .px(px(12.0))
                .rounded(px(4.0))
                .bg(if replay_on {
                    SmoothCapPalette::control_bg()
                } else {
                    SmoothCapPalette::well_bg()
                })
                .border_1()
                .border_color(if replay_on {
                    SmoothCapPalette::border_strong()
                } else {
                    SmoothCapPalette::border_subtle()
                })
                .hover(|s| {
                    if replay_on {
                        s.bg(SmoothCapPalette::control_hover())
                    } else {
                        s
                    }
                })
                .on_click(cx.listener(|this, _, _, cx| this.save_replay(cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            svg()
                                .path(IconName::RotateCcw.path())
                                .flex_shrink_0()
                                .size(px(14.0))
                                .text_color(if replay_on {
                                    SmoothCapPalette::text_primary()
                                } else {
                                    SmoothCapPalette::text_muted()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if replay_on {
                                    SmoothCapPalette::text_primary()
                                } else {
                                    SmoothCapPalette::text_muted()
                                })
                                .child(replay_btn_label),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(SmoothCapPalette::text_muted())
                        .child(app.config.hotkeys.save_replay.clone()),
                ),
        );

    if replay_on {
        let presets = [(30u32, "30초"), (60, "1분"), (120, "2분"), (300, "5분")];
        let mut dur_group = div()
            .flex()
            .w_full()
            .h(px(28.0))
            .rounded(px(4.0))
            .overflow_hidden()
            .border_1()
            .border_color(SmoothCapPalette::border_strong())
            .bg(SmoothCapPalette::well_bg());

        for (idx, (secs, label)) in presets.into_iter().enumerate() {
            let active = duration_secs == secs;
            let mut seg = div()
                .id(("rep-dur", secs as usize))
                .cursor_pointer()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .h_full()
                .bg(if active {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::well_bg()
                })
                .hover(|s| {
                    if active {
                        s.bg(SmoothCapPalette::spectrum_blue_hover())
                    } else {
                        s.bg(SmoothCapPalette::control_bg())
                    }
                })
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    SmoothCapPalette::text_primary()
                } else {
                    SmoothCapPalette::text_secondary()
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_replay_duration(secs, window, cx);
                }))
                .child(label);
            if idx > 0 {
                seg = seg
                    .border_l_1()
                    .border_color(SmoothCapPalette::border_subtle());
            }
            dur_group = dur_group.child(seg);
        }

        replay_section = replay_section.child(dur_group);
        if app.telemetry.replay_buffer_bytes > 0 {
            replay_section = replay_section.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .child(
                        div()
                            .text_color(SmoothCapPalette::text_muted())
                            .child("메모리 보관 중"),
                    )
                    .child(
                        div()
                            .text_color(SmoothCapPalette::spectrum_blue_value())
                            .child(format!(
                                "{}  {:.0}초",
                                format_bytes_human(app.telemetry.replay_buffer_bytes),
                                app.telemetry.replay_buffered_secs
                            )),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .w(px(286.0))
        .h_full()
        .bg(SmoothCapPalette::panel_bg())
        .border_1()
        .border_color(SmoothCapPalette::border_seam())
        .child(panel_header("전송 제어", true))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .p(px(16.0))
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(4.0))
                        .bg(SmoothCapPalette::well_bg())
                        .border_1()
                        .border_color(if live_tc {
                            SmoothCapPalette::tally_red()
                        } else {
                            SmoothCapPalette::border_subtle()
                        })
                        .child(
                            div()
                                .text_size(px(24.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if live_tc {
                                    SmoothCapPalette::text_primary()
                                } else {
                                    SmoothCapPalette::spectrum_blue_value()
                                })
                                .child(timecode),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if live_tc {
                                    SmoothCapPalette::tally_red()
                                } else {
                                    SmoothCapPalette::text_muted()
                                })
                                .child(if live_tc { "녹화 중" } else { "대기 중" }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("btn-toggle-record")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(44.0))
                                .px(px(14.0))
                                .rounded(px(4.0))
                                .bg(if is_recording {
                                    SmoothCapPalette::tally_red_solid()
                                } else {
                                    SmoothCapPalette::spectrum_blue()
                                })
                                .hover(|s| {
                                    s.bg(if is_recording {
                                        SmoothCapPalette::tally_red()
                                    } else {
                                        SmoothCapPalette::spectrum_blue_hover()
                                    })
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_record(cx)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(9.0))
                                        .child(if is_recording {
                                            div()
                                                .flex_shrink_0()
                                                .size(px(10.0))
                                                .rounded(px(2.0))
                                                .bg(SmoothCapPalette::text_primary())
                                                .into_any_element()
                                        } else {
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(px(14.0))
                                                .rounded(px(999.0))
                                                .border_1()
                                                .border_color(SmoothCapPalette::text_primary())
                                                .child(
                                                    div()
                                                        .size(px(6.0))
                                                        .rounded(px(999.0))
                                                        .bg(SmoothCapPalette::text_primary()),
                                                )
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .text_size(px(13.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(SmoothCapPalette::text_primary())
                                                .child(rec_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(SmoothCapPalette::text_primary())
                                        .child(app.config.hotkeys.toggle_record.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id("btn-take-screenshot")
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(38.0))
                                .px(px(12.0))
                                .rounded(px(4.0))
                                .bg(SmoothCapPalette::control_bg())
                                .border_1()
                                .border_color(SmoothCapPalette::border_strong())
                                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                                .on_click(cx.listener(|this, _, _, cx| this.take_screenshot(cx)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            svg()
                                                .path(IconName::Camera.path())
                                                .flex_shrink_0()
                                                .size(px(14.0))
                                                .text_color(SmoothCapPalette::text_primary()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(SmoothCapPalette::text_primary())
                                                .child("화면 캡처"),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(SmoothCapPalette::text_muted())
                                        .child(app.config.hotkeys.screenshot.clone()),
                                ),
                        ),
                )
                .child(hairline_divider())
                .child(replay_section),
        )
}

fn inspector_row(label: &str, control: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .w_full()
        .gap(px(12.0))
        .child(
            div()
                .w(px(84.0))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(SmoothCapPalette::text_secondary())
                .child(label.to_string()),
        )
        .child(div().flex_1().child(control))
}

fn render_inspector_pane(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> impl IntoElement {
    let active_codec = app.controller.active_encoder_profile().codec;
    let (disp_w, disp_h, _) = app
        .capabilities
        .active_display_metrics(app.config.selected_source_id.as_deref());
    let (min_b, max_b) = app
        .config
        .effective_bitrate_bounds(disp_w, disp_h, active_codec);

    let display_control = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Select::new(&app.display_select).small()),
        )
        .child(
            div()
                .id("btn-refresh-displays")
                .cursor_pointer()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size(px(28.0))
                .rounded(px(4.0))
                .bg(SmoothCapPalette::control_bg())
                .border_1()
                .border_color(SmoothCapPalette::border_strong())
                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.refresh_displays(window, cx);
                }))
                .child(
                    svg()
                        .path(IconName::RefreshCw.path())
                        .flex_shrink_0()
                        .size(px(13.0))
                        .text_color(SmoothCapPalette::text_secondary()),
                ),
        )
        .into_any_element();

    let bitrate_control = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .child(Slider::new(&app.bitrate_slider).horizontal()),
        )
        .child(
            div()
                .w(px(64.0))
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(SmoothCapPalette::spectrum_blue_value())
                .child(format!("{} Mbps", app.config.bitrate_mbps)),
        )
        .child(
            div()
                .w(px(72.0))
                .flex()
                .justify_end()
                .text_size(px(11.0))
                .text_color(SmoothCapPalette::text_muted())
                .child(format!("{min_b}-{max_b} Mbps")),
        )
        .into_any_element();

    let encoder_control = div()
        .w_full()
        .child(Select::new(&app.encoder_select).small())
        .into_any_element();

    let mut video_group = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(inspector_row("모니터", display_control))
        .child(inspector_row("프레임레이트", render_fps_control(app, cx)))
        .child(inspector_row("해상도", render_resolution_control(app, cx)));

    if app.custom_res_open {
        video_group = video_group.child(render_custom_resolution_bar(app, cx));
    }

    video_group = video_group
        .child(inspector_row("비트레이트", bitrate_control))
        .child(inspector_row("비디오 인코더", encoder_control));

    let body = div()
        .flex()
        .flex_col()
        .flex_1()
        .p(px(16.0))
        .gap(px(14.0))
        .child(video_group)
        .child(hairline_divider())
        .child(render_audio_mixer(app, cx))
        .child(hairline_divider())
        .child(render_storage_row(app, cx));

    div()
        .flex()
        .flex_col()
        .flex_1()
        .h_full()
        .bg(SmoothCapPalette::panel_bg())
        .border_1()
        .border_color(SmoothCapPalette::border_seam())
        .child(panel_header("출력 및 오디오 설정", false))
        .child(body)
}

fn render_fps_control(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> AnyElement {
    let presets = [
        ("fps-60", FrameRatePreset::Fps60, "60 FPS"),
        ("fps-120", FrameRatePreset::Fps120, "120 FPS"),
        ("fps-240", FrameRatePreset::Fps240, "240 FPS"),
    ];

    let mut group = div()
        .flex()
        .w_full()
        .h(px(32.0))
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(SmoothCapPalette::border_strong())
        .bg(SmoothCapPalette::well_bg());

    for (idx, (id, preset, label)) in presets.into_iter().enumerate() {
        let active = app.config.fps == preset;
        let mut btn = div()
            .id(id)
            .cursor_pointer()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .bg(if active {
                SmoothCapPalette::spectrum_blue()
            } else {
                SmoothCapPalette::well_bg()
            })
            .hover(|s| {
                if active {
                    s.bg(SmoothCapPalette::spectrum_blue_hover())
                } else {
                    s.bg(SmoothCapPalette::control_bg())
                }
            })
            .text_color(if active {
                SmoothCapPalette::text_primary()
            } else {
                SmoothCapPalette::text_secondary()
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_fps(preset, window, cx);
            }))
            .child(label);
        if idx > 0 {
            btn = btn
                .border_l_1()
                .border_color(SmoothCapPalette::border_subtle());
        }
        group = group.child(btn);
    }

    if let FrameRatePreset::Custom(v) = app.config.fps {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().child(group))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(SmoothCapPalette::spectrum_blue_value())
                    .child(format!("{v} FPS")),
            )
            .into_any_element()
    } else {
        group.into_any_element()
    }
}

fn render_resolution_control(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> AnyElement {
    let presets = [
        ("res-native", ResolutionPreset::Native, "원본"),
        ("res-4k", ResolutionPreset::Uhd4K, "4K"),
        ("res-1440", ResolutionPreset::Qhd1440p, "1440p"),
        ("res-1080", ResolutionPreset::Fhd1080p, "1080p"),
    ];
    let is_custom = matches!(app.config.resolution, ResolutionPreset::Custom { .. });

    let mut group = div()
        .flex()
        .flex_1()
        .h(px(32.0))
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(SmoothCapPalette::border_strong())
        .bg(SmoothCapPalette::well_bg());

    for (idx, (id, preset, label)) in presets.into_iter().enumerate() {
        let active = app.config.resolution == preset;
        let mut btn = div()
            .id(id)
            .cursor_pointer()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .bg(if active {
                SmoothCapPalette::spectrum_blue()
            } else {
                SmoothCapPalette::well_bg()
            })
            .hover(|s| {
                if active {
                    s.bg(SmoothCapPalette::spectrum_blue_hover())
                } else {
                    s.bg(SmoothCapPalette::control_bg())
                }
            })
            .text_color(if active {
                SmoothCapPalette::text_primary()
            } else {
                SmoothCapPalette::text_secondary()
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_resolution(preset, window, cx);
            }))
            .child(label);
        if idx > 0 {
            btn = btn
                .border_l_1()
                .border_color(SmoothCapPalette::border_subtle());
        }
        group = group.child(btn);
    }

    let custom_label = match app.config.resolution {
        ResolutionPreset::Custom { width, height } => format!("{width}x{height}"),
        _ => "사용자 정의".to_string(),
    };

    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(group)
        .child(
            div()
                .id("btn-custom-res")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(4.0))
                .bg(if is_custom || app.custom_res_open {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::control_bg()
                })
                .border_1()
                .border_color(if is_custom || app.custom_res_open {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::border_strong()
                })
                .hover(|s| {
                    if is_custom || app.custom_res_open {
                        s.bg(SmoothCapPalette::spectrum_blue_hover())
                    } else {
                        s.bg(SmoothCapPalette::control_hover())
                    }
                })
                .text_size(px(11.5))
                .text_color(SmoothCapPalette::text_primary())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.custom_res_open = !this.custom_res_open;
                    cx.notify();
                }))
                .child(custom_label)
                .child(
                    svg()
                        .path(IconName::ChevronDown.path())
                        .flex_shrink_0()
                        .size(px(12.0))
                        .text_color(SmoothCapPalette::text_primary()),
                ),
        )
        .into_any_element()
}

fn render_custom_resolution_bar(
    app: &SmoothCapApp,
    cx: &mut Context<SmoothCapApp>,
) -> impl IntoElement {
    let extras = [
        ("cust-uwqhd", 3440u32, 1440u32, "3440x1440"),
        ("cust-suw", 5120u32, 1440u32, "5120x1440"),
        ("cust-1610", 2560u32, 1600u32, "2560x1600"),
        ("cust-720p", 1280u32, 720u32, "1280x720"),
        ("cust-8k", 7680u32, 4320u32, "7680x4320"),
    ];
    let mut row = div().flex().items_center().pl(px(96.0)).gap(px(5.0));

    for (id, w, h, label) in extras {
        let active = app.config.resolution
            == ResolutionPreset::Custom {
                width: w,
                height: h,
            };
        row = row.child(
            div()
                .id(id)
                .cursor_pointer()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .h(px(26.0))
                .rounded(px(3.0))
                .bg(if active {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::well_bg()
                })
                .border_1()
                .border_color(if active {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::border_subtle()
                })
                .hover(|s| {
                    if active {
                        s.bg(SmoothCapPalette::spectrum_blue_hover())
                    } else {
                        s.bg(SmoothCapPalette::control_bg())
                    }
                })
                .text_size(px(11.0))
                .text_color(if active {
                    SmoothCapPalette::text_primary()
                } else {
                    SmoothCapPalette::text_secondary()
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.custom_width = w;
                    this.custom_height = h;
                    this.set_resolution(
                        ResolutionPreset::Custom {
                            width: w,
                            height: h,
                        },
                        window,
                        cx,
                    );
                }))
                .child(label),
        );
    }
    row
}

fn render_audio_mixer(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> impl IntoElement {
    let sys_pct = (app.config.audio.system_volume * 100.0).round() as u32;
    let mic_pct = (app.config.audio.mic_volume * 100.0).round() as u32;
    let sys_muted = app.config.audio.system_muted;
    let mic_muted = app.config.audio.mic_muted;
    let sys_peak = if sys_muted {
        0.0
    } else {
        app.telemetry.system_audio_peak
    };
    let mic_peak = if mic_muted {
        0.0
    } else {
        app.telemetry.mic_audio_peak
    };

    let sys_row = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(138.0))
                .h(px(28.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .px(px(9.0))
                .rounded(px(4.0))
                .bg(SmoothCapPalette::well_bg())
                .border_1()
                .border_color(SmoothCapPalette::border_subtle())
                .text_size(px(11.5))
                .text_color(SmoothCapPalette::text_muted())
                .child("기본 시스템 출력"),
        )
        .child(
            div()
                .id("btn-sys-mute")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(28.0))
                .rounded(px(4.0))
                .bg(if sys_muted {
                    SmoothCapPalette::tally_red_bg()
                } else {
                    SmoothCapPalette::control_bg()
                })
                .border_1()
                .border_color(if sys_muted {
                    SmoothCapPalette::tally_red()
                } else {
                    SmoothCapPalette::border_strong()
                })
                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_system_mute(cx)))
                .child(
                    svg()
                        .path(if sys_muted {
                            IconName::VolumeX.path()
                        } else {
                            IconName::Volume2.path()
                        })
                        .flex_shrink_0()
                        .size(px(13.0))
                        .text_color(if sys_muted {
                            SmoothCapPalette::tally_red()
                        } else {
                            SmoothCapPalette::text_primary()
                        }),
                ),
        )
        .child(
            div()
                .flex_1()
                .child(Slider::new(&app.system_vol_slider).horizontal()),
        )
        .child(
            div()
                .w(px(36.0))
                .flex()
                .justify_end()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if sys_muted {
                    SmoothCapPalette::text_muted()
                } else {
                    SmoothCapPalette::spectrum_blue_value()
                })
                .child(format!("{sys_pct}%")),
        )
        .child(render_led_meter(sys_peak))
        .into_any_element();

    let mic_row = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(138.0))
                .flex_shrink_0()
                .child(Select::new(&app.mic_select).small()),
        )
        .child(
            div()
                .id("btn-mic-mute")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(28.0))
                .rounded(px(4.0))
                .bg(if mic_muted {
                    SmoothCapPalette::tally_red_bg()
                } else {
                    SmoothCapPalette::control_bg()
                })
                .border_1()
                .border_color(if mic_muted {
                    SmoothCapPalette::tally_red()
                } else {
                    SmoothCapPalette::border_strong()
                })
                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_mic_mute(cx)))
                .child(
                    svg()
                        .path(if mic_muted {
                            IconName::MicOff.path()
                        } else {
                            IconName::Mic.path()
                        })
                        .flex_shrink_0()
                        .size(px(13.0))
                        .text_color(if mic_muted {
                            SmoothCapPalette::tally_red()
                        } else {
                            SmoothCapPalette::text_primary()
                        }),
                ),
        )
        .child(
            div()
                .flex_1()
                .child(Slider::new(&app.mic_vol_slider).horizontal()),
        )
        .child(
            div()
                .w(px(36.0))
                .flex()
                .justify_end()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if mic_muted {
                    SmoothCapPalette::text_muted()
                } else {
                    SmoothCapPalette::spectrum_blue_value()
                })
                .child(format!("{mic_pct}%")),
        )
        .child(render_led_meter(mic_peak))
        .into_any_element();

    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(inspector_row("시스템 소리", sys_row))
        .child(inspector_row("마이크", mic_row))
}

fn render_led_meter(peak: f32) -> impl IntoElement {
    let clamped = peak.clamp(0.0, 1.0);
    let segments = 12usize;
    let lit = (clamped * segments as f32).ceil() as usize;

    let mut meter = div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .px(px(3.0))
        .py(px(3.0))
        .rounded(px(2.0))
        .bg(SmoothCapPalette::well_bg())
        .border_1()
        .border_color(SmoothCapPalette::border_subtle());

    for idx in 0..segments {
        let on = idx < lit;
        let color = if !on {
            SmoothCapPalette::meter_off()
        } else if idx >= 10 {
            SmoothCapPalette::tally_red()
        } else if idx >= 8 {
            SmoothCapPalette::meter_amber()
        } else {
            SmoothCapPalette::meter_green()
        };
        meter = meter.child(div().w(px(3.0)).h(px(10.0)).rounded(px(1.0)).bg(color));
    }
    meter
}

fn format_display_path(path: &std::path::Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from)
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return if rel.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rel.display())
        };
    }
    path.to_string_lossy().into_owned()
}

fn render_storage_row(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> impl IntoElement {
    let path_str = format_display_path(&app.config.output_dir);

    let control = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .h(px(30.0))
                .px(px(9.0))
                .rounded(px(3.0))
                .bg(SmoothCapPalette::well_bg())
                .border_1()
                .border_color(SmoothCapPalette::border_strong())
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(SmoothCapPalette::text_primary())
                        .child(path_str),
                ),
        )
        .child(
            div()
                .id("btn-pick-folder")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(3.0))
                .bg(SmoothCapPalette::control_bg())
                .border_1()
                .border_color(SmoothCapPalette::border_strong())
                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                .on_click(cx.listener(|this, _, _, cx| this.pick_output_directory(cx)))
                .child(
                    svg()
                        .path(IconName::FolderOpen.path())
                        .flex_shrink_0()
                        .size(px(13.0))
                        .text_color(SmoothCapPalette::text_primary()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(SmoothCapPalette::text_primary())
                        .child("변경"),
                ),
        )
        .child(
            div()
                .id("btn-open-folder-main")
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(3.0))
                .bg(SmoothCapPalette::control_bg())
                .border_1()
                .border_color(SmoothCapPalette::border_strong())
                .hover(|s| s.bg(SmoothCapPalette::control_hover()))
                .on_click(cx.listener(|this, _, _, cx| this.open_output_folder(cx)))
                .child(
                    svg()
                        .path(IconName::Folder.path())
                        .flex_shrink_0()
                        .size(px(13.0))
                        .text_color(SmoothCapPalette::text_secondary()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(SmoothCapPalette::text_primary())
                        .child("열기"),
                ),
        )
        .into_any_element();

    inspector_row("저장 위치", control)
}
