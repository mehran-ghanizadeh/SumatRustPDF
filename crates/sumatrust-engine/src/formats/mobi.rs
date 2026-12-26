//! MOBI / PRC / AZW e-book support: parse with the pure-Rust mobi crate and package the
//! book as a stored-ZIP EPUB (HTML + embedded images + NCX from headings) for MuPDF.

use crate::formats::staging::StagingDir;
use crate::formats::zipstore::StoredZipWriter;
use crate::formats::escape_html;
use mobi::Mobi;
use std::path::{Path, PathBuf};

pub const DRM_MESSAGE: &str = "This MOBI file is DRM-protected and cannot be opened.";

struct Image {
    name: String,
    media: &'static str,
    data: Vec<u8>,
}

fn sniff_image(data: &[u8]) -> (&'static str, &'static str) {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        ("png", "image/png")
    } else if data.starts_with(&[0xFF, 0xD8]) {
        ("jpg", "image/jpeg")
    } else if data.starts_with(b"GIF8") {
        ("gif", "image/gif")
    } else if data.starts_with(b"BM") {
        ("bmp", "image/bmp")
    } else if data.len() > 12 && &data[8..12] == b"WEBP" {
        ("webp", "image/webp")
    } else {
        ("bin", "application/octet-stream")
    }
}

/// Stages a MOBI file as an EPUB. Returns the staging dir and the EPUB path.
pub fn stage_mobi(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read MOBI file: {e}"))?;
    let book = Mobi::new(bytes).map_err(|e| format!("cannot parse MOBI file: {e}"))?;
    if format!("{:?}", book.encryption()) != "No" {
        return Err(DRM_MESSAGE.to_string());
    }
    let mut html = book.content_as_string_lossy();
    if html.trim().is_empty() {
        return Err("MOBI file contains no readable text (unsupported or damaged file).".into());
    }
    html = html.trim_end_matches('\0').to_string();

    let images: Vec<Image> = book
        .image_records()
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let (ext, media) = sniff_image(r.content);
            Image {
                name: format!("images/img{:04}.{ext}", i + 1),
                media,
                data: r.content.to_vec(),
            }
        })
        .collect();

    let mut title = book.title();
    if title.trim().is_empty() {
        title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("MOBI")
            .to_string();
    }
    let author = book.author();

    let body = extract_body(&html);
    let body = rewrite_images(&body, &images);
    let (body, headings) = anchor_headings(&body);

    let doc = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><meta charset=\"utf-8\"/><title>{}</title><style>img {{ max-width: 100%; }}</style></head><body>{}</body></html>\n",
        escape_html(&title),
        body
    );

    let mut zip = StoredZipWriter::new();
    zip.add("mimetype", b"application/epub+zip");
    zip.add(
        "META-INF/container.xml",
        br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>
"#,
    );

    let mut manifest = String::from(
        "    <item id=\"book\" href=\"book.html\" media-type=\"application/xhtml+xml\"/>\n    <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n",
    );
    for (i, img) in images.iter().enumerate() {
        manifest.push_str(&format!(
            "    <item id=\"img{}\" href=\"{}\" media-type=\"{}\"/>\n",
            i + 1,
            img.name,
            img.media
        ));
    }
    let creator = author
        .as_deref()
        .map(|a| format!("    <dc:creator>{}</dc:creator>\n", escape_html(a)))
        .unwrap_or_default();
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\" unique-identifier=\"bookid\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <dc:title>{}</dc:title>\n{creator}    <dc:language>en</dc:language>\n    <dc:identifier id=\"bookid\">sumatrust-mobi</dc:identifier>\n  </metadata>\n  <manifest>\n{manifest}  </manifest>\n  <spine toc=\"ncx\">\n    <itemref idref=\"book\"/>\n  </spine>\n</package>\n",
        escape_html(&title)
    );
    zip.add("OEBPS/content.opf", opf.as_bytes());
    zip.add("OEBPS/toc.ncx", build_ncx(&title, &headings).as_bytes());
    zip.add("OEBPS/book.html", doc.as_bytes());
    for img in &images {
        zip.add(&format!("OEBPS/{}", img.name), &img.data);
    }

    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
    let epub = dir
        .write("book.epub", &zip.finish())
        .map_err(|e| format!("cannot write staged EPUB: {e}"))?;
    Ok((dir, epub))
}

/// Returns the inner content of <body>, or the whole document without <head>.
fn extract_body(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if let Some(start) = lower.find("<body") {
        let open_end = lower[start..].find('>').map(|i| start + i + 1).unwrap_or(start);
        let end = lower.rfind("</body>").filter(|&e| e >= open_end).unwrap_or(html.len());
        return html[open_end..end].to_string();
    }
    if let Some(h) = lower.find("</head>") {
        return html[h + 7..].to_string();
    }
    html.to_string()
}

fn find_attr(tag_lower: &str, attr: &str) -> Option<(usize, usize, String)> {
    let mut from = 0;
    while let Some(rel) = tag_lower[from..].find(attr) {
        let at = from + rel;
        let before_ok = at == 0 || {
            let b = tag_lower.as_bytes()[at - 1];
            !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        let rest = &tag_lower[at + attr.len()..];
        let trimmed = rest.trim_start();
        if before_ok && trimmed.starts_with('=') {
            let eq = at + attr.len() + (rest.len() - trimmed.len()) + 1;
            let after_eq = &tag_lower[eq..];
            let val = after_eq.trim_start();
            let vstart = eq + (after_eq.len() - val.len());
            let quote = match val.chars().next() {
                Some(q @ ('"' | '\'')) => Some(q),
                _ => None,
            };
            let vs = if quote.is_some() { vstart + 1 } else { vstart };
            let ve = match quote {
                Some(q) => tag_lower[vs..].find(q).map(|i| vs + i).unwrap_or(tag_lower.len()),
                None => tag_lower[vs..]
                    .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                    .map(|i| vs + i)
                    .unwrap_or(tag_lower.len()),
            };
            let end = if quote.is_some() && ve < tag_lower.len() { ve + 1 } else { ve };
            return Some((at, end, tag_lower[vs..ve].to_string()));
        }
        from = at + attr.len();
    }
    None
}

/// Rewrites img recindex references (and kindle:embed references) to packaged image paths.
fn rewrite_images(body: &str, images: &[Image]) -> String {
    let lower = body.to_ascii_lowercase();
    let mut out = String::with_capacity(body.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<img") {
        let start = pos + rel;
        let end = lower[start..].find('>').map(|i| start + i + 1).unwrap_or(body.len());
        out.push_str(&body[pos..start]);
        let tag = &body[start..end];
        let tag_lower = &lower[start..end];
        let mut index: Option<usize> = None;
        let mut is_ref = false;
        if let Some((_, _, v)) = find_attr(tag_lower, "recindex") {
            is_ref = true;
            index = v.trim().parse::<usize>().ok();
        } else if let Some((_, _, v)) = find_attr(tag_lower, "src") {
            if let Some(k) = v.find("kindle:embed:") {
                is_ref = true;
                let id: String = v[k + 13..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                index = usize::from_str_radix(&id, 32).ok();
            }
        }
        let resolved = index.and_then(|i| if i >= 1 { images.get(i - 1) } else { None });
        match resolved {
            Some(img) => {
                let mut cut = tag[4..].to_string();
                for attr in ["src", "recindex"] {
                    while let Some((a, b, _)) = find_attr(&cut.to_ascii_lowercase(), attr) {
                        cut.replace_range(a..b, "");
                    }
                }
                out.push_str(&format!("<img src=\"{}\"{}", img.name, cut));
            }
            None if is_ref => {
                // Unresolvable image reference: drop the tag rather than show a broken image.
            }
            None => out.push_str(tag),
        }
        pos = end;
    }
    out.push_str(&body[pos..]);
    out
}

struct Heading {
    text: String,
    id: String,
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Adds ids to h1-h3 headings (when missing) and collects them for the NCX.
fn anchor_headings(body: &str) -> (String, Vec<Heading>) {
    let lower = body.to_ascii_lowercase();
    let mut out = String::with_capacity(body.len());
    let mut headings: Vec<Heading> = Vec::new();
    let mut pos = 0;
    loop {
        let next = ["<h1", "<h2", "<h3"]
            .iter()
            .filter_map(|t| {
                lower[pos..]
                    .find(t)
                    .map(|i| (pos + i, (t.as_bytes()[2] - b'0') as usize))
            })
            .min();
        let Some((start, level)) = next else { break };
        let after = lower.as_bytes().get(start + 3).copied().unwrap_or(b'>');
        if !(after == b'>' || after.is_ascii_whitespace()) {
            out.push_str(&body[pos..start + 3]);
            pos = start + 3;
            continue;
        }
        let Some(open_end) = lower[start..].find('>').map(|i| start + i) else {
            break;
        };
        let close_tag = format!("</h{level}");
        let content_end = lower[open_end..]
            .find(&close_tag)
            .map(|i| open_end + i)
            .unwrap_or(body.len());
        let text = strip_tags(&body[open_end + 1..content_end]);
        out.push_str(&body[pos..start]);
        let existing = find_attr(&lower[start..open_end], "id")
            .map(|(_, _, v)| v)
            .filter(|v| !v.is_empty());
        match existing {
            Some(id) => {
                out.push_str(&body[start..=open_end]);
                if !text.is_empty() {
                    headings.push(Heading { text, id });
                }
            }
            None => {
                let id = format!("sumatrust-h{}", headings.len() + 1);
                let open_tag = &body[start..open_end];
                let self_closing = open_tag.ends_with('/');
                let open_tag = open_tag.trim_end_matches('/');
                out.push_str(&format!("{open_tag} id=\"{id}\">"));
                let _ = self_closing;
                if !text.is_empty() {
                    headings.push(Heading { text, id });
                }
            }
        }
        pos = open_end + 1;
    }
    out.push_str(&body[pos..]);
    (out, headings)
}

fn build_ncx(title: &str, headings: &[Heading]) -> String {
    let mut body = String::new();
    if headings.is_empty() {
        body.push_str(&format!(
            "    <navPoint id=\"n1\" playOrder=\"1\"><navLabel><text>{}</text></navLabel><content src=\"book.html\"/></navPoint>\n",
            escape_html(title)
        ));
    }
    for (i, h) in headings.iter().enumerate() {
        body.push_str(&format!(
            "    <navPoint id=\"n{}\" playOrder=\"{}\"><navLabel><text>{}</text></navLabel><content src=\"book.html#{}\"/></navPoint>\n",
            i + 1,
            i + 1,
            escape_html(&h.text),
            h.id
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n  <head><meta name=\"dtb:uid\" content=\"sumatrust-mobi\"/></head>\n  <docTitle><text>{}</text></docTitle>\n  <navMap>\n{body}  </navMap>\n</ncx>\n",
        escape_html(title)
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn be16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_be_bytes());
    }
    fn be32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_be_bytes());
    }

    /// Builds a minimal uncompressed MOBI file with optional image records.
    pub(crate) fn synth_mobi(html: &str, images: &[&[u8]], encryption: u16) -> Vec<u8> {
        let text = html.as_bytes();
        let mut records: Vec<Vec<u8>> = Vec::new();
        let name = b"Synthetic Book";
        // Two text records: the mobi crate's record range drops the last record of the range.
        let text_records = 2usize;
        let first_image = 1 + text_records;
        let num_records = 1 + text_records + images.len();

        let mut r0 = Vec::new();
        be16(&mut r0, 1);
        be16(&mut r0, 0);
        be32(&mut r0, text.len() as u32);
        be16(&mut r0, text_records as u16);
        be16(&mut r0, 4096);
        be16(&mut r0, encryption);
        be16(&mut r0, 0);
        let mobi_start = r0.len();
        r0.extend_from_slice(b"MOBI");
        be32(&mut r0, 232);
        be32(&mut r0, 2);
        be32(&mut r0, 65001);
        be32(&mut r0, 1);
        be32(&mut r0, 6);
        for _ in 0..10 {
            be32(&mut r0, 0xFFFF_FFFF);
        }
        be32(&mut r0, first_image as u32);
        let name_offset_pos = r0.len();
        be32(&mut r0, 0);
        be32(&mut r0, name.len() as u32);
        be16(&mut r0, 0);
        r0.push(0);
        r0.push(9);
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        be32(&mut r0, 6);
        be32(&mut r0, if images.is_empty() { 0 } else { first_image as u32 });
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        r0.extend_from_slice(&[0; 32]);
        be32(&mut r0, 0xFFFF_FFFF);
        be32(&mut r0, 0xFFFF_FFFF);
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        be32(&mut r0, 0);
        r0.extend_from_slice(&[0; 8]);
        be16(&mut r0, 1);
        be16(&mut r0, text_records as u16);
        while r0.len() < mobi_start + 232 {
            r0.push(0);
        }
        let name_off = r0.len() as u32;
        r0[name_offset_pos..name_offset_pos + 4].copy_from_slice(&name_off.to_be_bytes());
        r0.extend_from_slice(name);
        r0.extend_from_slice(&[0, 0]);
        records.push(r0);
        records.push(text.to_vec());
        records.push(Vec::new());
        for img in images {
            records.push(img.to_vec());
        }

        let mut out = vec![0u8; 32];
        out[..4].copy_from_slice(b"Test");
        out.extend_from_slice(&[0; 28]);
        out.extend_from_slice(b"BOOKMOBI");
        out.extend_from_slice(&[0; 8]);
        be16(&mut out, num_records as u16);
        assert_eq!(out.len(), 78);
        let mut offset = 78 + 8 * num_records + 2;
        for (i, r) in records.iter().enumerate() {
            be32(&mut out, offset as u32);
            out.extend_from_slice(&[0, 0, 0, i as u8]);
            offset += r.len();
        }
        out.extend_from_slice(&[0, 0]);
        for r in records {
            out.extend_from_slice(&r);
        }
        out
    }

    pub(crate) const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x02, 0x00, 0x00, 0x00, 0xFD,
        0xD4, 0x9A, 0x73, 0x00, 0x00, 0x00, 0x16, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xFC,
        0xCF, 0xC0, 0xF0, 0x9F, 0x81, 0x81, 0xE1, 0x3F, 0x23, 0x03, 0x03, 0x13, 0x03, 0x00, 0x2E,
        0xF6, 0x05, 0xFB, 0x3D, 0x6B, 0xB2, 0x8A, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
        0xAE, 0x42, 0x60, 0x82,
    ];

    fn temp_file(name: &str, data: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sumatrust_mobi_{}_{name}", std::process::id()));
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn parses_synthetic_mobi_and_rewrites_images_and_headings() {
        let html = "<html><head><guide></guide></head><body><h1>Chapter One</h1><p>Hello MOBI world</p><img recindex=\"00001\"/><h2>Section</h2><p>More text</p></body></html>";
        let data = synth_mobi(html, &[PNG], 0);
        let book = Mobi::new(data.clone()).expect("parse synthetic mobi");
        assert_eq!(format!("{:?}", book.encryption()), "No");
        assert!(book.content_as_string_lossy().contains("Hello MOBI world"));
        assert_eq!(book.image_records().len(), 1, "one image record");

        let path = temp_file("ok.mobi", &data);
        let (dir, epub) = stage_mobi(&path).expect("stage mobi");
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&epub).unwrap()).unwrap();
        use std::io::Read;
        let mut s = String::new();
        archive
            .by_name("OEBPS/book.html")
            .unwrap()
            .read_to_string(&mut s)
            .unwrap();
        assert!(s.contains("src=\"images/img0001.png\""), "{s}");
        assert!(!s.contains("recindex"), "{s}");
        assert!(s.contains("id=\"sumatrust-h1\""), "{s}");
        let mut ncx = String::new();
        archive
            .by_name("OEBPS/toc.ncx")
            .unwrap()
            .read_to_string(&mut ncx)
            .unwrap();
        assert!(ncx.contains("Chapter One") && ncx.contains("Section"), "{ncx}");
        assert!(archive.by_name("OEBPS/images/img0001.png").is_ok());
        drop(archive);
        drop(dir);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn drm_protected_mobi_reports_friendly_error() {
        let data = synth_mobi("<html><body><p>secret</p></body></html>", &[], 2);
        let path = temp_file("drm.mobi", &data);
        let err = stage_mobi(&path).unwrap_err();
        assert_eq!(err, DRM_MESSAGE);
        let _ = std::fs::remove_file(path);
    }
}
