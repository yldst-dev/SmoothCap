use crate::state::SmoothCapApp;
use crate::theme::SmoothCapPalette;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use smoothcap_domain::{AudioTrackMode, FramePacingMode, FrameRatePreset, RateControlMode};

fn pref_row(label: &str, control: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .w_full()
        .py(px(12.0))
        .gap(px(16.0))
        .border_b_1()
        .border_color(SmoothCapPalette::border_subtle())
        .child(
            div()
                .w(px(136.0))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(SmoothCapPalette::text_secondary())
                .child(label.to_string()),
        )
        .child(div().flex_1().child(control))
}

pub fn render(app: &SmoothCapApp, cx: &mut Context<SmoothCapApp>) -> AnyElement {
    let entity_hook = cx.entity().clone();
    let entity_cursor = cx.entity().clone();

    let mut capture_modes = div().flex().flex_wrap().items_center().gap(px(6.0));
    for (idx, mode) in app
        .capabilities
        .available_capture_modes
        .iter()
        .copied()
        .enumerate()
    {
        let active = app.config.capture_mode == mode;
        capture_modes = capture_modes.child(
            div()
                .id(("cap-mode", idx))
                .cursor_pointer()
                .h(px(28.0))
                .flex()
                .items_center()
                .px(px(10.0))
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
                    SmoothCapPalette::border_strong()
                })
                .hover(|s| {
                    if active {
                        s.bg(SmoothCapPalette::spectrum_blue_hover())
                    } else {
                        s.bg(SmoothCapPalette::control_bg())
                    }
                })
                .text_size(px(11.5))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_capture_mode(mode, cx);
                }))
                .child(mode.display_label()),
        );
    }

    let capture_control = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(capture_modes)
        .child(
            Switch::new("low-level-hook-switch")
                .small()
                .checked(app.config.allow_low_level_hook)
                .label("저수준 게임 후킹 허용")
                .on_click(move |checked, _, cx| {
                    let val = *checked;
                    entity_hook.update(cx, |this, cx| {
                        this.set_allow_low_level_hook(val, cx);
                    });
                }),
        )
        .into_any_element();

    let custom_fps_list = [30u32, 60, 120, 144, 165, 240, 360];
    let mut fps_group = div()
        .flex()
        .h(px(30.0))
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(SmoothCapPalette::border_strong())
        .bg(SmoothCapPalette::well_bg());

    for (idx, fps) in custom_fps_list.into_iter().enumerate() {
        let active = app.config.fps.fps() == fps;
        let preset = match fps {
            60 => FrameRatePreset::Fps60,
            120 => FrameRatePreset::Fps120,
            240 => FrameRatePreset::Fps240,
            v => FrameRatePreset::Custom(v),
        };
        let mut cell = div()
            .id(("adv-fps", fps as usize))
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
            .text_size(px(11.5))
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
                this.set_fps(preset, window, cx);
            }))
            .child(format!("{fps} Hz"));
        if idx > 0 {
            cell = cell
                .border_l_1()
                .border_color(SmoothCapPalette::border_subtle());
        }
        fps_group = fps_group.child(cell);
    }

    let rate_controls = [
        ("rc-vbr", RateControlMode::Vbr, "VBR"),
        ("rc-cbr", RateControlMode::Cbr, "CBR"),
        ("rc-cqp", RateControlMode::Cqp(18), "CQP 18"),
    ];
    let mut rc_group = div()
        .flex()
        .w(px(240.0))
        .h(px(30.0))
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(SmoothCapPalette::border_strong())
        .bg(SmoothCapPalette::well_bg());

    for (idx, (id, mode, label)) in rate_controls.into_iter().enumerate() {
        let active = app.config.rate_control == mode;
        let mut cell = div()
            .id(id)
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
            .text_size(px(11.5))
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
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_rate_control(mode, cx);
            }))
            .child(label);
        if idx > 0 {
            cell = cell
                .border_l_1()
                .border_color(SmoothCapPalette::border_subtle());
        }
        rc_group = rc_group.child(cell);
    }

    let is_cfr = app.config.pacing_mode == FramePacingMode::ConstantFrameRate;
    let pacing_group = div()
        .flex()
        .w(px(180.0))
        .h(px(30.0))
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(SmoothCapPalette::border_strong())
        .bg(SmoothCapPalette::well_bg())
        .child(
            div()
                .id("pacing-cfr")
                .cursor_pointer()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .h_full()
                .bg(if is_cfr {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::well_bg()
                })
                .hover(|s| {
                    if is_cfr {
                        s.bg(SmoothCapPalette::spectrum_blue_hover())
                    } else {
                        s.bg(SmoothCapPalette::control_bg())
                    }
                })
                .text_size(px(11.5))
                .font_weight(if is_cfr {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if is_cfr {
                    SmoothCapPalette::text_primary()
                } else {
                    SmoothCapPalette::text_secondary()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_pacing_mode(FramePacingMode::ConstantFrameRate, cx);
                }))
                .child("CFR"),
        )
        .child(
            div()
                .id("pacing-vfr")
                .cursor_pointer()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .h_full()
                .border_l_1()
                .border_color(SmoothCapPalette::border_subtle())
                .bg(if !is_cfr {
                    SmoothCapPalette::spectrum_blue()
                } else {
                    SmoothCapPalette::well_bg()
                })
                .hover(|s| {
                    if !is_cfr {
                        s.bg(SmoothCapPalette::spectrum_blue_hover())
                    } else {
                        s.bg(SmoothCapPalette::control_bg())
                    }
                })
                .text_size(px(11.5))
                .font_weight(if !is_cfr {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if !is_cfr {
                    SmoothCapPalette::text_primary()
                } else {
                    SmoothCapPalette::text_secondary()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_pacing_mode(FramePacingMode::VariableFrameRate, cx);
                }))
                .child("VFR"),
        );

    let rc_and_pacing = div()
        .flex()
        .items_center()
        .gap(px(20.0))
        .child(rc_group)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(SmoothCapPalette::text_secondary())
                        .child("프레임 페이싱"),
                )
                .child(pacing_group),
        )
        .into_any_element();

    let is_separate_audio = app.config.audio.track_mode == AudioTrackMode::SeparateGameAndMic;
    let audio_and_cursor = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .w(px(320.0))
                .h(px(30.0))
                .rounded(px(4.0))
                .overflow_hidden()
                .border_1()
                .border_color(SmoothCapPalette::border_strong())
                .bg(SmoothCapPalette::well_bg())
                .child(
                    div()
                        .id("audio-separate")
                        .cursor_pointer()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h_full()
                        .bg(if is_separate_audio {
                            SmoothCapPalette::spectrum_blue()
                        } else {
                            SmoothCapPalette::well_bg()
                        })
                        .hover(|s| {
                            if is_separate_audio {
                                s.bg(SmoothCapPalette::spectrum_blue_hover())
                            } else {
                                s.bg(SmoothCapPalette::control_bg())
                            }
                        })
                        .text_size(px(11.5))
                        .font_weight(if is_separate_audio {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_separate_audio {
                            SmoothCapPalette::text_primary()
                        } else {
                            SmoothCapPalette::text_secondary()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_audio_track_mode(AudioTrackMode::SeparateGameAndMic, cx);
                        }))
                        .child("트랙 분리 (Mix / 시스템 / 마이크)"),
                )
                .child(
                    div()
                        .id("audio-mixed")
                        .cursor_pointer()
                        .w(px(96.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .h_full()
                        .border_l_1()
                        .border_color(SmoothCapPalette::border_subtle())
                        .bg(if !is_separate_audio {
                            SmoothCapPalette::spectrum_blue()
                        } else {
                            SmoothCapPalette::well_bg()
                        })
                        .hover(|s| {
                            if !is_separate_audio {
                                s.bg(SmoothCapPalette::spectrum_blue_hover())
                            } else {
                                s.bg(SmoothCapPalette::control_bg())
                            }
                        })
                        .text_size(px(11.5))
                        .font_weight(if !is_separate_audio {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if !is_separate_audio {
                            SmoothCapPalette::text_primary()
                        } else {
                            SmoothCapPalette::text_secondary()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_audio_track_mode(AudioTrackMode::MixedOnly, cx);
                        }))
                        .child("단일 통합"),
                ),
        )
        .child(
            Switch::new("capture-cursor-switch")
                .small()
                .checked(app.config.capture_cursor)
                .label("마우스 커서 녹화")
                .on_click(move |checked, _, cx| {
                    let val = *checked;
                    entity_cursor.update(cx, |this, cx| {
                        this.set_capture_cursor(val, cx);
                    });
                }),
        )
        .into_any_element();

    let dur_secs = app.config.replay.duration_secs;
    let dur_label = if dur_secs >= 60 {
        format!("{}분 {}초", dur_secs / 60, dur_secs % 60)
    } else {
        format!("{dur_secs}초")
    };
    let replay_slider_control = div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .flex_1()
                .child(Slider::new(&app.replay_duration_slider).horizontal()),
        )
        .child(
            div()
                .w(px(72.0))
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(SmoothCapPalette::spectrum_blue_value())
                .child(dur_label),
        )
        .into_any_element();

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
                .h(px(28.0))
                .px(px(12.0))
                .bg(SmoothCapPalette::panel_header_bg())
                .border_b_1()
                .border_color(SmoothCapPalette::border_seam())
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(SmoothCapPalette::text_primary())
                        .child("환경설정"),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .px(px(20.0))
                .py(px(6.0))
                .child(pref_row("캡처 엔진", capture_control))
                .child(pref_row("사용자 정의 FPS", fps_group.into_any_element()))
                .child(pref_row("레이트 컨트롤", rc_and_pacing))
                .child(pref_row("오디오 트랙", audio_and_cursor))
                .child(pref_row("리플레이 보관 길이", replay_slider_control)),
        )
        .into_any_element()
}
