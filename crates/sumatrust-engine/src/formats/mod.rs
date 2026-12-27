//! Format adapters that turn TXT, MHTML, and CHM files into MuPDF-readable documents
//! inside a per-document temporary staging directory.

pub mod cbr;
pub mod html_fix;
pub mod azw3;
pub mod chm;
pub mod fb2z;
pub mod mobi;
pub mod mhtml;
pub mod markdown;
pub mod metafile;
pub mod staging;
pub mod svg;
pub mod txt;
pub mod zipstore;

pub use staging::StagingDir;

/// Decodes text bytes: UTF-8/UTF-16 BOMs, valid UTF-8, otherwise a legacy code page
/// (Windows-1256 when the bytes look Arabic/Persian, otherwise Windows-1252).
pub fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    // UTF-16 without BOM heuristic: many NUL bytes in odd or even positions.
    if bytes.len() >= 4 {
        let nul_odd = bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
        let nul_even = bytes.iter().step_by(2).filter(|&&b| b == 0).count();
        let half = bytes.len() / 2;
        if nul_odd * 2 > half {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&units);
        }
        if nul_even * 2 > half {
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&units);
        }
    }
    let arabic = bytes.iter().filter(|&&b| (0xC0..=0xFF).contains(&b)).count();
    let high = bytes.iter().filter(|&&b| b >= 0x80).count();
    let enc = if high > 0 && arabic * 2 >= high {
        encoding_rs::WINDOWS_1256
    } else {
        encoding_rs::WINDOWS_1252
    };
    enc.decode(bytes).0.into_owned()
}

/// Escapes text for inclusion in HTML.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Wraps an HTML fragment/document lacking structure into a minimal HTML document.
pub fn wrap_plain_text_as_html(text: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>body {{ font-family: monospace; font-size: 10.5pt; line-height: 1.45; margin: 28pt; white-space: pre-wrap; word-wrap: break-word; }}</style></head><body><pre>{}</pre></body></html>",
        escape_html(&text.replace("\r\n", "\n").replace('\r', "\n"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_boms_utf8_and_legacy_code_pages() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFhello"), "hello");
        assert_eq!(decode_text(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode_text(&[0xFE, 0xFF, 0, b'h', 0, b'i']), "hi");
        assert_eq!(decode_text("سلام".as_bytes()), "سلام");
        // Windows-1256: 0xD3 = س, 0xE1 = ل, 0xC7 = ا, 0xE3 = م
        assert_eq!(decode_text(&[0xD3, 0xE1, 0xC7, 0xE3]), "سلام");
        // Windows-1252: 0x93/0x94 curly quotes
        assert_eq!(decode_text(&[0x93, b'q', 0x94]), "\u{201C}q\u{201D}");
    }

    #[test]
    fn escapes_html_entities() {
        assert_eq!(escape_html("a<b>&\"c\""), "a&lt;b&gt;&amp;&quot;c&quot;");
    }
}
