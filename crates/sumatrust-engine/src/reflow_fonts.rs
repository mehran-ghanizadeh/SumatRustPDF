//! Applies embedded Persian fonts and optional English overrides to reflowable documents.

use mupdf::{Context, Font, FontHints, FontLoader, set_font_loader};
use std::sync::Once;
use std::path::Path;
use std::sync::Mutex;
use sumatrust_core::fonts::{css_file_url, ensure_fonts_extracted, ReflowFontSettings};

static CURRENT: Mutex<ReflowFontSettings> = Mutex::new(ReflowFontSettings {
    override_persian_font: false,
    persian_font: sumatrust_core::fonts::PersianFont::Vazirmatn,
    override_english_font: false,
    english_font: sumatrust_core::fonts::EnglishFont::SegoeUI,
});

pub fn set_reflow_fonts(settings: ReflowFontSettings) {
    if let Ok(mut cur) = CURRENT.lock() {
        *cur = settings;
    }
}

pub fn current_reflow_fonts() -> ReflowFontSettings {
    CURRENT.lock().map(|g| *g).unwrap_or_default()
}

fn face(family: &str, url: &str, weight: &str) -> String {
    format!(
        "@font-face {{ font-family: \"{family}\"; src: url(\"{url}\"); font-weight: {weight}; font-style: normal; }}\n"
    )
}

/// Builds user CSS. Vazirmatn is always declared so Persian/Arabic glyphs are available.
pub fn build_user_css(settings: ReflowFontSettings, font_dir: &Path) -> String {
    let mut css = String::new();
    let vazir = sumatrust_core::fonts::PersianFont::Vazirmatn;
    let vazir_reg = css_file_url(&font_dir.join(vazir.regular_file()));
    let vazir_bold = css_file_url(&font_dir.join(vazir.bold_file()));
    css.push_str(&face("Vazirmatn", &vazir_reg, "normal"));
    css.push_str(&face("Vazirmatn", &vazir_bold, "bold"));

    let persian = if settings.override_persian_font {
        settings.persian_font
    } else {
        vazir
    };
    if persian != vazir {
        let reg = css_file_url(&font_dir.join(persian.regular_file()));
        let bold = css_file_url(&font_dir.join(persian.bold_file()));
        css.push_str(&face(persian.family(), &reg, "normal"));
        css.push_str(&face(persian.family(), &bold, "bold"));
    }

    if settings.override_english_font {
        let en = settings.english_font;
        css.push_str(&face(en.family(), en.regular_path(), "normal"));
        css.push_str(&face(en.family(), en.bold_path(), "bold"));
    }

    // Latin/other text: the English override wins when enabled; otherwise keep the
    // document default (serif) and only append Vazirmatn as a fallback.
    let latin_stack = if settings.override_english_font {
        format!("\"{}\", \"Vazirmatn\"", settings.english_font.family())
    } else {
        "serif, \"Vazirmatn\", sans-serif".to_string()
    };
    css.push_str(&format!(
        "html, body, body * {{ font-family: {latin_stack} !important; }}\n"
    ));

    // Arabic/Persian runs are wrapped in <span class="sr-fa"> by html_fix. The class
    // selector beats "body *", so these runs always use the Persian font, independent
    // of the English override. With only the English override on they use Vazirmatn,
    // our Persian fallback, instead of whatever Arabic glyphs the Latin font carries.
    // With neither override on, the runs keep the default stack unchanged.
    let persian_family = if settings.override_persian_font {
        persian.family()
    } else {
        "Vazirmatn"
    };
    if settings.override_persian_font || settings.override_english_font {
        css.push_str(&format!(
            ".sr-fa, .sr-fa * {{ font-family: \"{persian_family}\" !important; }}\n"
        ));
    }
    css.push_str(".sr-fa { display: inline !important; margin: 0 !important; padding: 0 !important; }\n");
    css
}

/// Installs user CSS used by subsequently opened reflowable documents.
pub fn apply_user_css() {
    install_font_loader();
    let settings = current_reflow_fonts();
    let dir = match ensure_fonts_extracted() {
        Ok(dir) => dir,
        Err(_) => return,
    };
    let css = build_user_css(settings, &dir);
    let mut ctx = Context::get();
    let _ = ctx.set_user_css(&css);
    ctx.set_use_document_css(true);
}

static LOADER: Once = Once::new();
const UCDN_SCRIPT_ARABIC: u32 = 6;

struct EmbeddedFontLoader;

fn persian_bytes(font: sumatrust_core::fonts::PersianFont, bold: bool) -> &'static [u8] {
    use sumatrust_core::fonts::*;
    match (font, bold) {
        (PersianFont::Vazirmatn, false) => VAZIRMATN_REGULAR,
        (PersianFont::Vazirmatn, true) => VAZIRMATN_BOLD,
        (PersianFont::Sahel, false) => SAHEL_REGULAR,
        (PersianFont::Sahel, true) => SAHEL_BOLD,
        (PersianFont::Estedad, false) => ESTEDAD_REGULAR,
        (PersianFont::Estedad, true) => ESTEDAD_BOLD,
        (PersianFont::Gandom, _) => GANDOM_REGULAR,
    }
}

fn active_persian() -> sumatrust_core::fonts::PersianFont {
    let s = current_reflow_fonts();
    if s.override_persian_font {
        s.persian_font
    } else {
        sumatrust_core::fonts::PersianFont::Vazirmatn
    }
}

impl FontLoader for EmbeddedFontLoader {
    fn load_font(&self, name: &str, hints: FontHints) -> Option<Font> {
        let lower = name.to_ascii_lowercase();
        let bold = hints.bold || lower.contains("bold");
        let persian = [
            sumatrust_core::fonts::PersianFont::Vazirmatn,
            sumatrust_core::fonts::PersianFont::Sahel,
            sumatrust_core::fonts::PersianFont::Estedad,
            sumatrust_core::fonts::PersianFont::Gandom,
        ];
        for font in persian {
            if lower.contains(&font.family().to_ascii_lowercase()) {
                return Font::from_bytes(font.family(), persian_bytes(font, bold)).ok();
            }
        }
        let settings = current_reflow_fonts();
        if settings.override_english_font {
            let family = settings.english_font.family().to_ascii_lowercase();
            if lower.contains(&family) || lower == "serif" || lower == "sans-serif" {
                let path = if bold {
                    settings.english_font.bold_path()
                } else {
                    settings.english_font.regular_path()
                };
                if let Ok(bytes) = std::fs::read(path) {
                    return Font::from_bytes(settings.english_font.family(), &bytes).ok();
                }
            }
        }
        None
    }

    fn load_fallback_font(&self, script: u32, _language: u32, hints: FontHints) -> Option<Font> {
        if script != UCDN_SCRIPT_ARABIC {
            return None;
        }
        let font = active_persian();
        Font::from_bytes(font.family(), persian_bytes(font, hints.bold)).ok()
    }
}

pub fn install_font_loader() {
    LOADER.call_once(|| set_font_loader(EmbeddedFontLoader));
}
