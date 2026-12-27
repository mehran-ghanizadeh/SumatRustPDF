//! Single source of truth for the document formats SumatRustPDF can open.
//! Reused by the file picker, drag-and-drop, HKCU file associations, jump list, and engine dispatch.

/// All supported extensions, lowercase, without a leading dot.
pub const SUPPORTED_EXTENSIONS: [&str; 27] = [
    "pdf", "epub", "xps", "oxps", "cbz", "fb2", "html", "htm", "xhtml", "mhtm", "mhtml", "mht",
    "chm", "txt", "mobi", "prc", "azw", "azw3", "cbr", "svg", "svgz", "wmf", "emf", "md",
    "markdown", "mkd", "fb2z",
];

/// Logical groups used by the file picker.
pub const FORMAT_GROUPS: [(&str, &[&str]); 7] = [
    ("PDF Documents", &["pdf"]),
    (
        "E-books and XPS",
        &[
            "epub", "fb2", "fb2z", "cbz", "cbr", "mobi", "prc", "azw", "azw3", "xps", "oxps",
        ],
    ),
    (
        "Web Pages (HTML / MHTML)",
        &["html", "htm", "xhtml", "mhtml", "mhtm", "mht"],
    ),
    ("Compiled HTML Help (CHM)", &["chm"]),
    ("Text Files", &["txt"]),
    ("Markdown Documents", &["md", "markdown", "mkd"]),
    (
        "Vector Graphics (SVG / WMF / EMF)",
        &["svg", "svgz", "wmf", "emf"],
    ),
];

/// Lowercased extension of `path` without the dot, if any.
pub fn extension_of(path: &std::path::Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

/// Extensions that can be opened but are deliberately NOT registered in the per-user (HKCU)
/// Windows file associations.
pub const REGISTRY_EXCLUDED_EXTENSIONS: [&str; 2] = ["fb2z", "azw3"];

/// Whether `ext` (with or without a leading dot, any case) is supported.
pub fn is_supported_extension(ext: &str) -> bool {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    SUPPORTED_EXTENSIONS.contains(&e.as_str())
}

/// Whether the file name ends with the compound extension `.fb2.zip` (any case).
pub fn is_fb2_zip_name(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".fb2.zip"))
}

/// Whether `path` has a supported document extension (including compound `.fb2.zip`).
pub fn is_supported_document(path: &std::path::Path) -> bool {
    is_fb2_zip_name(path)
        || extension_of(path).is_some_and(|e| SUPPORTED_EXTENSIONS.contains(&e.as_str()))
}

/// Extensions with a leading dot (for registry keys). Excludes extensions that are opened
/// but not associated in HKCU, and never includes generic `.zip`.
pub fn dotted_extensions() -> Vec<String> {
    SUPPORTED_EXTENSIONS
        .iter()
        .filter(|e| !REGISTRY_EXCLUDED_EXTENSIONS.contains(e))
        .map(|e| format!(".{e}"))
        .collect()
}

/// Human readable list such as "PDF, EPUB, XPS, ...".
pub fn supported_extensions_label() -> String {
    SUPPORTED_EXTENSIONS
        .iter()
        .map(|e| e.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn registry_contains_all_fourteen_extensions() {
        assert_eq!(SUPPORTED_EXTENSIONS.len(), 27);
        for e in [
            "pdf", "epub", "xps", "oxps", "cbz", "fb2", "html", "htm", "xhtml", "mhtm", "mhtml",
            "mht", "chm", "txt", "svg", "svgz", "wmf", "emf",
        ] {
            assert!(is_supported_extension(e), "{e} missing");
            assert!(is_supported_extension(&format!(
                ".{}",
                e.to_ascii_uppercase()
            )));
        }
        let grouped: usize = FORMAT_GROUPS.iter().map(|(_, g)| g.len()).sum();
        assert_eq!(grouped, SUPPORTED_EXTENSIONS.len());
        for (_, g) in FORMAT_GROUPS {
            for e in g {
                assert!(SUPPORTED_EXTENSIONS.contains(e));
            }
        }
    }

    #[test]
    fn document_detection_is_case_insensitive() {
        assert!(is_supported_document(Path::new("Book.CHM")));
        assert!(is_supported_document(Path::new("page.XHTML")));
        assert!(is_supported_document(Path::new("archive.mht")));
        assert!(is_supported_document(Path::new("notes.txt")));
        assert!(is_supported_document(Path::new("README.MD")));
        assert!(is_supported_document(Path::new("guide.markdown")));
        assert!(is_supported_document(Path::new("notes.mkd")));
        assert!(!is_supported_document(Path::new("image.png")));
        assert!(is_supported_document(Path::new("book.fb2z")));
        assert!(is_supported_document(Path::new("book.azw3")));
        assert!(is_supported_document(Path::new("book.fb2.zip")));
        assert!(is_supported_document(Path::new("C:\\Books\\BOOK.FB2.ZIP")));
        assert!(!is_supported_document(Path::new("archive.zip")));
        assert!(!is_supported_extension("zip"));
        let dotted = dotted_extensions();
        assert_eq!(dotted.len(), 25);
        assert!(!dotted.contains(&".fb2z".to_string()));
        assert!(!dotted.contains(&".azw3".to_string()));
        assert!(!dotted.contains(&".zip".to_string()));
        assert_eq!(dotted_extensions()[0], ".pdf");
    }
}
