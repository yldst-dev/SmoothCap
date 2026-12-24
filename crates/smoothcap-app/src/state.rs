use crate::theme::SmoothCapPalette;
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{IndexPath, Theme, ThemeMode};
use gpui_kit::{App, AppContext as _, Context, Entity, PathPromptOptions, Subscription, Window};
use smoothcap_domain::{
    AppConfig, AudioTrackMode, CaptureBackendKind, ClipMetadata, DetectedGame, FramePacingMode,
    FrameRatePreset, HardwareCapabilities, HotkeyCommand, RateControlMode, RecordingState,
    ResolutionPreset, TelemetrySnapshot, TrayCommand, TrayStatus,
};
use smoothcap_engine::{EngineEvent, RecorderController};
use smoothcap_platform::StatusBarService;
use smoothcap_platform::hotkeys::HotkeyService;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Record,
    Library,
    Settings,
}

pub struct SmoothCapApp {
    pub controller: Arc<RecorderController>,
    pub hotkeys: HotkeyService,
    pub status_bar: StatusBarService,
    pub last_tray_status: Option<TrayStatus>,
    pub active_tab: ActiveTab,
    pub capabilities: HardwareCapabilities,
    pub config: AppConfig,
    pub state: RecordingState,
    pub telemetry: TelemetrySnapshot,
    pub detected_game: Option<DetectedGame>,
    pub clips: Vec<ClipMetadata>,
    pub replay_armed: bool,
    pub custom_res_open: bool,
    pub custom_width: u32,
    pub custom_height: u32,
    pub toast_message: Option<String>,
    pub toast_expires_at: Option<Instant>,
    pub bitrate_slider: Entity<SliderState>,
    pub system_vol_slider: Entity<SliderState>,
    pub mic_vol_slider: Entity<SliderState>,
    pub replay_duration_slider: Entity<SliderState>,
    pub display_select: Entity<SelectState<SearchableVec<String>>>,
    pub displays_sync_needed: bool,
    pub encoder_select: Entity<SelectState<SearchableVec<String>>>,
    pub mic_select: Entity<SelectState<SearchableVec<String>>>,
    _subscriptions: Vec<Subscription>,
}

impl SmoothCapApp {
    pub fn new(
        controller: Arc<RecorderController>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Theme::change(ThemeMode::Dark, Some(window), cx);
        crate::theme::apply_adobe_theme(cx);

        let capabilities = controller.capabilities();
        let config = controller.config();
        let state = controller.state();
        let telemetry = controller.telemetry();
        let detected_game = controller.detected_game();
        let clips = controller.clips();
        let replay_armed = controller.is_replay_armed();
        let hotkeys = HotkeyService::start(&config.hotkeys);
        let status_bar = StatusBarService::install(crate::assets::APP_ICON_PNG_BYTES);

        let active_codec = controller.active_encoder_profile().codec;
        let (disp_w, disp_h, _) =
            capabilities.active_display_metrics(config.selected_source_id.as_deref());
        let (min_b, max_b) = config.effective_bitrate_bounds(disp_w, disp_h, active_codec);

        let bitrate_slider = cx.new(|_| {
            SliderState::new()
                .min(min_b as f32)
                .max(max_b as f32)
                .step(1.0)
                .default_value(config.bitrate_mbps as f32)
        });

        let system_vol_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value((config.audio.system_volume * 100.0).round())
        });

        let mic_vol_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value((config.audio.mic_volume * 100.0).round())
        });

        let replay_duration_slider = cx.new(|_| {
            SliderState::new()
                .min(15.0)
                .max(1200.0)
                .step(15.0)
                .default_value(config.replay.duration_secs as f32)
        });

        let display_names = display_source_titles(&capabilities);
        let selected_disp_idx =
            selected_display_index(&capabilities, config.selected_source_id.as_deref());
        let display_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(display_names),
                Some(IndexPath::new(selected_disp_idx)),
                window,
                cx,
            )
        });

        let encoder_names: Vec<String> = capabilities
            .available_encoders
            .iter()
            .map(|e| e.display_name.clone())
            .collect();
        let selected_enc_idx = capabilities
            .available_encoders
            .iter()
            .position(|e| e.id == config.encoder_id)
            .unwrap_or(0);
        let encoder_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(encoder_names),
                Some(IndexPath::new(selected_enc_idx)),
                window,
                cx,
            )
        });

        let mic_names: Vec<String> = capabilities
            .mic_devices
            .iter()
            .map(|m| m.name.clone())
            .collect();
        let selected_mic_idx = capabilities
            .mic_devices
            .iter()
            .position(|m| Some(&m.id) == config.audio.mic_device_id.as_ref())
            .unwrap_or(0);
        let mic_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(mic_names),
                Some(IndexPath::new(selected_mic_idx)),
                window,
                cx,
            )
        });

        let mut subscriptions = Vec::new();

        subscriptions.push(
            cx.subscribe(&bitrate_slider, |this, _, event: &SliderEvent, cx| {
                let (val, persist) = match event {
                    SliderEvent::Change(v) => (v.end().round() as u32, false),
                    SliderEvent::Release(v) => (v.end().round() as u32, true),
                };
                if this.config.bitrate_mbps != val || persist {
                    let res = if persist {
                        this.controller.update_config(|c| c.bitrate_mbps = val)
                    } else {
                        this.controller
                            .update_config_ephemeral(|c| c.bitrate_mbps = val)
                    };
                    if res.is_ok() {
                        this.config = this.controller.config();
                        cx.notify();
                    }
                }
            }),
        );

        subscriptions.push(
            cx.subscribe(&system_vol_slider, |this, _, event: &SliderEvent, cx| {
                let (pct, persist) = match event {
                    SliderEvent::Change(v) => (v.end(), false),
                    SliderEvent::Release(v) => (v.end(), true),
                };
                let vol = (pct / 100.0).clamp(0.0, 1.0);
                if (this.config.audio.system_volume - vol).abs() > 0.005 || persist {
                    let mutate = |c: &mut AppConfig| {
                        c.audio.system_volume = vol;
                        if vol > 0.0 {
                            c.audio.system_muted = false;
                        }
                    };
                    let res = if persist {
                        this.controller.update_config(mutate)
                    } else {
                        this.controller.update_config_ephemeral(mutate)
                    };
                    if res.is_ok() {
                        this.config = this.controller.config();
                        cx.notify();
                    }
                }
            }),
        );

        subscriptions.push(
            cx.subscribe(&mic_vol_slider, |this, _, event: &SliderEvent, cx| {
                let (pct, persist) = match event {
                    SliderEvent::Change(v) => (v.end(), false),
                    SliderEvent::Release(v) => (v.end(), true),
                };
                let vol = (pct / 100.0).clamp(0.0, 1.0);
                if (this.config.audio.mic_volume - vol).abs() > 0.005 || persist {
                    let mutate = |c: &mut AppConfig| {
                        c.audio.mic_volume = vol;
                        if vol > 0.0 {
                            c.audio.mic_muted = false;
                        }
                    };
                    let res = if persist {
                        this.controller.update_config(mutate)
                    } else {
                        this.controller.update_config_ephemeral(mutate)
                    };
                    if res.is_ok() {
                        this.config = this.controller.config();
                        cx.notify();
                    }
                }
            }),
        );

        subscriptions.push(cx.subscribe(
            &replay_duration_slider,
            |this, _, event: &SliderEvent, cx| {
                let (secs, persist) = match event {
                    SliderEvent::Change(v) => (v.end().round() as u32, false),
                    SliderEvent::Release(v) => (v.end().round() as u32, true),
                };
                if this.config.replay.duration_secs != secs || persist {
                    let res = if persist {
                        this.controller
                            .update_config(|c| c.replay.duration_secs = secs)
                    } else {
                        this.controller
                            .update_config_ephemeral(|c| c.replay.duration_secs = secs)
                    };
                    if res.is_ok() {
                        this.config = this.controller.config();
                        cx.notify();
                    }
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &display_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<String>>, window, cx| {
                if let SelectEvent::Confirm(Some(display_title)) = event {
                    if matches!(
                        this.state,
                        RecordingState::Recording { .. } | RecordingState::Preparing
                    ) {
                        this.sync_display_select(window, cx);
                        this.set_toast("녹화 중에는 모니터를 변경할 수 없습니다");
                        cx.notify();
                        return;
                    }
                    if let Some(source) = this
                        .capabilities
                        .available_sources
                        .iter()
                        .find(|s| s.is_display && &s.title == display_title)
                        .cloned()
                        && this
                            .controller
                            .update_config(|c| c.selected_source_id = Some(source.id.clone()))
                            .is_ok()
                    {
                        this.config = this.controller.config();
                        this.sync_bitrate_slider_bounds(window, cx);
                        cx.notify();
                    }
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &encoder_select,
            window,
            |this, _, event: &SelectEvent<SearchableVec<String>>, window, cx| {
                if let SelectEvent::Confirm(Some(display_name)) = event
                    && let Some(profile) = this
                        .capabilities
                        .available_encoders
                        .iter()
                        .find(|e| &e.display_name == display_name)
                        .cloned()
                    && this
                        .controller
                        .update_config(|c| c.encoder_id = profile.id.clone())
                        .is_ok()
                {
                    this.config = this.controller.config();
                    this.sync_bitrate_slider_bounds(window, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe(
            &mic_select,
            |this, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                if let SelectEvent::Confirm(Some(mic_name)) = event
                    && let Some(mic) = this
                        .capabilities
                        .mic_devices
                        .iter()
                        .find(|m| &m.name == mic_name)
                        .cloned()
                    && this
                        .controller
                        .update_config(|c| {
                            c.audio.mic_device_id = Some(mic.id.clone());
                            c.audio.mic_device_name = mic.name.clone();
                        })
                        .is_ok()
                {
                    this.config = this.controller.config();
                    cx.notify();
                }
            },
        ));

        let (cw, ch) = match config.resolution {
            ResolutionPreset::Custom { width, height } => (width, height),
            _ => (3440, 1440),
        };

        cx.spawn(async move |weak, cx| {
            let mut tick_count: u64 = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(66))
                    .await;
                tick_count = tick_count.wrapping_add(1);
                let alive = weak
                    .update(cx, |this, cx| {
                        this.poll_runtime_state(tick_count, cx);
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        Self {
            controller,
            hotkeys,
            status_bar,
            last_tray_status: None,
            active_tab: ActiveTab::Record,
            capabilities,
            config,
            state,
            telemetry,
            detected_game,
            clips,
            replay_armed,
            custom_res_open: false,
            custom_width: cw,
            custom_height: ch,
            toast_message: None,
            toast_expires_at: None,
            bitrate_slider,
            system_vol_slider,
            mic_vol_slider,
            replay_duration_slider,
            display_select,
            displays_sync_needed: false,
            encoder_select,
            mic_select,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast_message = Some(msg.into());
        self.toast_expires_at = Some(Instant::now() + Duration::from_secs(4));
    }

    pub fn set_error_toast(&mut self, msg: impl Into<String>) {
        self.toast_message = Some(msg.into());
        self.toast_expires_at = Some(Instant::now() + Duration::from_secs(6));
    }

    fn poll_runtime_state(&mut self, tick_count: u64, cx: &mut Context<Self>) {
        let mut dirty = false;

        if let Some(expires_at) = self.toast_expires_at
            && Instant::now() >= expires_at
        {
            self.toast_message = None;
            self.toast_expires_at = None;
            dirty = true;
        }

        for cmd in self.hotkeys.poll_commands() {
            match cmd {
                HotkeyCommand::ToggleRecord => self.toggle_record(cx),
                HotkeyCommand::SaveReplay => self.save_replay(cx),
                HotkeyCommand::TakeScreenshot => self.take_screenshot(cx),
            }
            dirty = true;
        }

        for cmd in self.status_bar.poll_commands() {
            match cmd {
                TrayCommand::ToggleRecord => self.toggle_record(cx),
                TrayCommand::TakeScreenshot => self.take_screenshot(cx),
                TrayCommand::SaveReplay => self.save_replay(cx),
                TrayCommand::ToggleReplayBuffer => {
                    let next = !self.replay_armed;
                    self.set_replay_armed(next, cx);
                }
                TrayCommand::OpenOutputFolder => self.open_output_folder(cx),
                TrayCommand::ShowWindow => self.bring_window_to_front(cx),
                TrayCommand::Quit => cx.quit(),
            }
            dirty = true;
        }

        for ev in self.controller.drain_events() {
            match ev {
                EngineEvent::RecordingStarted(_) => {
                    self.set_toast("녹화 시작됨");
                }
                EngineEvent::RecordingStopped(p) => {
                    self.set_toast(format!("저장 완료: {}", short_name(&p)));
                }
                EngineEvent::ReplaySaved(p) => {
                    self.set_toast(format!("리플레이 저장: {}", short_name(&p)));
                }
                EngineEvent::ScreenshotSaved(p) => {
                    self.set_toast(format!("스크린샷 저장: {}", short_name(&p)));
                }
                EngineEvent::ToastMessage(m) => {
                    self.set_toast(m);
                }
                EngineEvent::Error(e) => {
                    self.set_error_toast(format!("오류: {e}"));
                }
                EngineEvent::LibraryUpdated(list) => {
                    self.clips = list;
                }
            }
            dirty = true;
        }

        let next_telemetry = self.controller.telemetry();
        let peaks_changed =
            (next_telemetry.system_audio_peak - self.telemetry.system_audio_peak).abs() > 0.015
                || (next_telemetry.mic_audio_peak - self.telemetry.mic_audio_peak).abs() > 0.015;

        if peaks_changed && self.active_tab == ActiveTab::Record {
            self.telemetry.system_audio_peak = next_telemetry.system_audio_peak;
            self.telemetry.mic_audio_peak = next_telemetry.mic_audio_peak;
            dirty = true;
        }

        if tick_count.is_multiple_of(15) || dirty {
            let next_state = self.controller.state();
            let next_game = self.controller.detected_game();
            let next_caps = self.controller.capabilities();
            let next_replay = self.controller.is_replay_armed();
            let is_recording = matches!(next_state, RecordingState::Recording { .. });

            let sources_changed =
                next_caps.available_sources != self.capabilities.available_sources;
            let status_changed = is_recording
                || next_state != self.state
                || next_game != self.detected_game
                || next_caps.permissions != self.capabilities.permissions
                || sources_changed
                || next_replay != self.replay_armed
                || next_telemetry.disk_free_bytes != self.telemetry.disk_free_bytes
                || next_telemetry.replay_buffer_bytes != self.telemetry.replay_buffer_bytes;

            if status_changed || dirty {
                self.state = next_state;
                self.telemetry = next_telemetry;
                self.detected_game = next_game;
                self.capabilities = next_caps;
                if sources_changed {
                    self.config = self.controller.config();
                    self.displays_sync_needed = true;
                }
                self.replay_armed = next_replay;
                dirty = true;
            }
        }

        if dirty {
            self.sync_system_top_bar(cx);
            cx.notify();
        } else if self.last_tray_status.is_none() {
            self.sync_system_top_bar(cx);
        }
    }

    pub fn select_tab(&mut self, tab: ActiveTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        if tab == ActiveTab::Library {
            self.controller.refresh_library();
            self.clips = self.controller.clips();
        }
        cx.notify();
    }

    pub fn bring_window_to_front(&mut self, cx: &mut Context<Self>) {
        cx.activate(true);
        for handle in cx.windows() {
            let _ = handle.update(cx, |_, window, _| {
                window.activate_window();
            });
        }
    }

    fn current_tray_status(&self) -> TrayStatus {
        let (timecode, _) = self.recording_timecode();
        TrayStatus {
            is_recording: matches!(self.state, RecordingState::Recording { .. }),
            is_preparing: matches!(self.state, RecordingState::Preparing),
            timecode,
            replay_armed: self.replay_armed,
            replay_duration_secs: self.config.replay.duration_secs,
        }
    }

    fn sync_system_top_bar(&mut self, cx: &mut Context<Self>) {
        if !cfg!(target_os = "macos") {
            return;
        }
        let next = self.current_tray_status();
        let menu_changed = self.last_tray_status.as_ref().is_none_or(|prev| {
            prev.is_recording != next.is_recording
                || prev.is_preparing != next.is_preparing
                || prev.replay_armed != next.replay_armed
                || prev.replay_duration_secs != next.replay_duration_secs
        });
        if self.last_tray_status.as_ref() != Some(&next) {
            self.status_bar.update(&next);
            if menu_changed {
                crate::menus::sync_app_menus(&next, cx);
            }
            self.last_tray_status = Some(next);
        }
    }

    pub fn sync_display_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.displays_sync_needed = false;
        let titles = display_source_titles(&self.capabilities);
        let idx = selected_display_index(
            &self.capabilities,
            self.config.selected_source_id.as_deref(),
        );
        self.display_select.update(cx, |sel, cx| {
            sel.set_items(SearchableVec::new(titles), window, cx);
            sel.set_selected_index(Some(IndexPath::new(idx)), window, cx);
        });
        self.sync_bitrate_slider_bounds(window, cx);
    }

    pub fn refresh_displays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let displays = self.controller.refresh_displays();
        self.capabilities = self.controller.capabilities();
        self.config = self.controller.config();
        self.sync_display_select(window, cx);
        let count = displays.iter().filter(|s| s.is_display).count();
        self.set_toast(format!("모니터 목록을 새로고침했습니다 ({count}개)"));
        cx.notify();
    }

    pub fn sync_bitrate_slider_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let codec = self.controller.active_encoder_profile().codec;
        let (disp_w, disp_h, _) = self
            .capabilities
            .active_display_metrics(self.config.selected_source_id.as_deref());
        let (min_b, max_b) = self.config.effective_bitrate_bounds(disp_w, disp_h, codec);
        let current = self.config.bitrate_mbps.clamp(min_b, max_b);
        self.bitrate_slider.update(cx, |s, cx| {
            s.set_min(min_b as f32, window, cx);
            s.set_max(max_b as f32, window, cx);
            s.set_value(current as f32, window, cx);
        });
    }

    pub fn set_fps(
        &mut self,
        preset: FrameRatePreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.controller.update_config(|c| c.fps = preset).is_ok() {
            self.config = self.controller.config();
            self.sync_bitrate_slider_bounds(window, cx);
            cx.notify();
        }
    }

    pub fn set_resolution(
        &mut self,
        preset: ResolutionPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .controller
            .update_config(|c| c.resolution = preset)
            .is_ok()
        {
            self.config = self.controller.config();
            self.custom_res_open = false;
            self.sync_bitrate_slider_bounds(window, cx);
            cx.notify();
        }
    }

    pub fn toggle_record(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, RecordingState::Preparing) {
            return;
        }
        if !matches!(self.state, RecordingState::Recording { .. }) {
            self.state = RecordingState::Preparing;
            cx.notify();
        }
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.toggle_recording() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("오류: {e}"));
                }
                this.state = this.controller.state();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn save_replay(&mut self, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.save_instant_replay() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("오류: {e}"));
                }
                this.replay_armed = this.controller.is_replay_armed();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn take_screenshot(&mut self, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.take_screenshot() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("오류: {e}"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_system_mute(&mut self, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.audio.system_muted = !c.audio.system_muted)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn toggle_mic_mute(&mut self, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.audio.mic_muted = !c.audio.mic_muted)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn pick_output_directory(&mut self, cx: &mut Context<Self>) {
        if cfg!(windows) {
            let controller = Arc::clone(&self.controller);
            cx.spawn(async move |weak, cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { controller.pick_output_folder_native() })
                    .await;
                let _ = weak.update(cx, |this, cx| match picked {
                    Some(Ok(Some(selected))) => this.apply_output_directory(selected, cx),
                    Some(Err(e)) => {
                        this.set_error_toast(format!("폴더 선택 오류: {e}"));
                        cx.notify();
                    }
                    _ => {}
                });
            })
            .detach();
            return;
        }

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("저장 폴더 선택".into()),
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(selected) = paths.into_iter().next()
            {
                let _ = weak.update(cx, |this, cx| {
                    this.apply_output_directory(selected, cx);
                });
            }
        })
        .detach();
    }

    fn apply_output_directory(&mut self, selected: PathBuf, cx: &mut Context<Self>) {
        if let Err(e) = self
            .controller
            .update_config(|c| c.output_dir = selected.clone())
        {
            self.set_error_toast(format!("경로 오류: {e}"));
        } else {
            self.config = self.controller.config();
            self.clips = self.controller.clips();
            self.set_toast("저장 폴더가 변경되었습니다");
        }
        cx.notify();
    }

    pub fn open_output_folder(&mut self, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.open_output_folder() })
                .await;
            if let Err(e) = result {
                let _ = weak.update(cx, |this, cx| {
                    this.set_error_toast(format!("폴더 열기 오류: {e}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn set_replay_duration(&mut self, secs: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.replay.duration_secs = secs)
            .is_ok()
        {
            self.config = self.controller.config();
            self.replay_duration_slider.update(cx, |s, cx| {
                s.set_value(secs as f32, window, cx);
            });
            cx.notify();
        }
    }

    pub fn set_replay_armed(&mut self, armed: bool, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.set_replay_armed(armed) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("오류: {e}"));
                }
                this.config = this.controller.config();
                this.replay_armed = this.controller.is_replay_armed();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_capture_mode(&mut self, mode: CaptureBackendKind, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.capture_mode = mode)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn set_allow_low_level_hook(&mut self, allow: bool, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.allow_low_level_hook = allow)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn set_rate_control(&mut self, rc: RateControlMode, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.rate_control = rc)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn set_pacing_mode(&mut self, pacing: FramePacingMode, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.pacing_mode = pacing)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn set_audio_track_mode(&mut self, mode: AudioTrackMode, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.audio.track_mode = mode)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn set_capture_cursor(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self
            .controller
            .update_config(|c| c.capture_cursor = enabled)
            .is_ok()
        {
            self.config = self.controller.config();
            cx.notify();
        }
    }

    pub fn request_permissions(&mut self, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.request_os_permissions() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("권한 요청 오류: {e}"));
                }
                this.capabilities = this.controller.capabilities();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_clip(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.open_clip(&path) })
                .await;
            if let Err(e) = result {
                let _ = weak.update(cx, |this, cx| {
                    this.set_error_toast(format!("열기 오류: {e}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn delete_clip(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.delete_clip(&path) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("삭제 오류: {e}"));
                } else {
                    this.clips = this.controller.clips();
                    this.set_toast("파일을 삭제했습니다");
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn quick_trim_clip(&mut self, path: PathBuf, duration_secs: f64, cx: &mut Context<Self>) {
        let end = duration_secs.max(1.0);
        let start = (end - 10.0).max(0.0);
        let controller = Arc::clone(&self.controller);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { controller.trim_clip(&path, start, end) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Err(e) = result {
                    this.set_error_toast(format!("자르기 오류: {e}"));
                } else {
                    this.clips = this.controller.clips();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn recording_timecode(&self) -> (String, bool) {
        match &self.state {
            RecordingState::Recording {
                started_epoch_ms, ..
            } => {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(*started_epoch_ms);
                let elapsed = now_ms.saturating_sub(*started_epoch_ms) / 1000;
                (
                    smoothcap_domain::calculator::format_duration_hms(elapsed),
                    true,
                )
            }
            _ => ("00:00:00".to_string(), false),
        }
    }

    pub fn status_badge_parts(&self) -> (String, gpui_kit::Hsla, gpui_kit::Hsla, gpui_kit::Hsla) {
        match &self.state {
            RecordingState::Ready => (
                "준비됨".to_string(),
                SmoothCapPalette::chrome_bg(),
                SmoothCapPalette::border_subtle(),
                SmoothCapPalette::meter_green(),
            ),
            RecordingState::Preparing => (
                "준비 중".to_string(),
                SmoothCapPalette::chrome_bg(),
                SmoothCapPalette::meter_amber(),
                SmoothCapPalette::meter_amber(),
            ),
            RecordingState::Recording {
                started_epoch_ms, ..
            } => {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(*started_epoch_ms);
                let elapsed = now_ms.saturating_sub(*started_epoch_ms) / 1000;
                let hms = smoothcap_domain::calculator::format_duration_hms(elapsed);
                (
                    format!("REC {hms}"),
                    SmoothCapPalette::tally_red_bg(),
                    SmoothCapPalette::tally_red(),
                    SmoothCapPalette::tally_red(),
                )
            }
            RecordingState::SavingReplay => (
                "저장 중".to_string(),
                SmoothCapPalette::chrome_bg(),
                SmoothCapPalette::spectrum_blue(),
                SmoothCapPalette::spectrum_blue_value(),
            ),
            RecordingState::Error(_) => (
                "오류".to_string(),
                SmoothCapPalette::tally_red_bg(),
                SmoothCapPalette::tally_red(),
                SmoothCapPalette::tally_red(),
            ),
        }
    }
}

fn display_source_titles(caps: &HardwareCapabilities) -> Vec<String> {
    let titles: Vec<String> = caps
        .display_sources()
        .into_iter()
        .map(|s| s.title.clone())
        .collect();
    if titles.is_empty() {
        vec![format!(
            "모니터 1 (주 모니터)  {}x{} {}Hz",
            caps.native_width, caps.native_height, caps.max_display_hz
        )]
    } else {
        titles
    }
}

fn selected_display_index(caps: &HardwareCapabilities, selected_id: Option<&str>) -> usize {
    let displays = caps.display_sources();
    if let Some(id) = selected_id
        && let Some(pos) = displays.iter().position(|s| s.id == id)
    {
        return pos;
    }
    0
}

fn short_name(full: &str) -> String {
    std::path::Path::new(full)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(full)
        .to_string()
}

pub fn apply_smoothcap_theme(cx: &mut App) {
    crate::theme::apply_adobe_theme(cx);
}
