#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{
    px, size, App, AppContext, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions,
};
use std::path::PathBuf;
use std::sync::Arc;
use sumatrust_core::cli::CommandLineArgs;
use sumatrust_engine::{DocEngine, MuPdfEngine};
use sumatrust_ui::{register_keybindings, SumatRustApp};

fn main() {
    sumatrust_win::app_id::set_explicit_app_id();
    let cli = CommandLineArgs::parse(std::env::args().skip(1));
    let initial_file = cli.file_path.map(PathBuf::from);
    let engine: Arc<dyn DocEngine> = Arc::new(MuPdfEngine::new());

    gpui_platform::application().run(move |cx: &mut App| {
        register_keybindings(cx);

        let bounds = Bounds::centered(None, size(px(1240.0), px(880.0)), cx);
        let engine_for_window = Arc::clone(&engine);
        let file_for_window = initial_file.clone();

        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from("SumatRustPDF")),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_min_size: Some(size(px(800.0), px(540.0))),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    SumatRustApp::new(engine_for_window, file_for_window.as_deref(), window, cx)
                })
            },
        )
        .detach();
    });
}
