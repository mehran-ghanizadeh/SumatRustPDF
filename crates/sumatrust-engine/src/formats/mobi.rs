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


pub(crate) fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}
pub(crate) fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// PalmDOC LZ77 decompression.
pub(crate) fn palmdoc_decompress(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len() * 2);
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        i += 1;
        match b {
            0x00 | 0x09..=0x7F => out.push(b),
            0x01..=0x08 => {
                let n = b as usize;
                let end = (i + n).min(data.len());
                out.extend_from_slice(&data[i..end]);
                i = end;
            }
            0x80..=0xBF => {
                if i >= data.len() {
                    break;
                }
                let pair = (((b as u16) << 8) | data[i] as u16) & 0x3FFF;
                i += 1;
                let dist = (pair >> 3) as usize;
                let len = ((pair & 7) + 3) as usize;
                if dist == 0 || dist > out.len() {
                    break;
                }
                for _ in 0..len {
                    let c = out[out.len() - dist];
                    out.push(c);
                }
            }
            _ => {
                out.push(b' ');
                out.push(b ^ 0x80);
            }
        }
    }
    out
}

/// Size of the variable-length integer stored backwards at the end of a record.
fn trailing_varlen(data: &[u8]) -> usize {
    let mut num = 0usize;
    let mut count = 0usize;
    for &b in data.iter().rev().take(4) {
        num |= ((b & 0x7F) as usize) << (7 * count);
        count += 1;
        if b & 0x80 != 0 {
            break;
        }
    }
    num
}

/// Removes MOBI trailing entries (indices, multibyte overlap) from a text record.
pub(crate) fn strip_trailing(record: &[u8], flags: u16) -> &[u8] {
    let mut data = record;
    for bit in (1..16).rev() {
        if flags & (1 << bit) != 0 {
            let n = trailing_varlen(data);
            if n == 0 || n > data.len() {
                return data;
            }
            data = &data[..data.len() - n];
        }
    }
    if flags & 1 != 0 && !data.is_empty() {
        let n = ((data[data.len() - 1] & 3) as usize) + 1;
        if n <= data.len() {
            data = &data[..data.len() - n];
        }
    }
    data
}


pub(crate) struct HuffTables {
    code_dict: [(u8, bool, u32); 256],
    min_codes: [u32; 33],
    max_codes: [u32; 33],
    dictionary: Vec<(Vec<u8>, bool)>,
}

pub(crate) fn load_huff_tables(bytes: &[u8], offsets: &[usize], r0: &[u8], m: usize) -> Option<HuffTables> {
    let start = be32(r0, m + 0x60)? as usize;
    let count = be32(r0, m + 0x64)? as usize;
    if count == 0 || start == 0 || start >= offsets.len().saturating_sub(1) {
        return None;
    }
    let rec = |i: usize| -> Option<&[u8]> {
        let (a, b) = (*offsets.get(i)?, *offsets.get(i + 1)?);
        if a <= b && b <= bytes.len() { Some(&bytes[a..b]) } else { None }
    };
    let huff = rec(start)?;
    if huff.get(0..4)? != b"HUFF" {
        return None;
    }
    let cache_offset = be32(huff, 8)? as usize;
    let base_offset = be32(huff, 12)? as usize;
    let mut tables = HuffTables {
        code_dict: [(0, false, 0); 256],
        min_codes: [0; 33],
        max_codes: [u32::MAX; 33],
        dictionary: Vec::new(),
    };
    for i in 0..256 {
        let v = be32(huff, cache_offset + 4 * i)?;
        let code_len = (v & 0x1F) as u8;
        let term = (v & 0x80) == 0x80;
        let mut max_code = v >> 8;
        if code_len == 0 || code_len > 32 {
            return None;
        }
        max_code = ((((max_code as u64) + 1) << (32u32.saturating_sub(code_len as u32))) - 1) as u32;
        tables.code_dict[i] = (code_len, term, max_code);
    }
    for code_len in 1..=32usize {
        let min_v = be32(huff, base_offset + 8 * (code_len - 1))?;
        let max_v = be32(huff, base_offset + 8 * (code_len - 1) + 4)?;
        tables.min_codes[code_len] = min_v << (32 - code_len);
        tables.max_codes[code_len] = ((((max_v as u64) + 1) << (32 - code_len)) - 1) as u32;
    }
    for k in 1..count {
        let cdic = rec(start + k)?;
        if cdic.get(0..4)? != b"CDIC" {
            return None;
        }
        let num_phrases = be32(cdic, 8)?;
        let bits = be32(cdic, 12)?;
        if bits > 16 {
            return None;
        }
        let n = (1u32 << bits).min(num_phrases.saturating_sub(tables.dictionary.len() as u32)) as usize;
        for j in 0..n {
            let off = be16(cdic, 16 + 2 * j)? as usize;
            let num_bytes = be16(cdic, off)?;
            let len = (num_bytes & 0x7FFF) as usize;
            let slice = cdic.get(off + 2..off + 2 + len)?.to_vec();
            tables.dictionary.push((slice, (num_bytes & 0x8000) != 0));
        }
    }
    Some(tables)
}

pub(crate) fn huff_decode_record(data: &[u8], tables: &HuffTables) -> Option<Vec<u8>> {
    let mut dict = tables.dictionary.clone();
    huff_unpack(data, tables, &mut dict, 0)
}

fn huff_unpack(
    data: &[u8],
    tables: &HuffTables,
    dict: &mut [(Vec<u8>, bool)],
    depth: u32,
) -> Option<Vec<u8>> {
    if depth > 32 {
        return None;
    }
    let mut bits_left = data.len() * 8;
    let mut x = 0u64;
    for i in 0..8 {
        x = (x << 8) | u64::from(*data.get(i).unwrap_or(&0));
    }
    let mut pos = 8usize;
    let mut n = 32i32;
    let mut unpacked = Vec::new();
    loop {
        if n <= 0 {
            if bits_left < 32 {
                for _ in 0..bits_left / 8 {
                    let b = *data.get(pos).unwrap_or(&0);
                    pos += 1;
                    x = (x << 8) | u64::from(b);
                }
                x <<= 32 - bits_left;
            } else {
                let mut v = 0u32;
                for _ in 0..4 {
                    v = (v << 8) | u32::from(*data.get(pos).unwrap_or(&0));
                    pos += 1;
                }
                x = (x << 32) | u64::from(v);
            }
            n += 32;
        }
        let code = if n >= 0 { (x >> n) as u32 } else { (x << (-n)) as u32 };
        let (code_len, term, mut max_code) = tables.code_dict[(code >> 24) as usize];
        let mut code_len = code_len as usize;
        if !term {
            let extra = tables.min_codes[code_len..]
                .iter()
                .position(|&min_code| code >= min_code)?;
            code_len += extra;
            if code_len > 32 {
                return None;
            }
            max_code = tables.max_codes[code_len];
        }
        if code_len == 0 || code_len > 32 || max_code < code {
            return None;
        }
        let index = ((max_code - code) >> (32 - code_len)) as usize;
        let (mut slice, plain) = dict.get(index)?.clone();
        if !plain {
            slice = huff_unpack(&slice, tables, dict, depth + 1)?;
            dict[index] = (slice.clone(), true);
        }
        unpacked.extend_from_slice(&slice);
        n -= code_len as i32;
        if bits_left < code_len {
            break;
        }
        bits_left -= code_len;
        if bits_left == 0 {
            break;
        }
        if unpacked.len() > 8_000_000 {
            return None;
        }
    }
    Some(unpacked)
}

/// Decodes all text records (uncompressed, PalmDOC, or Huff/CDIC), including the last record.
/// Returns None if the file cannot be decoded here so the caller can fall back to the mobi crate.
fn extract_text(bytes: &[u8], book: &Mobi) -> Option<String> {
    let num_records = be16(bytes, 76)? as usize;
    let mut offsets = Vec::with_capacity(num_records + 1);
    for i in 0..num_records {
        offsets.push(be32(bytes, 78 + 8 * i)? as usize);
    }
    offsets.push(bytes.len());
    let rec = |i: usize| -> Option<&[u8]> {
        let (a, b) = (*offsets.get(i)?, *offsets.get(i + 1)?);
        if a <= b && b <= bytes.len() { Some(&bytes[a..b]) } else { None }
    };
    let r0 = rec(0)?;
    let compression = be16(r0, 0)?;
    if compression != 1 && compression != 2 && compression != 17480 {
        return None;
    }
    let m = 16; // MOBI header starts after the 16-byte PalmDOC header.
    if r0.get(m..m + 4)? != b"MOBI" {
        return None;
    }
    let header_len = be32(r0, m + 4)? as usize;
    let first_non_book = be32(r0, m + 0x40)? as usize;
    let encoding = be32(r0, m + 12)?;
    let extra_flags = if header_len >= 0xE4 && r0.len() >= m + 0xE4 {
        be32(r0, m + 0xE0)? as u16
    } else {
        0
    };
    let first_content = {
        let fc = if r0.len() >= m + 0xB2 { be16(r0, m + 0xB0).unwrap_or(1) as usize } else { 1 };
        if fc == 0 { 1 } else { fc }
    };
    let end = if first_non_book == 0 || first_non_book > num_records {
        num_records
    } else {
        first_non_book
    };
    let huff_tables = if compression == 17480 {
        let loaded = load_huff_tables(bytes, &offsets, r0, m);
        Some(loaded?)
    } else {
        None
    };
    let mut out: Vec<u8> = Vec::new();
    for i in first_content..end {
        let Some(r) = rec(i) else { break };
        let r = strip_trailing(r, extra_flags);
        if compression == 2 {
            out.extend_from_slice(&palmdoc_decompress(r));
        } else if compression == 17480 {
            let piece = huff_decode_record(r, huff_tables.as_ref()?)?;
            out.extend_from_slice(&piece);
        } else {
            out.extend_from_slice(r);
        }
    }
    let text = if encoding == 65001 {
        String::from_utf8_lossy(&out).into_owned()
    } else {
        encoding_rs::WINDOWS_1252.decode(&out).0.into_owned()
    };
    let _ = book;
    Some(text)
}

/// Stages a MOBI file as an EPUB. Returns the staging dir and the EPUB path.
pub fn stage_mobi(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read MOBI file: {e}"))?;
    let book = Mobi::new(bytes.clone()).map_err(|e| format!("cannot parse MOBI file: {e}"))?;
    if format!("{:?}", book.encryption()) != "No" {
        return Err(DRM_MESSAGE.to_string());
    }
    // The mobi crate's record range drops the last text record, so decode the text records ourselves.
    let mut html = extract_text(&bytes, &book).unwrap_or_else(|| book.content_as_string_lossy());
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
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"{}><head><meta charset=\"utf-8\"/><title>{}</title><style>img {{ max-width: 100%; }}</style></head><body>{}</body></html>\n",
        root_direction_attr(&html),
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
    let doc = crate::formats::html_fix::preprocess_html(&doc).unwrap_or(doc);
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

    fn rebuild_records(records: &[Vec<u8>]) -> Vec<u8> {
        let num_records = records.len();
        let mut out = vec![0u8; 32];
        out[..4].copy_from_slice(b"Test");
        out.extend_from_slice(&[0; 28]);
        out.extend_from_slice(b"BOOKMOBI");
        out.extend_from_slice(&[0; 8]);
        be16(&mut out, num_records as u16);
        let mut offset = 78 + 8 * num_records + 2;
        for (i, r) in records.iter().enumerate() {
            be32(&mut out, offset as u32);
            out.extend_from_slice(&[0, 0, 0, i as u8]);
            offset += r.len();
        }
        out.extend_from_slice(&[0, 0]);
        for r in records {
            out.extend_from_slice(r);
        }
        out
    }

    fn split_records(data: &[u8]) -> Vec<Vec<u8>> {
        let n = u16::from_be_bytes([data[76], data[77]]) as usize;
        let mut offs = Vec::new();
        for i in 0..n {
            let at = 78 + 8 * i;
            offs.push(u32::from_be_bytes([data[at], data[at+1], data[at+2], data[at+3]]) as usize);
        }
        offs.push(data.len());
        (0..n).map(|i| data[offs[i]..offs[i+1]].to_vec()).collect()
    }

    fn staged_html(data: &[u8], name: &str) -> String {
        let path = temp_file(name, data);
        let (dir, epub) = stage_mobi(&path).expect("stage mobi");
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&epub).unwrap()).unwrap();
        use std::io::Read;
        let mut s = String::new();
        archive.by_name("OEBPS/book.html").unwrap().read_to_string(&mut s).unwrap();
        drop(archive);
        drop(dir);
        let _ = std::fs::remove_file(path);
        s
    }

    /// One text record, so the mobi crate's off-by-one range would drop the whole book.
    fn single_text_record(compression: u16, text: &[u8]) -> Vec<u8> {
        let base = synth_mobi("<html><body><p>placeholder</p></body></html>", &[], 0);
        let mut recs = split_records(&base);
        recs.truncate(2);
        recs[1] = text.to_vec();
        recs[0][0..2].copy_from_slice(&compression.to_be_bytes());
        recs[0][8..10].copy_from_slice(&1u16.to_be_bytes());
        // first_non_book_index is at record0 + 16 + 0x40
        let fnb = 16 + 0x40;
        recs[0][fnb..fnb+4].copy_from_slice(&2u32.to_be_bytes());
        rebuild_records(&recs)
    }

    #[test]
    fn single_text_record_keeps_the_last_record() {
        let html = b"<html><body><h1>Only</h1><p>Ending marker XYZ</p></body></html>";
        let data = single_text_record(1, html);
        let book = Mobi::new(data.clone()).unwrap();
        assert!(!book.content_as_string_lossy().contains("Ending marker XYZ"), "crate bug expected");
        let staged = staged_html(&data, "single.mobi");
        assert!(staged.contains("Ending marker XYZ"), "{staged}");
    }

    #[test]
    fn palmdoc_single_record_is_decompressed() {
        let html = b"<html><body><p>PalmDOC ending marker</p></body></html>";
        let data = single_text_record(2, html);
        let staged = staged_html(&data, "palmdoc.mobi");
        assert!(staged.contains("PalmDOC ending marker"), "{staged}");
    }

    fn huff_tables() -> (Vec<u8>, Vec<u8>) {
        let mut huff = Vec::new();
        huff.extend_from_slice(b"HUFF");
        be32(&mut huff, 0x18);
        let cache = 24u32;
        let base = cache + 256 * 4;
        be32(&mut huff, cache);
        be32(&mut huff, base);
        huff.extend_from_slice(&[0; 8]);
        for _ in 0..256 {
            be32(&mut huff, 0x0000_FF88);
        }
        huff.extend_from_slice(&[0; 32 * 8]);

        let phrases = 256usize;
        let mut cdic = Vec::new();
        cdic.extend_from_slice(b"CDIC");
        be32(&mut cdic, 0x10);
        be32(&mut cdic, phrases as u32);
        be32(&mut cdic, 8);
        let data_start = 16 + phrases * 2;
        for j in 0..phrases {
            be16(&mut cdic, (data_start + j * 3) as u16);
        }
        for j in 0..phrases {
            let b = (255 - j) as u8;
            be16(&mut cdic, 0x8000 | 1);
            cdic.push(b);
        }
        (huff, cdic)
    }

    #[test]
    fn huff_cdic_single_record_keeps_the_last_record() {
        let html = b"<html><body><p>HuffCDIC ending marker</p></body></html>";
        let mut data = single_text_record(17480, html);
        let mut recs = split_records(&data);
        let (huff, cdic) = huff_tables();
        let huff_index = recs.len() as u32;
        recs.push(huff);
        recs.push(cdic);
        let m = 16;
        recs[0][m + 0x60..m + 0x64].copy_from_slice(&huff_index.to_be_bytes());
        recs[0][m + 0x64..m + 0x68].copy_from_slice(&2u32.to_be_bytes());
        data = rebuild_records(&recs);
        let staged = staged_html(&data, "huff.mobi");
        assert!(staged.contains("HuffCDIC ending marker"), "{staged}");
    }
}


/// Keeps dir/lang from the original <html> or <body> tag, which extract_body would otherwise drop.
fn root_direction_attr(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    for tag in ["<html", "<body"] {
        if let Some(s) = lower.find(tag) {
            if let Some(e) = lower[s..].find('>') {
                let src = &html[s..s + e + 1];
                for attr in ["dir", "lang"] {
                    let key = format!(" {attr}=\"");
                    if out.contains(&key) {
                        continue;
                    }
                    let lsrc = src.to_ascii_lowercase();
                    if let Some(a) = lsrc.find(&format!(" {attr}=")) {
                        let rest = src[a + attr.len() + 2..].trim_start();
                        let rest = rest.trim_start_matches(|c| c == '"' || c == '\'');
                        let end = rest
                            .find(|c: char| c == '"' || c == '\'' || c == ' ' || c == '>')
                            .unwrap_or(rest.len());
                        let val: String = rest[..end]
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                            .collect();
                        if !val.is_empty() {
                            out.push_str(&format!(" {attr}=\"{val}\""));
                        }
                    }
                }
            }
        }
    }
    out
}
