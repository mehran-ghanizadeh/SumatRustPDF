use crate::text_input::TextInputState;
use std::path::Path;
use sumatrust_core::model::RenderMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteCommand {
    OpenFile,
    CloseTab,
    NextTab,
    PrevTab,
    Find,
    SidebarContents,
    SidebarThumbnails,
    SidebarHide,
    ZoomFitWidth,
    ZoomFitPage,
    ZoomActualSize,
    ZoomIn,
    ZoomOut,
    RotateLeft,
    RotateRight,
    ViewContinuous,
    ViewSinglePage,
    PageTheme(RenderMode),
    OpenSettings,
    ToggleAppTheme,
    PrintDocument,
    About,
    Exit,
    OpenRecent(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub title: String,
    pub category: &'static str,
    pub shortcut: &'static str,
    pub command: PaletteCommand,
}

#[derive(Debug, Clone, Default)]
pub struct PaletteState {
    pub input: TextInputState,
    pub selected_index: usize,
}

impl PaletteState {
    pub fn reset(&mut self) {
        self.input.clear();
        self.selected_index = 0;
    }

    pub fn move_up(&mut self, len: usize) {
        if len == 0 {
            self.selected_index = 0;
        } else if self.selected_index == 0 {
            self.selected_index = len - 1;
        } else {
            self.selected_index -= 1;
        }
    }

    pub fn move_down(&mut self, len: usize) {
        if len == 0 {
            self.selected_index = 0;
        } else {
            self.selected_index = (self.selected_index + 1) % len;
        }
    }
}

/// Builds the full list of commands available in the Ctrl+K palette.
pub fn build_palette_items(recent_files: &[String], has_open_tab: bool) -> Vec<PaletteItem> {
    let mut items = vec![
        PaletteItem {
            title: "Open File...".into(),
            category: "File",
            shortcut: "Ctrl+O",
            command: PaletteCommand::OpenFile,
        },
        PaletteItem {
            title: "Open Settings".into(),
            category: "App",
            shortcut: "",
            command: PaletteCommand::OpenSettings,
        },
    ];

    if has_open_tab {
        items.extend([
            PaletteItem {
                title: "Find in Document".into(),
                category: "Search",
                shortcut: "Ctrl+F",
                command: PaletteCommand::Find,
            },
            PaletteItem {
                title: "Close Current Tab".into(),
                category: "Tab",
                shortcut: "Ctrl+W",
                command: PaletteCommand::CloseTab,
            },
            PaletteItem {
                title: "Next Tab".into(),
                category: "Tab",
                shortcut: "Ctrl+Tab",
                command: PaletteCommand::NextTab,
            },
            PaletteItem {
                title: "Previous Tab".into(),
                category: "Tab",
                shortcut: "Ctrl+Shift+Tab",
                command: PaletteCommand::PrevTab,
            },
            PaletteItem {
                title: "Sidebar: Contents (Table of Contents)".into(),
                category: "Sidebar",
                shortcut: "",
                command: PaletteCommand::SidebarContents,
            },
            PaletteItem {
                title: "Sidebar: Thumbnails".into(),
                category: "Sidebar",
                shortcut: "",
                command: PaletteCommand::SidebarThumbnails,
            },
            PaletteItem {
                title: "Sidebar: Hide".into(),
                category: "Sidebar",
                shortcut: "",
                command: PaletteCommand::SidebarHide,
            },
            PaletteItem {
                title: "Zoom: Fit Width".into(),
                category: "Zoom",
                shortcut: "",
                command: PaletteCommand::ZoomFitWidth,
            },
            PaletteItem {
                title: "Zoom: Fit Page".into(),
                category: "Zoom",
                shortcut: "",
                command: PaletteCommand::ZoomFitPage,
            },
            PaletteItem {
                title: "Zoom: Actual Size (100%)".into(),
                category: "Zoom",
                shortcut: "",
                command: PaletteCommand::ZoomActualSize,
            },
            PaletteItem {
                title: "Zoom In".into(),
                category: "Zoom",
                shortcut: "+",
                command: PaletteCommand::ZoomIn,
            },
            PaletteItem {
                title: "Zoom Out".into(),
                category: "Zoom",
                shortcut: "-",
                command: PaletteCommand::ZoomOut,
            },
            PaletteItem {
                title: "Rotate Left (-90°)".into(),
                category: "View",
                shortcut: "",
                command: PaletteCommand::RotateLeft,
            },
            PaletteItem {
                title: "Rotate Right (+90°)".into(),
                category: "View",
                shortcut: "",
                command: PaletteCommand::RotateRight,
            },
            PaletteItem {
                title: "View Mode: Continuous".into(),
                category: "View",
                shortcut: "",
                command: PaletteCommand::ViewContinuous,
            },
            PaletteItem {
                title: "View Mode: Single Page".into(),
                category: "View",
                shortcut: "",
                command: PaletteCommand::ViewSinglePage,
            },
            PaletteItem {
                title: "Print Document".into(),
                category: "File",
                shortcut: "",
                command: PaletteCommand::PrintDocument,
            },
        ]);
    }

    for mode in RenderMode::ALL {
        items.push(PaletteItem {
            title: format!("Page Theme: {}", mode.label()),
            category: "Theme",
            shortcut: "",
            command: PaletteCommand::PageTheme(mode),
        });
    }

    items.push(PaletteItem {
        title: "About SumatRustPDF".into(),
        category: "App",
        shortcut: "",
        command: PaletteCommand::About,
    });
    items.push(PaletteItem {
        title: "Toggle Light / Dark Theme".into(),
        category: "App",
        shortcut: "",
        command: PaletteCommand::ToggleAppTheme,
    });
    items.push(PaletteItem {
        title: "Exit SumatRustPDF".into(),
        category: "App",
        shortcut: "",
        command: PaletteCommand::Exit,
    });

    for path in recent_files.iter().take(12) {
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path.as_str());
        items.push(PaletteItem {
            title: format!("Recent: {name}"),
            category: "Recent",
            shortcut: "",
            command: PaletteCommand::OpenRecent(path.clone()),
        });
    }

    items
}

/// Scores a candidate string against a query (case-insensitive substring + fuzzy subsequence).
pub fn fuzzy_score(haystack: &str, query: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let h = haystack.to_ascii_lowercase();

    if h == q {
        return Some(1000);
    }
    if h.starts_with(&q) {
        return Some(800 - (h.len() as i32 - q.len() as i32).min(200));
    }
    if let Some(pos) = h.find(&q) {
        let word_bonus = if pos == 0
            || h.as_bytes()
                .get(pos - 1)
                .is_some_and(|b| *b == b' ' || *b == b':' || *b == b'/')
        {
            80
        } else {
            0
        };
        return Some(500 + word_bonus - (pos as i32).min(150));
    }

    let mut score = 100i32;
    let mut h_chars = h.chars().enumerate();
    let mut prev_match_idx: Option<usize> = None;

    for qc in q.chars() {
        let mut found = None;
        for (idx, hc) in h_chars.by_ref() {
            if hc == qc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        if let Some(prev) = prev_match_idx {
            if idx == prev + 1 {
                score += 18;
            } else {
                score -= ((idx - prev) as i32).min(10);
            }
        }
        prev_match_idx = Some(idx);
    }

    Some(score)
}

/// Filters and ranks palette items for the given query.
pub fn filter_palette_items(items: &[PaletteItem], query: &str) -> Vec<PaletteItem> {
    let mut scored: Vec<(i32, usize, PaletteItem)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let combined = format!("{} {}", item.category, item.title);
            let s1 = fuzzy_score(&item.title, query);
            let s2 = fuzzy_score(&combined, query);
            let best = match (s1, s2) {
                (Some(a), Some(b)) => Some(a.max(b - 10)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b - 10),
                (None, None) => None,
            }?;
            Some((best, idx, item.clone()))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_filters_by_substring_and_fuzzy() {
        let items = build_palette_items(&[], true);
        let dark = filter_palette_items(&items, "dark");
        assert!(!dark.is_empty());
        assert_eq!(dark[0].command, PaletteCommand::PageTheme(RenderMode::Dark));

        let fuzzy = filter_palette_items(&items, "fw");
        assert!(fuzzy.iter().any(|i| i.command == PaletteCommand::ZoomFitWidth));
    }

    #[test]
    fn palette_includes_recent_files() {
        let recents = vec!["C:\\Docs\\report.pdf".to_string()];
        let items = build_palette_items(&recents, false);
        let matches = filter_palette_items(&items, "report");
        assert_eq!(matches.len(), 1);
        assert_eq!(
            matches[0].command,
            PaletteCommand::OpenRecent("C:\\Docs\\report.pdf".into())
        );
    }
}
