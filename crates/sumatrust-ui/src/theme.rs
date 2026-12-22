use gpui::{rgb, rgba, Hsla};
use sumatrust_core::model::{AccentPreset, Rgb};
use sumatrust_core::persistence::AppTheme;

/// Color tokens combining SumatraloniaPDF's dark chrome with kitab's calm reading-first desk & hairlines.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub title_bg: Hsla,
    pub window_bg: Hsla,
    pub desk_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub panel_bg: Hsla,
    pub input_bg: Hsla,
    pub surface_elevated: Hsla,
    pub hairline: Hsla,
    pub page_border: Hsla,
    pub chrome_fg: Hsla,
    pub muted_fg: Hsla,
    pub tab_inactive_bg: Hsla,
    pub hover_bg: Hsla,
    pub danger: Hsla,
    pub highlight_bg: Hsla,
    pub highlight_active_bg: Hsla,
    pub backdrop: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
}

impl Theme {
    pub fn from_accent_hex(hex: &str) -> Self {
        Self::build(AppTheme::Dark, hex)
    }

    /// Builds the chrome theme for the selected app theme and accent color.
    pub fn build(app_theme: AppTheme, hex: &str) -> Self {
        match app_theme {
            AppTheme::Dark => Self::dark(hex),
            AppTheme::Light => Self::light(hex),
        }
    }

    fn accent_rgb(hex: &str) -> Rgb {
        Rgb::from_hex(hex)
            .or_else(|| Rgb::from_hex(AccentPreset::DEFAULT_HEX))
            .unwrap_or(Rgb::new(0x35, 0x74, 0xC7))
    }

    fn light(hex: &str) -> Self {
        let accent_rgb = Self::accent_rgb(hex);
        Self {
            title_bg: rgb(0xE8E9EE).into(),
            window_bg: rgb(0xF3F4F6).into(),
            desk_bg: rgb(0xD8DCE4).into(),
            sidebar_bg: rgb(0xF5F6F8).into(),
            panel_bg: rgb(0xFFFFFF).into(),
            input_bg: rgb(0xE4E6EC).into(),
            surface_elevated: rgb(0xFFFFFF).into(),
            hairline: rgb(0xCFD3DC).into(),
            page_border: rgb(0xBFC4CF).into(),
            chrome_fg: rgb(0x18181B).into(),
            muted_fg: rgb(0x5A5E6B).into(),
            tab_inactive_bg: rgb(0xE4E6EC).into(),
            hover_bg: rgb(0xDCDFE7).into(),
            danger: rgb(0xC0504D).into(),
            highlight_bg: rgba(0xF5D04266).into(),
            highlight_active_bg: rgba(0xFF9422AA).into(),
            backdrop: rgba(0x00000055).into(),
            accent: rgb(accent_rgb.to_u32()).into(),
            accent_fg: rgb(0xFFFFFF).into(),
        }
    }

    fn dark(hex: &str) -> Self {
        let accent_rgb = Rgb::from_hex(hex)
            .or_else(|| Rgb::from_hex(AccentPreset::DEFAULT_HEX))
            .unwrap_or(Rgb::new(0x35, 0x74, 0xC7));
        let fg_rgb = accent_rgb.contrast_fg();

        Self {
            title_bg: rgb(0x202022).into(),
            window_bg: rgb(0x2B2B2E).into(),
            desk_bg: rgb(0x222225).into(),
            sidebar_bg: rgb(0x252528).into(),
            panel_bg: rgb(0x26262A).into(),
            input_bg: rgb(0x1B1B1E).into(),
            surface_elevated: rgb(0x313136).into(),
            hairline: rgb(0x3A3A40).into(),
            page_border: rgb(0x38383E).into(),
            chrome_fg: rgb(0xE8E8EC).into(),
            muted_fg: rgb(0x9E9EA6).into(),
            tab_inactive_bg: rgb(0x2F2F33).into(),
            hover_bg: rgb(0x3F3F46).into(),
            danger: rgb(0xC0504D).into(),
            highlight_bg: rgba(0xF5D04266).into(),
            highlight_active_bg: rgba(0xFF9422AA).into(),
            backdrop: rgba(0x00000088).into(),
            accent: rgb(accent_rgb.to_u32()).into(),
            accent_fg: rgb(fg_rgb.to_u32()).into(),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_accent_hex(AccentPreset::DEFAULT_HEX)
    }
}
