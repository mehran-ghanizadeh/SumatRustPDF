//! Embedded OFL Persian fonts shared by the UI and the document engine.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const VAZIRMATN_REGULAR: &[u8] = include_bytes!("../assets/fonts/Vazirmatn-Regular.ttf");
pub const VAZIRMATN_BOLD: &[u8] = include_bytes!("../assets/fonts/Vazirmatn-Bold.ttf");
pub const SAHEL_REGULAR: &[u8] = include_bytes!("../assets/fonts/Sahel.ttf");
pub const SAHEL_BOLD: &[u8] = include_bytes!("../assets/fonts/Sahel-Bold.ttf");
pub const ESTEDAD_REGULAR: &[u8] = include_bytes!("../assets/fonts/Estedad-Regular.ttf");
pub const ESTEDAD_BOLD: &[u8] = include_bytes!("../assets/fonts/Estedad-Bold.ttf");
pub const GANDOM_REGULAR: &[u8] = include_bytes!("../assets/fonts/Gandom.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PersianFont {
    #[default]
    Vazirmatn,
    Sahel,
    Estedad,
    Gandom,
}

impl PersianFont {
    pub const ALL: [PersianFont; 4] = [
        PersianFont::Vazirmatn,
        PersianFont::Sahel,
        PersianFont::Estedad,
        PersianFont::Gandom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PersianFont::Vazirmatn => "Vazirmatn",
            PersianFont::Sahel => "Sahel",
            PersianFont::Estedad => "Estedad",
            PersianFont::Gandom => "Gandom",
        }
    }

    pub fn family(self) -> &'static str {
        self.label()
    }

    pub fn regular_file(self) -> &'static str {
        match self {
            PersianFont::Vazirmatn => "Vazirmatn-Regular.ttf",
            PersianFont::Sahel => "Sahel.ttf",
            PersianFont::Estedad => "Estedad-Regular.ttf",
            PersianFont::Gandom => "Gandom.ttf",
        }
    }

    pub fn bold_file(self) -> &'static str {
        match self {
            PersianFont::Vazirmatn => "Vazirmatn-Bold.ttf",
            PersianFont::Sahel => "Sahel-Bold.ttf",
            PersianFont::Estedad => "Estedad-Bold.ttf",
            PersianFont::Gandom => "Gandom.ttf",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EnglishFont {
    #[default]
    SegoeUI,
    Arial,
    Calibri,
    Georgia,
    TimesNewRoman,
    Consolas,
}

impl EnglishFont {
    pub const ALL: [EnglishFont; 6] = [
        EnglishFont::SegoeUI,
        EnglishFont::Arial,
        EnglishFont::Calibri,
        EnglishFont::Georgia,
        EnglishFont::TimesNewRoman,
        EnglishFont::Consolas,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EnglishFont::SegoeUI => "Segoe UI",
            EnglishFont::Arial => "Arial",
            EnglishFont::Calibri => "Calibri",
            EnglishFont::Georgia => "Georgia",
            EnglishFont::TimesNewRoman => "Times New Roman",
            EnglishFont::Consolas => "Consolas",
        }
    }

    pub fn family(self) -> &'static str {
        self.label()
    }

    pub fn regular_path(self) -> &'static str {
        match self {
            EnglishFont::SegoeUI => "C:/Windows/Fonts/segoeui.ttf",
            EnglishFont::Arial => "C:/Windows/Fonts/arial.ttf",
            EnglishFont::Calibri => "C:/Windows/Fonts/calibri.ttf",
            EnglishFont::Georgia => "C:/Windows/Fonts/georgia.ttf",
            EnglishFont::TimesNewRoman => "C:/Windows/Fonts/times.ttf",
            EnglishFont::Consolas => "C:/Windows/Fonts/consola.ttf",
        }
    }

    pub fn bold_path(self) -> &'static str {
        match self {
            EnglishFont::SegoeUI => "C:/Windows/Fonts/segoeuib.ttf",
            EnglishFont::Arial => "C:/Windows/Fonts/arialbd.ttf",
            EnglishFont::Calibri => "C:/Windows/Fonts/calibrib.ttf",
            EnglishFont::Georgia => "C:/Windows/Fonts/georgiab.ttf",
            EnglishFont::TimesNewRoman => "C:/Windows/Fonts/timesbd.ttf",
            EnglishFont::Consolas => "C:/Windows/Fonts/consolab.ttf",
        }
    }
}

/// Font choices applied to reflowable documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReflowFontSettings {
    pub override_persian_font: bool,
    pub persian_font: PersianFont,
    pub override_english_font: bool,
    pub english_font: EnglishFont,
}

struct EmbeddedFont {
    file: &'static str,
    bytes: &'static [u8],
}

const EMBEDDED: &[EmbeddedFont] = &[
    EmbeddedFont { file: "Vazirmatn-Regular.ttf", bytes: VAZIRMATN_REGULAR },
    EmbeddedFont { file: "Vazirmatn-Bold.ttf", bytes: VAZIRMATN_BOLD },
    EmbeddedFont { file: "Sahel.ttf", bytes: SAHEL_REGULAR },
    EmbeddedFont { file: "Sahel-Bold.ttf", bytes: SAHEL_BOLD },
    EmbeddedFont { file: "Estedad-Regular.ttf", bytes: ESTEDAD_REGULAR },
    EmbeddedFont { file: "Estedad-Bold.ttf", bytes: ESTEDAD_BOLD },
    EmbeddedFont { file: "Gandom.ttf", bytes: GANDOM_REGULAR },
];

/// Per-user cache directory for extracted font files.
pub fn font_cache_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("SumatRustPDF").join("fonts");
        }
    }
    crate::persistence::app_data_dir().join("fonts")
}

/// Writes embedded fonts to the cache directory when missing or a different size.
pub fn ensure_fonts_extracted() -> std::io::Result<PathBuf> {
    let dir = font_cache_dir();
    std::fs::create_dir_all(&dir)?;
    for font in EMBEDDED {
        let path = dir.join(font.file);
        let needs_write = match std::fs::metadata(&path) {
            Ok(meta) => meta.len() != font.bytes.len() as u64,
            Err(_) => true,
        };
        if needs_write {
            std::fs::write(&path, font.bytes)?;
        }
    }
    Ok(dir)
}

pub fn css_file_url(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('\\', "/");
    s = s.replace(' ', "%20");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}
