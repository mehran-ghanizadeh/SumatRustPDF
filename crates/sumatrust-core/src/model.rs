use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Page layout mode in the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ViewMode {
    SinglePage,
    #[default]
    Continuous,
}

/// Zoom fitting mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ZoomMode {
    #[default]
    FitWidth,
    FitPage,
    ActualSize,
    Custom,
}

/// Page rotation in 90-degree increments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Rotation {
    #[default]
    Deg0 = 0,
    Deg90 = 90,
    Deg180 = 180,
    Deg270 = 270,
}

impl Rotation {
    pub fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }

    pub fn from_degrees(deg: i32) -> Self {
        match deg.rem_euclid(360) {
            90 => Self::Deg90,
            180 => Self::Deg180,
            270 => Self::Deg270,
            _ => Self::Deg0,
        }
    }

    pub fn rotate_cw(self) -> Self {
        Self::from_degrees(self.degrees() as i32 + 90)
    }

    pub fn rotate_ccw(self) -> Self {
        Self::from_degrees(self.degrees() as i32 - 90)
    }
}

/// Color treatment applied to rendered pages (ported from SumatraloniaPDF).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum RenderMode {
    #[default]
    Original,
    Light,
    Dark,
    Sepia,
    Calculator,
}

impl RenderMode {
    pub const ALL: [RenderMode; 5] = [
        RenderMode::Original,
        RenderMode::Light,
        RenderMode::Dark,
        RenderMode::Sepia,
        RenderMode::Calculator,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Sepia => "Sepia",
            Self::Calculator => "Calculator",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "original" => Some(Self::Original),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "sepia" => Some(Self::Sepia),
            "calculator" => Some(Self::Calculator),
            _ => None,
        }
    }
}

/// RGB triple (0..=255).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
        if s.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    pub fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Returns black for light backgrounds and white for dark backgrounds.
    pub fn contrast_fg(self) -> Self {
        let lum = (0.299 * self.r as f64 + 0.587 * self.g as f64 + 0.114 * self.b as f64) / 255.0;
        if lum > 0.6 {
            Self::new(0x00, 0x00, 0x00)
        } else {
            Self::new(0xFF, 0xFF, 0xFF)
        }
    }
}

/// Accent color preset (matches SumatraloniaPDF's 8 swatches).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPreset {
    pub name: &'static str,
    pub hex: &'static str,
}

impl AccentPreset {
    pub const DEFAULT_HEX: &'static str = "#3574C7";

    pub const PRESETS: [AccentPreset; 14] = [
        AccentPreset { name: "Blue", hex: "#3574C7" },
        AccentPreset { name: "Green", hex: "#2E9E5B" },
        AccentPreset { name: "Red", hex: "#C0504D" },
        AccentPreset { name: "Purple", hex: "#8E5BD0" },
        AccentPreset { name: "Amber", hex: "#E08E2B" },
        AccentPreset { name: "Teal", hex: "#0E9C9C" },
        AccentPreset { name: "Pink", hex: "#D6457E" },
        AccentPreset { name: "Slate", hex: "#5A6675" },
        AccentPreset { name: "Rust", hex: "#B5542B" },
        AccentPreset { name: "Sky", hex: "#1F86C9" },
        AccentPreset { name: "Indigo", hex: "#4B4FC4" },
        AccentPreset { name: "Emerald", hex: "#1E8F6E" },
        AccentPreset { name: "Crimson", hex: "#A8233F" },
        AccentPreset { name: "Magenta", hex: "#B03AA8" },
    ];
}

/// Persisted and live view state for an open document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewState {
    pub current_page: usize,
    pub zoom_mode: ZoomMode,
    pub custom_zoom: f64,
    pub rotation: Rotation,
    pub view_mode: ViewMode,
    pub scroll_offset: f64,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            current_page: 0,
            zoom_mode: ZoomMode::FitWidth,
            custom_zoom: 1.0,
            rotation: Rotation::Deg0,
            view_mode: ViewMode::Continuous,
            scroll_offset: 0.0,
        }
    }
}

/// Unrotated page size in PDF user-space points (1 pt = 1/72 inch).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageSize {
    pub width: f64,
    pub height: f64,
}

impl PageSize {
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

/// Axis-aligned box in unrotated page-point coordinates (origin top-left).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PageBox {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl PageBox {
    pub const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn width(self) -> f64 {
        (self.x1 - self.x0).abs()
    }

    pub fn height(self) -> f64 {
        (self.y1 - self.y0).abs()
    }
}

/// Hierarchical table-of-contents entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineItem {
    pub title: String,
    pub page: Option<usize>,
    pub children: Vec<OutlineItem>,
}

/// Target of a hyperlink inside a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkTarget {
    InternalPage(usize),
    ExternalUri(String),
}

/// Hyperlink annotation on a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkInfo {
    pub bounds: PageBox,
    pub target: LinkTarget,
}

/// A search hit on a specific page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub page: usize,
    pub bounds: PageBox,
}

/// Document metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentMeta {
    pub path: PathBuf,
    pub title: String,
    pub page_count: usize,
    pub page_sizes: Vec<PageSize>,
    pub is_reflowable: bool,
}

/// A rendered page bitmap in BGRA8 (pre-packed for GPUI RenderImage on Windows)
/// or RGBA8, along with image regions for Dark mode photo preservation.
#[derive(Debug, Clone)]
pub struct RenderedPage {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    /// Raw 4-byte-per-pixel BGRA8 top-down pixel buffer (matches GPUI RenderImage).
    pub bgra: Vec<u8>,
    /// Image bounding boxes in unrotated page-point coordinates.
    pub image_boxes: Vec<PageBox>,
}

#[cfg(test)]
mod accent_preset_tests {
    use super::*;

    #[test]
    fn has_fourteen_unique_parseable_accent_presets() {
        assert_eq!(AccentPreset::PRESETS.len(), 14);
        for (i, a) in AccentPreset::PRESETS.iter().enumerate() {
            assert!(Rgb::from_hex(a.hex).is_some(), "{} does not parse", a.hex);
            for b in &AccentPreset::PRESETS[i + 1..] {
                assert_ne!(a.name, b.name, "duplicate name {}", a.name);
                assert!(
                    !a.hex.eq_ignore_ascii_case(b.hex),
                    "duplicate hex {}",
                    a.hex
                );
            }
        }
        // The original eight presets keep their canonical hex values.
        let original = [
            "#3574C7", "#2E9E5B", "#C0504D", "#8E5BD0", "#E08E2B", "#0E9C9C", "#D6457E", "#5A6675",
        ];
        for (preset, hex) in AccentPreset::PRESETS.iter().zip(original) {
            assert_eq!(preset.hex, hex);
        }
    }
}
