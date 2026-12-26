#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{
    px, size, App, AppContext, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions,
};
use std::path::PathBuf;
use std::sync::Arc;
use sumatrust_core::cli::CommandLineArgs;
use sumatrust_engine::{DocEngine, MuPdfEngine};
use sumatrust_ui::{register_keybindings, SumatRustApp};
use sumatrust_win::single_instance::{acquire_or_forward, start_listener, InstanceRole};

fn main() {
    sumatrust_win::app_id::set_explicit_app_id();
    let cli = CommandLineArgs::parse(std::env::args().skip(1));

    // Per-user (HKCU) file association registration; no window, no console needed.
    if cli.register {
        let _ = sumatrust_win::file_assoc::register_file_associations();
        return;
    }
    if cli.unregister {
        let _ = sumatrust_win::file_assoc::unregister_file_associations();
        return;
    }

    // Normalize relative paths before possibly forwarding them to another instance.
    let files: Vec<String> = cli
        .file_paths
        .iter()
        .map(|p| {
            std::fs::canonicalize(p)
                .map(|c| {
                    let s = c.to_string_lossy().to_string();
                    s.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(s)
                })
                .unwrap_or_else(|_| p.clone())
        })
        .collect();

    let mut _primary_guard = None;
    let mut forwarded_rx = None;
    if !cli.new_window {
        match acquire_or_forward(&files, cli.print) {
            InstanceRole::Forwarded => return,
            InstanceRole::Primary(guard) => {
                forwarded_rx = Some(start_listener());
                _primary_guard = Some(guard);
            }
            InstanceRole::PrimaryUnavailable => {}
        }
    }

    let initial_files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    let print_on_start = cli.print;
    let engine: Arc<dyn DocEngine> = Arc::new(MuPdfEngine::new());

    gpui_platform::application()
        .with_assets(sumatrust_ui::icons::EmbeddedAssets)
        .run(move |cx: &mut App| {
        register_keybindings(cx);
        let _ = cx.text_system().add_fonts(vec![
            std::borrow::Cow::Borrowed(sumatrust_core::fonts::VAZIRMATN_REGULAR),
            std::borrow::Cow::Borrowed(sumatrust_core::fonts::VAZIRMATN_BOLD),
        ]);

        let bounds = Bounds::centered(None, size(px(1240.0), px(880.0)), cx);
        let engine_for_window = Arc::clone(&engine);
        let files_for_window = initial_files.clone();

        let window_result = cx.open_window(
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
                    let mut app = SumatRustApp::new(
                        engine_for_window,
                        files_for_window.first().map(|p| p.as_path()),
                        window,
                        cx,
                    );
                    for extra in files_for_window.iter().skip(1) {
                        app.open_external_file(extra, window, cx);
                    }
                    if print_on_start {
                        app.request_print(cx);
                    }
                    if let Some(rx) = forwarded_rx {
                        app.listen_for_forwarded_instances(rx, window, cx);
                    }
                    app
                })
            },
        );
        window_result.detach();
    });
}

