use crate::fonts::{EnglishFont, PersianFont};
use crate::model::{AccentPreset, RenderMode, ViewState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Returns the per-user data directory: `%APPDATA%\SumatRustPDF` on Windows.
pub fn app_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("SumatRustPDF");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("SumatRustPDF");
    }
    PathBuf::from("SumatRustPDF-data")
}

/// Returns the isolated data directory used by Visual Studio VSIX `--embed` instances.
pub fn embedded_app_data_dir() -> PathBuf {
    app_data_dir().join("embedded")
}

/// Returns the persistence directory for standalone (`embedded == false`) or VSIX embedded mode.
pub fn storage_dir_for(embedded: bool) -> PathBuf {
    if embedded {
        embedded_app_data_dir()
    } else {
        app_data_dir()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AppTheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_accent")]
    pub accent_color: String,
    #[serde(default)]
    pub page_theme: RenderMode,
    #[serde(default)]
    pub app_theme: AppTheme,
    #[serde(default)]
    pub override_persian_font: bool,
    #[serde(default)]
    pub persian_font: PersianFont,
    #[serde(default)]
    pub override_english_font: bool,
    #[serde(default)]
    pub english_font: EnglishFont,
    /// UI chrome zoom factor (1.0 = 100%). Independent of document page zoom.
    /// Standalone and VSIX embed mode store this in separate settings files.
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f32,
}

/// Smallest UI zoom (50%).
pub const UI_ZOOM_MIN: f32 = 0.50;
/// Largest UI zoom (200%).
pub const UI_ZOOM_MAX: f32 = 2.00;
/// UI zoom step used by the Settings minus / plus buttons (5%).
pub const UI_ZOOM_STEP: f32 = 0.05;

pub fn default_ui_zoom() -> f32 {
    1.0
}

/// Clamps a UI zoom factor into UI_ZOOM_MIN..=UI_ZOOM_MAX.
/// Non-finite values (NaN, +/-infinity) fall back to 100%.
/// The result is rounded to the nearest 1% so repeated 5% steps stay exact.
pub fn clamp_ui_zoom(z: f32) -> f32 {
    if !z.is_finite() {
        return default_ui_zoom();
    }
    let clamped = z.clamp(UI_ZOOM_MIN, UI_ZOOM_MAX);
    (clamped * 100.0).round() / 100.0
}

fn default_accent() -> String {
    AccentPreset::DEFAULT_HEX.to_string()
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            accent_color: default_accent(),
            page_theme: RenderMode::Original,
            app_theme: AppTheme::Dark,
            override_persian_font: false,
            persian_font: PersianFont::Vazirmatn,
            override_english_font: false,
            english_font: EnglishFont::SegoeUI,
            ui_zoom: default_ui_zoom(),
        }
    }
}

/// Persists `settings.json` in the given storage directory.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(storage_dir: impl AsRef<Path>) -> Self {
        Self {
            path: storage_dir.as_ref().join("settings.json"),
        }
    }

    pub fn load(&self) -> AppSettings {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return AppSettings::default();
        };
        let mut settings: AppSettings = serde_json::from_str(&text).unwrap_or_default();
        settings.ui_zoom = clamp_ui_zoom(settings.ui_zoom);
        settings
    }

    pub fn save(&self, settings: &AppSettings) -> std::io::Result<()> {
        write_json_atomic(&self.path, settings)
    }
}

/// Capped, most-recent-first list of opened file paths (`recent.json`).
#[derive(Debug, Clone)]
pub struct RecentFilesService {
    path: PathBuf,
    max: usize,
}

impl RecentFilesService {
    pub const DEFAULT_MAX: usize = 12;

    pub fn new(storage_dir: impl AsRef<Path>, max: usize) -> Self {
        Self {
            path: storage_dir.as_ref().join("recent.json"),
            max: max.max(1),
        }
    }

    pub fn get(&self) -> Vec<String> {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn add(&self, file_path: &str) -> std::io::Result<Vec<String>> {
        let mut list = self.get();
        list.retain(|p| !p.eq_ignore_ascii_case(file_path));
        list.insert(0, file_path.to_string());
        list.truncate(self.max);
        write_json_atomic(&self.path, &list)?;
        Ok(list)
    }
}

/// Remembers the last `ViewState` per file path (`session.json`).
#[derive(Debug, Clone)]
pub struct SessionService {
    path: PathBuf,
}

impl SessionService {
    pub fn new(storage_dir: impl AsRef<Path>) -> Self {
        Self {
            path: storage_dir.as_ref().join("session.json"),
        }
    }

    fn load_map(&self) -> HashMap<String, ViewState> {
        let Ok(text) = fs::read_to_string(&self.path) else {
            return HashMap::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn get(&self, file_path: &str) -> Option<ViewState> {
        self.load_map().remove(file_path)
    }

    pub fn save(&self, file_path: &str, state: &ViewState) -> std::io::Result<()> {
        let mut map = self.load_map();
        map.insert(file_path.to_string(), state.clone());
        write_json_atomic(&self.path, &map)
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Rotation, ViewMode, ZoomMode};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sumatrust_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_round_trip() {
        let dir = temp_dir("settings");
        let store = SettingsStore::new(&dir);
        assert_eq!(store.load(), AppSettings::default());

        let updated = AppSettings {
            accent_color: "#E08E2B".to_string(),
            page_theme: RenderMode::Calculator,
            app_theme: AppTheme::Dark,
            ..AppSettings::default()
        };
        store.save(&updated).unwrap();
        assert_eq!(store.load(), updated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_files_dedupes_case_insensitively_and_caps() {
        let dir = temp_dir("recent");
        let svc = RecentFilesService::new(&dir, 3);
        svc.add("C:\\a.pdf").unwrap();
        svc.add("C:\\b.pdf").unwrap();
        svc.add("C:\\c.pdf").unwrap();
        svc.add("C:\\d.pdf").unwrap();
        assert_eq!(svc.get(), vec!["C:\\d.pdf", "C:\\c.pdf", "C:\\b.pdf"]);

        svc.add("c:\\B.PDF").unwrap();
        assert_eq!(svc.get(), vec!["c:\\B.PDF", "C:\\d.pdf", "C:\\c.pdf"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_round_trip() {
        let dir = temp_dir("session");
        let svc = SessionService::new(&dir);
        assert!(svc.get("C:\\doc.pdf").is_none());

        let st = ViewState {
            current_page: 7,
            zoom_mode: ZoomMode::Custom,
            custom_zoom: 1.5,
            rotation: Rotation::Deg90,
            view_mode: ViewMode::SinglePage,
            scroll_offset: 340.5,
        };
        svc.save("C:\\doc.pdf", &st).unwrap();
        assert_eq!(svc.get("C:\\doc.pdf"), Some(st));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_theme_round_trips_and_legacy_defaults_to_dark() {
        let light = AppSettings {
            accent_color: "#3574C7".to_string(),
            page_theme: RenderMode::Original,
            app_theme: AppTheme::Light,
            ..AppSettings::default()
        };
        let json = serde_json::to_string(&light).unwrap();
        let back: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.app_theme, AppTheme::Light);
        assert_eq!(back, light);

        let legacy: AppSettings =
            serde_json::from_str(r##"{"accent_color":"#3574C7","page_theme":"Original"}"##).unwrap();
        assert_eq!(legacy.app_theme, AppTheme::Dark);
        let empty: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.app_theme, AppTheme::Dark);
    }

    #[test]
    fn embedded_storage_dir_is_isolated_from_default() {
        let def = storage_dir_for(false);
        let emb = storage_dir_for(true);
        assert_ne!(def, emb);
        assert!(emb.ends_with("embedded"));
        assert!(emb.starts_with(&def));
    }

    #[test]
    fn ui_zoom_defaults_to_one_including_legacy_json() {
        assert_eq!(AppSettings::default().ui_zoom, 1.0);
        let legacy: AppSettings =
            serde_json::from_str(r##"{"accent_color":"#3574C7","page_theme":"Original"}"##).unwrap();
        assert_eq!(legacy.ui_zoom, 1.0);
        let empty: AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.ui_zoom, 1.0);
    }

    #[test]
    fn ui_zoom_round_trips_through_settings_file() {
        let dir = temp_dir("ui_zoom");
        let store = SettingsStore::new(&dir);
        let updated = AppSettings {
            ui_zoom: 1.25,
            ..AppSettings::default()
        };
        store.save(&updated).unwrap();
        assert_eq!(store.load().ui_zoom, 1.25);
        assert_eq!(store.load(), updated);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_zoom_load_clamps_out_of_range_values() {
        let dir = temp_dir("ui_zoom_clamp");
        let store = SettingsStore::new(&dir);
        let path = dir.join("settings.json");
        fs::write(&path, r#"{"ui_zoom": 9.0}"#).unwrap();
        assert_eq!(store.load().ui_zoom, UI_ZOOM_MAX);
        fs::write(&path, r#"{"ui_zoom": 0.1}"#).unwrap();
        assert_eq!(store.load().ui_zoom, UI_ZOOM_MIN);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamp_ui_zoom_handles_bounds_steps_and_nan() {
        assert_eq!(UI_ZOOM_MIN, 0.50);
        assert_eq!(UI_ZOOM_MAX, 2.00);
        assert_eq!(UI_ZOOM_STEP, 0.05);
        assert_eq!(clamp_ui_zoom(1.0), 1.0);
        assert_eq!(clamp_ui_zoom(0.50), 0.50);
        assert_eq!(clamp_ui_zoom(2.00), 2.00);
        assert_eq!(clamp_ui_zoom(0.2), 0.50);
        assert_eq!(clamp_ui_zoom(3.5), 2.00);
        assert_eq!(clamp_ui_zoom(f32::NAN), 1.0);
        assert_eq!(clamp_ui_zoom(f32::INFINITY), 1.0);
        assert_eq!(clamp_ui_zoom(f32::NEG_INFINITY), 1.0);
        assert_eq!(clamp_ui_zoom(1.0 + UI_ZOOM_STEP), 1.05);
        assert_eq!(clamp_ui_zoom(1.234), 1.23);
    }
}
