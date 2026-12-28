use gpui::{px, rgb, rgba, BoxShadow, Hsla};
use sumatrust_core::model::{AccentPreset, Rgb};
use sumatrust_core::persistence::AppTheme;

/// Color tokens combining the dark chrome with kitab's calm reading-first desk & hairlines.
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
    /// Whether this theme is the Dark app theme (used for theme-tuned shadows).
    pub is_dark: bool,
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

    /// Adapts a canonical accent color to the active app theme: lighter on Dark, darker on Light.
    /// Hue and saturation are preserved; only HSL lightness shifts.
    pub fn adapt_accent_for_theme(base: Hsla, app_theme: AppTheme) -> Hsla {
        let mut c = base;
        c.l = match app_theme {
            AppTheme::Dark => (c.l + 0.07).min(1.0),
            AppTheme::Light => (c.l - 0.08).max(0.0),
        };
        c
    }

    /// The accent color as it is rendered for the given app theme.
    pub fn accent_for_theme(hex: &str, app_theme: AppTheme) -> Hsla {
        let base: Hsla = rgb(Self::accent_rgb(hex).to_u32()).into();
        Self::adapt_accent_for_theme(base, app_theme)
    }

    fn accent_rgb(hex: &str) -> Rgb {
        Rgb::from_hex(hex)
            .or_else(|| Rgb::from_hex(AccentPreset::DEFAULT_HEX))
            .unwrap_or(Rgb::new(0x35, 0x74, 0xC7))
    }

    fn light(hex: &str) -> Self {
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
            accent: Self::accent_for_theme(hex, AppTheme::Light),
            accent_fg: rgb(0xFFFFFF).into(),
            is_dark: false,
        }
    }

    fn dark(hex: &str) -> Self {
        let accent = Self::accent_for_theme(hex, AppTheme::Dark);
        let accent_rgba = gpui::Rgba::from(accent);
        let fg_rgb = Rgb::new(
            (accent_rgba.r * 255.0).round() as u8,
            (accent_rgba.g * 255.0).round() as u8,
            (accent_rgba.b * 255.0).round() as u8,
        )
        .contrast_fg();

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
            accent,
            accent_fg: rgb(fg_rgb.to_u32()).into(),
            is_dark: true,
        }
    }

    /// Builds a Visual Studio-integrated chrome palette from VSColorTheme hex colors.
    /// Automatically derives light/dark mode from the background luminance.
    pub fn from_vs_theme(bg_hex: &str, fg_hex: &str, accent_hex: &str) -> Self {
        let bg_rgb = Rgb::from_hex(bg_hex).unwrap_or(Rgb::new(0x25, 0x25, 0x26));
        let fg_rgb = Rgb::from_hex(fg_hex).unwrap_or(Rgb::new(0xF1, 0xF1, 0xF1));
        let accent_rgb = Rgb::from_hex(accent_hex).unwrap_or(Rgb::new(0x00, 0x7A, 0xCC));

        let bg_u32 = bg_rgb.to_u32();
        let fg_u32 = fg_rgb.to_u32();
        let accent_u32 = accent_rgb.to_u32();
        let is_dark = relative_luminance(bg_u32) < 0.5;
        let accent_fg_u32 = accent_rgb.contrast_fg().to_u32();

        Self {
            title_bg: rgb(bg_u32).into(),
            window_bg: rgb(bg_u32).into(),
            desk_bg: rgb(blend_rgb(bg_u32, 0x000000, if is_dark { 0.14 } else { 0.08 })).into(),
            sidebar_bg: rgb(blend_rgb(bg_u32, fg_u32, if is_dark { 0.03 } else { 0.02 })).into(),
            panel_bg: rgb(blend_rgb(bg_u32, fg_u32, if is_dark { 0.04 } else { 0.03 })).into(),
            input_bg: rgb(blend_rgb(bg_u32, fg_u32, if is_dark { 0.08 } else { 0.04 })).into(),
            surface_elevated: rgb(blend_rgb(bg_u32, fg_u32, if is_dark { 0.10 } else { 0.06 })).into(),
            hairline: rgb(blend_rgb(bg_u32, fg_u32, 0.18)).into(),
            page_border: rgb(blend_rgb(bg_u32, fg_u32, 0.22)).into(),
            chrome_fg: rgb(fg_u32).into(),
            muted_fg: rgb(blend_rgb(fg_u32, bg_u32, 0.35)).into(),
            tab_inactive_bg: rgb(blend_rgb(bg_u32, fg_u32, if is_dark { 0.06 } else { 0.04 })).into(),
            hover_bg: rgb(blend_rgb(bg_u32, fg_u32, 0.12)).into(),
            danger: rgb(0xC0504D).into(),
            highlight_bg: rgba(0xF5D04266).into(),
            highlight_active_bg: rgba(0xFF9422AA).into(),
            backdrop: rgba(if is_dark { 0x00000088 } else { 0x00000055 }).into(),
            accent: rgb(accent_u32).into(),
            accent_fg: rgb(accent_fg_u32).into(),
            is_dark,
        }
    }
}

fn blend_rgb(a: u32, b: u32, t: f64) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ar = ((a >> 16) & 0xFF) as f64;
    let ag = ((a >> 8) & 0xFF) as f64;
    let ab = (a & 0xFF) as f64;
    let br = ((b >> 16) & 0xFF) as f64;
    let bg = ((b >> 8) & 0xFF) as f64;
    let bb = (b & 0xFF) as f64;
    let r = (ar + (br - ar) * t).round().clamp(0.0, 255.0) as u32;
    let g = (ag + (bg - ag) * t).round().clamp(0.0, 255.0) as u32;
    let bl = (ab + (bb - ab) * t).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | bl
}

fn relative_luminance(rgb_val: u32) -> f64 {
    let r = ((rgb_val >> 16) & 0xFF) as f64;
    let g = ((rgb_val >> 8) & 0xFF) as f64;
    let b = (rgb_val & 0xFF) as f64;
    (0.299 * r + 0.587 * g + 0.114 * b) / 255.0
}

impl Theme {
    /// Very soft, diffused two-layer drop shadow for menus, dropdowns, and floating panels.
    pub fn menu_shadow(&self) -> Vec<BoxShadow> {
        let layer = |offset_y: f32, blur: f32, color: u32| {
            BoxShadow::new(px(0.0), px(offset_y), rgba(color).into())
                .blur_radius(px(blur))
                .spread_radius(px(0.0))
        };
        if self.is_dark {
            vec![layer(10.0, 28.0, 0x00000048), layer(2.0, 8.0, 0x00000028)]
        } else {
            vec![layer(8.0, 24.0, 0x00000018), layer(2.0, 6.0, 0x0000000F)]
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::from_accent_hex(AccentPreset::DEFAULT_HEX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_theme_accent_is_darker_than_dark_theme_accent_for_every_preset() {
        assert_eq!(AccentPreset::PRESETS.len(), 14);
        for preset in AccentPreset::PRESETS.iter() {
            let dark = Theme::build(AppTheme::Dark, preset.hex).accent;
            let light = Theme::build(AppTheme::Light, preset.hex).accent;
            assert!(
                light.l < dark.l,
                "{}: light l {} should be below dark l {}",
                preset.name,
                light.l,
                dark.l
            );
            assert!((dark.h - light.h).abs() < 1e-4, "{} hue changed", preset.name);
        }
    }

    #[test]
    fn adapted_accent_keeps_canonical_hex_independent_of_theme() {
        let base: Hsla = rgb(0x3574C7).into();
        let dark = Theme::adapt_accent_for_theme(base, AppTheme::Dark);
        let light = Theme::adapt_accent_for_theme(base, AppTheme::Light);
        assert!((dark.l - (base.l + 0.07)).abs() < 1e-5);
        assert!((light.l - (base.l - 0.08)).abs() < 1e-5);
    }

    #[test]
    fn from_vs_theme_derives_dark_and_light_from_bg_luminance() {
        let dark = Theme::from_vs_theme("#1E1E1E", "#F1F1F1", "#007ACC");
        assert!(dark.is_dark);
        let light = Theme::from_vs_theme("#F5F5F5", "#1E1E1E", "#005A9E");
        assert!(!light.is_dark);
        let fallback = Theme::from_vs_theme("invalid", "bad", "nope");
        assert!(fallback.is_dark);
    }

    #[test]
    fn menu_shadow_has_two_soft_layers_softer_on_light() {
        let dark = Theme::build(AppTheme::Dark, AccentPreset::DEFAULT_HEX);
        let light = Theme::build(AppTheme::Light, AccentPreset::DEFAULT_HEX);
        assert!(dark.is_dark && !light.is_dark);
        let ds = dark.menu_shadow();
        let ls = light.menu_shadow();
        assert_eq!(ds.len(), 2);
        assert_eq!(ls.len(), 2);
        for sh in ds.iter().chain(ls.iter()) {
            assert!(sh.blur_radius > px(0.0));
            assert!(!sh.inset);
        }
        for (d, l) in ds.iter().zip(ls.iter()) {
            assert!(l.color.a < d.color.a, "light shadow should be softer");
        }
    }
}
