#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod state;
mod theme;
mod views;

use crate::assets::SmoothCapAssets;
use crate::state::SmoothCapApp;
use gpui_kit::{
    AppContext as _, Bounds, TaskExt as _, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use smoothcap_engine::RecorderController;
use smoothcap_platform::create_platform_adapter;

fn main() {
    let _ = tracing_subscriber::fmt::try_init();

    let platform = create_platform_adapter();
    let controller = RecorderController::new(platform);
    let controller_for_shutdown = controller.clone();

    gpui_kit::application()
        .with_assets(SmoothCapAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            smoothcap_platform::set_process_app_icon(assets::APP_ICON_PNG_BYTES);
            state::apply_smoothcap_theme(cx);

            let bounds = Bounds::centered(None, size(px(960.0), px(556.0)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(880.0), px(520.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some("SmoothCap".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(gpui_kit::point(px(14.0), px(12.0))),
                }),
                ..WindowOptions::default()
            };

            let ctrl = controller.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| SmoothCapApp::new(ctrl, window, cx))
            })
            .detach_and_log_err(cx);
        });

    controller_for_shutdown.shutdown();
}
