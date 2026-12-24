#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod menus;
mod state;
mod theme;
mod views;

use crate::assets::SmoothCapAssets;
use crate::state::SmoothCapApp;
use gpui_kit::{
    AppContext as _, Bounds, TaskExt as _, TitlebarOptions, Window, WindowBounds, WindowOptions,
    px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use smoothcap_engine::RecorderController;
use smoothcap_platform::create_platform_adapter;

fn main() {
    let _ = tracing_subscriber::fmt::try_init();

    smoothcap_platform::register_embedded_runtime_payloads(
        assets::embedded_win_hook_dll(),
        assets::embedded_linux_vk_layer_so(),
        Some(assets::EMBEDDED_LINUX_VK_LAYER_JSON),
    );
    #[cfg(windows)]
    smoothcap_platform::set_process_app_icon(assets::APP_ICON_PNG_BYTES);

    let platform = create_platform_adapter();
    let controller = RecorderController::new(platform);
    let controller_for_shutdown = controller.clone();

    gpui_kit::application()
        .with_assets(SmoothCapAssets)
        .run(move |cx| {
            theme::register_app_fonts(cx);
            gpui_kit::init(cx);
            smoothcap_platform::set_process_app_icon(assets::APP_ICON_PNG_BYTES);
            state::apply_smoothcap_theme(cx);

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let bounds = Bounds::centered(None, size(px(960.0), px(556.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(880.0), px(520.0))),
                app_id: Some("com.smoothcap.recorder".to_string()),
                icon: assets::decode_window_icon_rgba(),
                titlebar: Some(TitlebarOptions {
                    title: Some("SmoothCap".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(gpui_kit::point(px(14.0), px(12.0))),
                }),
                ..WindowOptions::default()
            };

            let ctrl = controller.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                apply_native_window_icon(window);
                let entity = cx.new(|cx| SmoothCapApp::new(ctrl, window, cx));
                if cfg!(target_os = "macos") {
                    menus::install_app_menus(entity.downgrade(), cx);
                }
                entity
            })
            .detach_and_log_err(cx);
        });

    controller_for_shutdown.shutdown();
}

fn apply_native_window_icon(window: &Window) {
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        smoothcap_platform::apply_window_icon(win32.hwnd.get(), assets::APP_ICON_ICO_BYTES);
    }
}
