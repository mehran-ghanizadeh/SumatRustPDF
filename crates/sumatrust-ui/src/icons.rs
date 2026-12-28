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
    icon_asset!("x.svg"),
    icon_asset!("terminal.svg"),
    icon_asset!("file-text.svg"),
    icon_asset!("log-out.svg"),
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
pub const X: &str = "icons/x.svg";
pub const TERMINAL: &str = "icons/terminal.svg";
pub const FILE_TEXT: &str = "icons/file-text.svg";
pub const LOG_OUT: &str = "icons/log-out.svg";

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
            X,
            TERMINAL,
            FILE_TEXT,
            LOG_OUT,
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
        assert_eq!(assets.list("icons/").unwrap().len(), 21);
    }

    #[test]
    fn titlebar_icons_use_explicit_colors() {
        let src = include_str!("titlebar.rs");
        assert!(!src.contains("icon_inherit"), "titlebar must set an explicit svg color");
        let calls: Vec<&str> = src.match_indices("icons::icon(").map(|(i, _)| &src[i..]).collect();
        // info-square, minimize, maximize/restore, close
        assert_eq!(calls.len(), 4, "expected 4 titlebar svg icons");
        for call in calls {
            let end = call.find(")),").unwrap_or(call.len());
            assert!(call[..end].contains("t.chrome_fg"), "icon without explicit color: {}", &call[..end]);
        }
    }

    #[test]
    fn every_icon_file_is_registered_and_well_formed() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        let mut count = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("svg") {
                continue;
            }
            count += 1;
            let name = format!("icons/{}", path.file_name().unwrap().to_str().unwrap());
            assert!(ICONS.iter().any(|(n, _)| *n == name), "{name} not registered");
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains("<svg") && text.contains("viewBox="), "{name}");
            assert!(text.contains("stroke=\"#000000\""), "{name} needs an opaque stroke for tinting");
            assert!(
                text.contains("<path") || text.contains("<line") || text.contains("<rect") || text.contains("<circle"),
                "{name} has no drawable shapes"
            );
        }
        assert_eq!(count, ICONS.len());
    }
}
