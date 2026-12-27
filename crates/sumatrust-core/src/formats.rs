//! Single source of truth for the document formats SumatRustPDF can open.
//! Reused by the file picker, drag-and-drop, HKCU file associations, jump list, and engine dispatch.

/// All supported extensions, lowercase, without a leading dot.
pub const SUPPORTED_EXTENSIONS: [&str; 25] = [
    "pdf", "epub", "xps", "oxps", "cbz", "fb2", "html", "htm", "xhtml", "mhtm", "mhtml", "mht",
    "chm", "txt", "mobi", "prc", "azw", "cbr", "svg", "svgz", "wmf", "emf", "md", "markdown",
    "mkd",
];

/// Logical groups used by the file picker.
pub const FORMAT_GROUPS: [(&str, &[&str]); 7] = [
    ("PDF Documents", &["pdf"]),
    ("E-books and XPS", &["epub", "fb2", "cbz", "cbr", "mobi", "prc", "azw", "xps", "oxps"]),
    (
        "Web Pages (HTML / MHTML)",
        &["html", "htm", "xhtml", "mhtml", "mhtm", "mht"],
    ),
    ("Compiled HTML Help (CHM)", &["chm"]),
    ("Text Files", &["txt"]),
    ("Markdown Documents", &["md", "markdown", "mkd"]),
    ("Vector Graphics (SVG / WMF / EMF)", &["svg", "svgz", "wmf", "emf"]),
];

/// Lowercased extension of `path` without the dot, if any.
pub fn extension_of(path: &std::path::Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

/// Whether `ext` (with or without a leading dot, any case) is supported.
pub fn is_supported_extension(ext: &str) -> bool {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    SUPPORTED_EXTENSIONS.contains(&e.as_str())
}

/// Whether `path` has a supported document extension.
pub fn is_supported_document(path: &std::path::Path) -> bool {
    extension_of(path).is_some_and(|e| SUPPORTED_EXTENSIONS.contains(&e.as_str()))
}

/// Extensions with a leading dot (for registry keys).
pub fn dotted_extensions() -> Vec<String> {
    SUPPORTED_EXTENSIONS.iter().map(|e| format!(".{e}")).collect()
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
        assert_eq!(SUPPORTED_EXTENSIONS.len(), 25);
        for e in [
            "pdf", "epub", "xps", "oxps", "cbz", "fb2", "html", "htm", "xhtml", "mhtm", "mhtml",
            "mht", "chm", "txt", "svg", "svgz", "wmf", "emf",
        ] {
            assert!(is_supported_extension(e), "{e} missing");
            assert!(is_supported_extension(&format!(".{}", e.to_ascii_uppercase())));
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
        assert_eq!(dotted_extensions()[0], ".pdf");
    }
}
