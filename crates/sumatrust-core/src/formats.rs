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

/// Compression container of a compressed plain-text file (`.txt.gz`, `.txt.bz2`, `.txt.xz`, `.txt.zst`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressedTxtKind {
    Gzip,
    Bzip2,
    Xz,
    Zstd,
}

/// Returns the compression kind when the file name ends with `.txt.gz`, `.txt.bz2`, `.txt.xz`,
/// or `.txt.zst` (any case). Plain `.gz`, `.bz2`, `.xz`, `.zst` archives return `None`.
pub fn is_compressed_txt_name(path: &std::path::Path) -> Option<CompressedTxtKind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.ends_with(".txt.gz") {
        Some(CompressedTxtKind::Gzip)
    } else if name.ends_with(".txt.bz2") {
        Some(CompressedTxtKind::Bzip2)
    } else if name.ends_with(".txt.xz") {
        Some(CompressedTxtKind::Xz)
    } else if name.ends_with(".txt.zst") {
        Some(CompressedTxtKind::Zstd)
    } else {
        None
    }
}

/// Whether `path` has a supported document extension (including compound `.fb2.zip` and
/// compressed text `.txt.gz`, `.txt.bz2`, `.txt.xz`, `.txt.zst`).
pub fn is_supported_document(path: &std::path::Path) -> bool {
    is_fb2_zip_name(path)
        || is_compressed_txt_name(path).is_some()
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

    #[test]
    fn compressed_txt_names_are_detected_case_insensitively() {
        assert_eq!(
            is_compressed_txt_name(Path::new("notes.txt.gz")),
            Some(CompressedTxtKind::Gzip)
        );
        assert_eq!(
            is_compressed_txt_name(Path::new(r"C:\logs\LOG.TXT.BZ2")),
            Some(CompressedTxtKind::Bzip2)
        );
        assert_eq!(
            is_compressed_txt_name(Path::new("Readme.Txt.Xz")),
            Some(CompressedTxtKind::Xz)
        );
        assert_eq!(
            is_compressed_txt_name(Path::new("LOG.TXT.ZST")),
            Some(CompressedTxtKind::Zstd)
        );
        for n in ["archive.tar.gz", "data.zst", "file.bz2", "pkg.xz", "notes.txt", "a.txt.zip"] {
            assert_eq!(is_compressed_txt_name(Path::new(n)), None, "{n}");
        }
    }

    #[test]
    fn compressed_txt_is_supported_but_never_registered() {
        for n in [
            "notes.txt.gz",
            "NOTES.TXT.GZ",
            "log.txt.bz2",
            "Log.TXT.Bz2",
            "readme.txt.xz",
            "README.TXT.XZ",
            "data.txt.zst",
            r"C:\logs\LOG.TXT.ZST",
        ] {
            assert!(is_supported_document(Path::new(n)), "{n} should be supported");
        }
        for n in [
            "archive.tar.gz",
            "data.zst",
            "file.bz2",
            "pkg.xz",
            "plain.gz",
            "backup.tar.bz2",
            "image.xz",
            "doc.pdf.gz",
            "book.txt.zip",
        ] {
            assert!(!is_supported_document(Path::new(n)), "{n} must not be supported");
        }
        for e in ["gz", "bz2", "xz", "zst"] {
            assert!(!is_supported_extension(e), "{e}");
        }
        let dotted = dotted_extensions();
        assert_eq!(dotted.len(), 25);
        for e in [".gz", ".bz2", ".xz", ".zst", ".txt.gz", ".txt.bz2", ".txt.xz", ".txt.zst"] {
            assert!(
                !dotted.iter().any(|d| d.eq_ignore_ascii_case(e)),
                "{e} must not be registered in HKCU"
            );
        }
    }
}
