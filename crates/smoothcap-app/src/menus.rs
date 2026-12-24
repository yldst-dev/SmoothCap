use crate::state::{ActiveTab, SmoothCapApp};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, WeakEntity, actions};
use smoothcap_domain::TrayStatus;

actions!(
    smoothcap_menu,
    [
        ToggleRecordAction,
        TakeScreenshotAction,
        SaveReplayAction,
        ToggleReplayBufferAction,
        OpenOutputFolderAction,
        SwitchCaptureTabAction,
        SwitchLibraryTabAction,
        SwitchSettingsTabAction,
        MinimizeWindowAction,
        CloseWindowAction,
        QuitAppAction,
    ]
);

pub fn install_app_menus(app_entity: WeakEntity<SmoothCapApp>, cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-r", ToggleRecordAction, None),
        KeyBinding::new("cmd-shift-s", TakeScreenshotAction, None),
        KeyBinding::new("cmd-shift-r", SaveReplayAction, None),
        KeyBinding::new("cmd-o", OpenOutputFolderAction, None),
        KeyBinding::new("cmd-1", SwitchCaptureTabAction, None),
        KeyBinding::new("cmd-2", SwitchLibraryTabAction, None),
        KeyBinding::new("cmd-3", SwitchSettingsTabAction, None),
        KeyBinding::new("cmd-,", SwitchSettingsTabAction, None),
        KeyBinding::new("cmd-m", MinimizeWindowAction, None),
        KeyBinding::new("cmd-w", CloseWindowAction, None),
        KeyBinding::new("cmd-q", QuitAppAction, None),
    ]);

    let weak = app_entity.clone();
    cx.on_action(move |_: &ToggleRecordAction, cx| {
        let _ = weak.update(cx, |this, cx| this.toggle_record(cx));
    });

    let weak = app_entity.clone();
    cx.on_action(move |_: &TakeScreenshotAction, cx| {
        let _ = weak.update(cx, |this, cx| this.take_screenshot(cx));
    });

    let weak = app_entity.clone();
    cx.on_action(move |_: &SaveReplayAction, cx| {
        let _ = weak.update(cx, |this, cx| this.save_replay(cx));
    });

    let weak = app_entity.clone();
    cx.on_action(move |_: &ToggleReplayBufferAction, cx| {
        let _ = weak.update(cx, |this, cx| {
            let next = !this.replay_armed;
            this.set_replay_armed(next, cx);
        });
    });

    let weak = app_entity.clone();
    cx.on_action(move |_: &OpenOutputFolderAction, cx| {
        let _ = weak.update(cx, |this, cx| this.open_output_folder(cx));
    });

    let weak = app_entity.clone();
    cx.on_action(move |_: &SwitchCaptureTabAction, cx| {
        let _ = weak.update(cx, |this, cx| this.select_tab(ActiveTab::Record, cx));
    });

    let weak = app_entity.clone();
    cx.on_action(move |_: &SwitchLibraryTabAction, cx| {
        let _ = weak.update(cx, |this, cx| this.select_tab(ActiveTab::Library, cx));
    });

    let weak = app_entity;
    cx.on_action(move |_: &SwitchSettingsTabAction, cx| {
        let _ = weak.update(cx, |this, cx| this.select_tab(ActiveTab::Settings, cx));
    });

    cx.on_action(|_: &MinimizeWindowAction, cx| {
        if let Some(handle) = cx
            .active_window()
            .or_else(|| cx.windows().into_iter().next())
        {
            let _ = handle.update(cx, |_, window, _| window.minimize_window());
        }
    });

    cx.on_action(|_: &CloseWindowAction, cx| {
        if let Some(handle) = cx
            .active_window()
            .or_else(|| cx.windows().into_iter().next())
        {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    });

    cx.on_action(|_: &QuitAppAction, cx| {
        cx.quit();
    });

    sync_app_menus(
        &TrayStatus {
            is_recording: false,
            is_preparing: false,
            timecode: "00:00:00".to_string(),
            replay_armed: false,
            replay_duration_secs: 30,
        },
        cx,
    );
}

pub fn sync_app_menus(status: &TrayStatus, cx: &mut App) {
    let record_label = if status.is_recording {
        "녹화 중지"
    } else if status.is_preparing {
        "녹화 준비 중..."
    } else {
        "녹화 시작"
    };
    let replay_dur = if status.replay_duration_secs.is_multiple_of(60) {
        format!("{}분", status.replay_duration_secs / 60)
    } else {
        format!("{}초", status.replay_duration_secs)
    };
    let toggle_replay_label = if status.replay_armed {
        "리플레이 버퍼 끄기"
    } else {
        "리플레이 버퍼 켜기"
    };

    cx.set_menus(vec![
        Menu::new("SmoothCap").items([
            MenuItem::action("환경설정...", SwitchSettingsTabAction),
            MenuItem::separator(),
            MenuItem::action("SmoothCap 종료", QuitAppAction),
        ]),
        Menu::new("캡처").items([
            MenuItem::action(record_label, ToggleRecordAction).disabled(status.is_preparing),
            MenuItem::action("화면 캡처", TakeScreenshotAction),
            MenuItem::action(format!("리플레이 저장 ({replay_dur})"), SaveReplayAction)
                .disabled(!status.replay_armed),
            MenuItem::action(toggle_replay_label, ToggleReplayBufferAction),
            MenuItem::separator(),
            MenuItem::action("저장 폴더 열기", OpenOutputFolderAction),
        ]),
        Menu::new("화면").items([
            MenuItem::action("캡처", SwitchCaptureTabAction),
            MenuItem::action("라이브러리", SwitchLibraryTabAction),
            MenuItem::action("환경설정", SwitchSettingsTabAction),
        ]),
        Menu::new("창").items([
            MenuItem::action("최소화", MinimizeWindowAction),
            MenuItem::action("창 닫기", CloseWindowAction),
        ]),
    ]);
}
