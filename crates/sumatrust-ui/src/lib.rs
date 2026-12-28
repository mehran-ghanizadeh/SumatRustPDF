pub mod app;
pub mod find_bar;
pub mod icons;
pub mod palette;
pub mod settings;
pub mod sidebar;
pub mod tabs;
pub mod text_input;
pub mod theme;
pub mod titlebar;
pub mod toolbar;
pub mod viewport;

pub use app::{register_keybindings, SumatRustApp};
pub use theme::Theme;

/// Scales a UI chrome length by the UI zoom factor and rounds to whole pixels.
/// Positive lengths never collapse below 1px, so hairlines stay visible at 50%.
pub(crate) fn spx(base: f32, zoom: f32) -> gpui::Pixels {
    let scaled = base * zoom;
    let mut rounded = scaled.round();
    if base > 0.0 && rounded < 1.0 {
        rounded = 1.0;
    }
    gpui::px(rounded)
}
