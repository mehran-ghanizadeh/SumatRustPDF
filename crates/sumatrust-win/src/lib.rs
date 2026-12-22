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

/// File extensions (with leading dot) supported by the reader.
pub const SUPPORTED_EXTENSIONS: [&str; 5] = [".pdf", ".epub", ".xps", ".cbz", ".fb2"];

/// Returns true when `path` has one of the supported document extensions.
pub fn is_supported_document(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let dotted = format!(".{}", e.to_ascii_lowercase());
            SUPPORTED_EXTENSIONS.contains(&dotted.as_str())
        })
        .unwrap_or(false)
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
        assert!(!is_supported_document(Path::new("notes.txt")));
        assert!(!is_supported_document(Path::new("noext")));
    }
}
