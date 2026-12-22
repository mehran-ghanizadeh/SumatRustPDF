use gpui::{rgb, Hsla};
use sumatrust_core::model::{AccentPreset, Rgb};

/// Color tokens combining SumatraloniaPDF's dark chrome with kitab's calm reading-first desk & hairlines.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub title_bg: Hsla,
    pub window_bg: Hsla,
    pub desk_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub hairline: Hsla,
    pub chrome_fg: Hsla,
    pub muted_fg: Hsla,
    pub tab_inactive_bg: Hsla,
    pub hover_bg: Hsla,
    pub accent: Hsla,
    pub accent_fg: Hsla,
}

impl Theme {
    pub fn from_accent_hex(hex: &str) -> Self {
        let accent_rgb = Rgb::from_hex(hex)
            .or_else(|| Rgb::from_hex(AccentPreset::DEFAULT_HEX))
            .unwrap_or(Rgb::new(0x35, 0x74, 0xC7));
        let fg_rgb = accent_rgb.contrast_fg();

        Self {
            title_bg: rgb(0x202022).into(),
            window_bg: rgb(0x2B2B2E).into(),
            desk_bg: rgb(0x222225).into(),
            sidebar_bg: rgb(0x252528).into(),
            hairline: rgb(0x3A3A40).into(),
            chrome_fg: rgb(0xE8E8E8).into(),
            muted_fg: rgb(0x9E9EA6).into(),
            tab_inactive_bg: rgb(0x2F2F33).into(),
            hover_bg: rgb(0x45454B).into(),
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
