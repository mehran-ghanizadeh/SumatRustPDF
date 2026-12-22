//! Embedded vector icons (SVG) served through GPUI's asset source, so the
//! single-file executable stays self-contained.

use gpui::{svg, AssetSource, Hsla, Pixels, Result, SharedString, Styled, Svg};
use std::borrow::Cow;

macro_rules! icon_asset {
    ($name:literal) => {
        (
            concat!("icons/", $name),
            include_bytes!(concat!("../assets/icons/", $name)).as_slice(),
        )
    };
}

const ICONS: &[(&str, &[u8])] = &[
    icon_asset!("folder-open.svg"),
    icon_asset!("printer.svg"),
    icon_asset!("search.svg"),
    icon_asset!("settings.svg"),
    icon_asset!("chevron-left.svg"),
    icon_asset!("chevron-right.svg"),
    icon_asset!("chevron-down.svg"),
    icon_asset!("chevron-up.svg"),
    icon_asset!("minus.svg"),
    icon_asset!("plus.svg"),
    icon_asset!("rotate-ccw.svg"),
    icon_asset!("rotate-cw.svg"),
    icon_asset!("info-square.svg"),
    icon_asset!("window-minimize.svg"),
    icon_asset!("window-maximize.svg"),
    icon_asset!("window-restore.svg"),
    icon_asset!("window-close.svg"),
];

pub const FOLDER_OPEN: &str = "icons/folder-open.svg";
pub const PRINTER: &str = "icons/printer.svg";
pub const SEARCH: &str = "icons/search.svg";
pub const SETTINGS: &str = "icons/settings.svg";
pub const CHEVRON_LEFT: &str = "icons/chevron-left.svg";
pub const CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
pub const CHEVRON_DOWN: &str = "icons/chevron-down.svg";
pub const CHEVRON_UP: &str = "icons/chevron-up.svg";
pub const MINUS: &str = "icons/minus.svg";
pub const PLUS: &str = "icons/plus.svg";
pub const ROTATE_CCW: &str = "icons/rotate-ccw.svg";
pub const ROTATE_CW: &str = "icons/rotate-cw.svg";
pub const INFO_SQUARE: &str = "icons/info-square.svg";
pub const WINDOW_MINIMIZE: &str = "icons/window-minimize.svg";
pub const WINDOW_MAXIMIZE: &str = "icons/window-maximize.svg";
pub const WINDOW_RESTORE: &str = "icons/window-restore.svg";
pub const WINDOW_CLOSE: &str = "icons/window-close.svg";

/// Asset source backed by icons compiled into the executable.
pub struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

/// Square SVG icon tinted with the given color (adapts to enabled/disabled states).
pub fn icon(path: &'static str, size: Pixels, color: Hsla) -> Svg {
    svg()
        .path(path)
        .flex_none()
        .w(size)
        .h(size)
        .text_color(color)
}

/// Square SVG icon that inherits its color from the parent element's text color,
/// so parent hover styles (e.g. the close button turning white) apply to it.
pub fn icon_inherit(path: &'static str, size: Pixels) -> Svg {
    svg().path(path).flex_none().w(size).h(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_icons_are_embedded_svg() {
        let assets = EmbeddedAssets;
        for path in [
            FOLDER_OPEN,
            PRINTER,
            SEARCH,
            SETTINGS,
            CHEVRON_LEFT,
            CHEVRON_RIGHT,
            CHEVRON_DOWN,
            CHEVRON_UP,
            MINUS,
            PLUS,
            ROTATE_CCW,
            ROTATE_CW,
            INFO_SQUARE,
            WINDOW_MINIMIZE,
            WINDOW_MAXIMIZE,
            WINDOW_RESTORE,
            WINDOW_CLOSE,
        ] {
            let data = assets
                .load(path)
                .unwrap()
                .unwrap_or_else(|| panic!("missing {path}"));
            let text = String::from_utf8_lossy(&data);
            assert!(text.contains("<svg"), "{path}");
            assert!(text.contains("stroke="), "{path}");
        }
        assert!(assets.load("icons/missing.svg").unwrap().is_none());
        assert_eq!(assets.list("icons/").unwrap().len(), 17);
    }
}
