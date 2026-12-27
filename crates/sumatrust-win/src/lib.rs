//! Windows integration crate: AppUserModelID, single-instance forwarding, HKCU file
//! associations, taskbar jump list, and native GDI printing. Every OS call is per-user
//! (HKCU / Local\ namespace) and needs no administrator privileges.

pub mod app_id;
pub mod file_assoc;
pub mod jump_list;
pub mod print;
pub mod single_instance;

/// Explicit AppUserModelID used for taskbar grouping and the jump list.
pub const APP_USER_MODEL_ID: &str = "SumatRustPDF.Reader";

/// Application display name.
pub const APP_NAME: &str = "SumatRustPDF";

/// File extensions (with leading dot) supported by the reader, derived from the core registry.
pub fn supported_extensions_dotted() -> Vec<String> {
    sumatrust_core::formats::dotted_extensions()
}

/// Returns true when \`path\` has one of the supported document extensions.
pub fn is_supported_document(path: &std::path::Path) -> bool {
    sumatrust_core::formats::is_supported_document(path)
}

#[cfg(windows)]
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn supported_document_extensions_are_case_insensitive() {
        assert!(is_supported_document(Path::new("C:\\a\\Book.PDF")));
        assert!(is_supported_document(Path::new("novel.epub")));
        assert!(is_supported_document(Path::new("comic.cbz")));
        assert!(is_supported_document(Path::new("notes.txt")));
        assert!(is_supported_document(Path::new("Help.chm")));
        assert!(is_supported_document(Path::new("page.mhtml")));
        assert!(!is_supported_document(Path::new("noext")));
    }

    #[test]
    fn win_registry_matches_core_registry() {
        let dotted = supported_extensions_dotted();
        assert_eq!(dotted.len(), 22);
        assert_eq!(dotted.len(), sumatrust_core::formats::SUPPORTED_EXTENSIONS.len());
        for e in ["oxps", "html", "htm", "xhtml", "mhtm", "mhtml", "mht", "chm", "txt", "svg", "svgz", "wmf", "emf"] {
            assert!(dotted.contains(&format!(".{e}")));
        }
    }
}
