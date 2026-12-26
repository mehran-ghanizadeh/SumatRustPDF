use super::staging::{safe_relative_path, StagingDir};
use super::zipstore::StoredZipWriter;
use super::{decode_text, escape_html};
use libchm::{ChmFile, EntrySel};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A node of the .hhc sitemap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TocNode {
    pub name: String,
    pub local: Option<String>,
    pub children: Vec<TocNode>,
}

struct ContentFile {
    /// Lowercase original path with forward slashes, relative to extraction root.
    key: String,
    /// Actual path under OEBPS/.
    oebps_path: String,
    is_html: bool,
}

/// Extracts a CHM and packages it as a staged EPUB. Returns the staging dir,
/// the EPUB path, and a fallback HTML path used if MuPDF cannot open the EPUB.
pub fn stage_chm(path: &Path) -> Result<(StagingDir, PathBuf, PathBuf), String> {
    let mut chm = ChmFile::open(path).map_err(|e| format!("cannot open CHM: {e:?}"))?;
    let entries = chm
        .entries(EntrySel::NORMAL | EntrySel::FILES)
        .map_err(|e| format!("cannot list CHM entries: {e:?}"))?;

    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
    let root = dir.path().join("OEBPS");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;

    let mut files: Vec<ContentFile> = Vec::new();
    let mut by_lower: HashMap<String, String> = HashMap::new();
    let mut system_default: Option<String> = None;

    // /#SYSTEM holds the default topic.
    if let Ok(sys) = chm.read_path("/#SYSTEM") {
        system_default = parse_system_default_topic(&sys);
    }

    let mut all_css = String::new();
    for entry in &entries {
        if entry.path.to_ascii_lowercase().ends_with(".css") {
            if let Ok(data) = chm.read(entry) {
                all_css.push_str(&decode_text(&data));
                all_css.push('\n');
            }
        }
    }

    for entry in entries {
        if entry.length == 0 {
            continue;
        }
        let Some(rel) = safe_relative_path(&entry.path) else {
            continue;
        };
        let lower = rel.to_ascii_lowercase();
        if lower.starts_with('#') || lower.starts_with('$') {
            continue;
        }
        let Ok(data) = chm.read(&entry) else {
            continue;
        };
        let is_html = is_html_name(&lower);
        let is_text = lower.ends_with(".css") || lower.ends_with(".hhc") || lower.ends_with(".hhk");
        let out_data: Vec<u8> = if is_html {
            { let html = normalize_html(&decode_text(&data)); crate::formats::html_fix::preprocess_html_with_css(&html, &all_css).unwrap_or(html).into_bytes() }
        } else if is_text {
            let text = decode_text(&data);
            if lower.ends_with(".css") { crate::formats::html_fix::rewrite_stylesheet_css(&text, &all_css).into_bytes() } else { text.into_bytes() }
        } else {
            data
        };
        let target = root.join(&rel);
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::write(&target, &out_data).is_err() {
            continue;
        }
        by_lower.insert(lower.clone(), rel.clone());
        files.push(ContentFile {
            key: lower,
            oebps_path: rel,
            is_html,
        });
    }

    if files.iter().all(|f| !f.is_html) {
        return Err("CHM contains no HTML content".into());
    }

    // Sitemap.
    let hhc_key = files
        .iter()
        .map(|f| f.key.clone())
        .find(|k| k.ends_with(".hhc"));
    let mut toc: Vec<TocNode> = Vec::new();
    let mut hhc_dir = String::new();
    if let Some(k) = &hhc_key {
        let real = &by_lower[k];
        hhc_dir = real.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
        if let Ok(bytes) = std::fs::read(root.join(real)) {
            toc = parse_hhc(&String::from_utf8_lossy(&bytes));
        }
    }

    // Resolve TOC targets to existing OEBPS paths.
    resolve_toc(&mut toc, &hhc_dir, &by_lower);

    // Spine order: TOC pre-order, default topic first if not present.
    let mut spine: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut ordered_toc = Vec::new();
    collect_locals(&toc, &mut ordered_toc);
    let default_topic = system_default
        .as_deref()
        .and_then(|d| lookup_file(d, "", &by_lower));
    if let Some(d) = &default_topic {
        if !ordered_toc.iter().any(|t| t == d) {
            spine.push(d.clone());
            seen.insert(d.clone());
        }
    }
    for t in ordered_toc {
        if seen.insert(t.clone()) {
            spine.push(t);
        }
    }
    let mut html_files: Vec<String> = files
        .iter()
        .filter(|f| f.is_html)
        .map(|f| f.oebps_path.clone())
        .collect();
    html_files.sort_by_key(|s| s.to_ascii_lowercase());
    let had_spine = !spine.is_empty();
    for h in &html_files {
        if seen.insert(h.clone()) {
            spine.push(h.clone());
        }
    }
    let _ = had_spine;

    if toc.is_empty() {
        toc = spine
            .iter()
            .map(|p| TocNode {
                name: Path::new(p)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(p)
                    .to_string(),
                local: Some(p.clone()),
                children: Vec::new(),
            })
            .collect();
    }

    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CHM")
        .to_string();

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
    zip.add("OEBPS/content.opf", build_opf(&title, &files, &spine).as_bytes());
    zip.add("OEBPS/toc.ncx", build_ncx(&title, &toc).as_bytes());
    let mut added: HashSet<String> = ["oebps/content.opf".to_string(), "oebps/toc.ncx".into()]
        .into_iter()
        .collect();
    for f in &files {
        if !added.insert(format!("oebps/{}", f.key)) {
            continue;
        }
        if let Ok(data) = std::fs::read(root.join(&f.oebps_path)) {
            zip.add(&format!("OEBPS/{}", f.oebps_path), &data);
        }
    }
    let epub_bytes = zip.finish();
    let epub = dir
        .write("book.epub", &epub_bytes)
        .map_err(|e| format!("cannot write staged EPUB: {e}"))?;

    let fallback_rel = spine
        .first()
        .cloned()
        .unwrap_or_else(|| html_files[0].clone());
    let fallback = root.join(fallback_rel);
    Ok((dir, epub, fallback))
}

fn is_html_name(lower: &str) -> bool {
    lower.ends_with(".htm") || lower.ends_with(".html") || lower.ends_with(".xhtml")
}

fn parse_system_default_topic(sys: &[u8]) -> Option<String> {
    // /#SYSTEM: u32 version, then entries: u16 code, u16 length, data.
    if sys.len() < 4 {
        return None;
    }
    let mut i = 4;
    while i + 4 <= sys.len() {
        let code = u16::from_le_bytes([sys[i], sys[i + 1]]);
        let len = u16::from_le_bytes([sys[i + 2], sys[i + 3]]) as usize;
        i += 4;
        if i + len > sys.len() {
            break;
        }
        if code == 2 {
            let raw = &sys[i..i + len];
            let s = String::from_utf8_lossy(raw)
                .trim_end_matches('\0')
                .trim()
                .to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
        i += len;
    }
    None
}

/// Ensures every HTML file has an explicit UTF-8 charset declaration.
pub fn normalize_html(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let has_charset = lower.contains("charset");
    if has_charset {
        // Replace legacy charset names so the UTF-8 bytes are decoded correctly.
        return replace_charset(html);
    }
    let decl = "<meta charset=\"utf-8\">";
    if let Some(pos) = lower.find("<head") {
        if let Some(end) = lower[pos..].find('>') {
            let at = pos + end + 1;
            return format!("{}{}{}", &html[..at], decl, &html[at..]);
        }
    }
    if let Some(pos) = lower.find("<html") {
        if let Some(end) = lower[pos..].find('>') {
            let at = pos + end + 1;
            return format!("{}<head>{}</head>{}", &html[..at], decl, &html[at..]);
        }
    }
    format!("<!DOCTYPE html><html><head>{decl}</head><body>{html}</body></html>")
}

fn replace_charset(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while let Some(p) = lower[i..].find("charset") {
        let start = i + p;
        let mut j = start + "charset".len();
        let bytes = html.as_bytes();
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'=' || bytes[j] == b'"' || bytes[j] == b'\'') {
            j += 1;
        }
        let vstart = j;
        while j < bytes.len()
            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_')
        {
            j += 1;
        }
        out.push_str(&html[i..vstart]);
        if j > vstart && lower[start - 0..start].is_empty() || j > vstart {
            out.push_str("utf-8");
        }
        i = j;
    }
    out.push_str(&html[i..]);
    out
}

/// Parses an HTML Help contents sitemap.
pub fn parse_hhc(src: &str) -> Vec<TocNode> {
    #[derive(PartialEq)]
    enum Frame {
        List(Vec<TocNode>),
        Item(Option<TocNode>),
    }

    fn close_item(stack: &mut Vec<Frame>) {
        if let Some(Frame::Item(item)) = stack.pop() {
            if let Some(n) = item {
                if let Some(Frame::List(list)) = stack.last_mut() {
                    list.push(n);
                }
            }
        }
    }

    let mut stack: Vec<Frame> = vec![Frame::List(Vec::new())];
    let mut pending: Option<TocNode> = None;
    let lower = src.to_ascii_lowercase();
    let bytes = src.as_bytes();
    let mut i = 0;
    while let Some(p) = lower[i..].find('<') {
        let start = i + p;
        let Some(e) = lower[start..].find('>') else { break };
        let end = start + e;
        let tag = &src[start + 1..end];
        let tlow = tag.trim().to_ascii_lowercase();
        let tname: String = tlow
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let closing = tlow.starts_with('/');
        match (tname.as_str(), closing) {
            ("ul", false) => {
                if matches!(stack.last(), Some(Frame::Item(None))) && pending.is_none() {
                    // stray list
                }
                stack.push(Frame::List(Vec::new()));
            }
            ("ul", true) => {
                while matches!(stack.last(), Some(Frame::Item(_))) {
                    close_item(&mut stack);
                }
                if let Some(Frame::List(list)) = stack.pop() {
                    match stack.last_mut() {
                        Some(Frame::Item(item)) => {
                            if let Some(n) = item {
                                n.children.extend(list);
                            } else {
                                *item = Some(TocNode { children: list, ..Default::default() });
                            }
                        }
                        Some(Frame::List(parent)) => {
                            parent.extend(list);
                        }
                        None => stack.push(Frame::List(list)),
                    }
                }
            }
            ("li", false) => {
                // <LI> is often left unclosed in .hhc files: implicitly close the previous item.
                if matches!(stack.last(), Some(Frame::Item(_))) {
                    close_item(&mut stack);
                }
                stack.push(Frame::Item(pending.take()));
            }
            ("li", true) => {
                if let Some(Frame::Item(item)) = stack.pop() {
                    if let Some(n) = item {
                        if let Some(Frame::List(list)) = stack.last_mut() {
                            list.push(n);
                        }
                    }
                }
            }
            ("object", false) if tlow.contains("sitemap") => {
                // Read params until </object>
                let obj_end = lower[end..].find("</object").map(|x| end + x).unwrap_or(bytes.len());
                let node = parse_sitemap_object(&src[end + 1..obj_end]);
                if let Some(n) = node {
                    match stack.iter_mut().rev().find(|f| matches!(f, Frame::Item(_))) {
                        Some(Frame::Item(item)) => {
                            if item.is_none() {
                                *item = Some(n);
                            }
                        }
                        _ => pending = Some(n),
                    }
                }
                i = obj_end;
                continue;
            }
            _ => {}
        }
        i = end + 1;
    }
    // Unwind remaining frames.
    while stack.len() > 1 {
        match stack.pop() {
            Some(Frame::Item(Some(n))) => {
                if let Some(Frame::List(list)) = stack.last_mut() {
                    list.push(n);
                }
            }
            Some(Frame::List(list)) => {
                if let Some(Frame::List(parent)) = stack.last_mut() {
                    parent.extend(list);
                }
            }
            _ => {}
        }
    }
    match stack.pop() {
        Some(Frame::List(list)) => list,
        _ => Vec::new(),
    }
}

fn parse_sitemap_object(body: &str) -> Option<TocNode> {
    let lower = body.to_ascii_lowercase();
    let mut name = None;
    let mut local = None;
    let mut i = 0;
    while let Some(p) = lower[i..].find("<param") {
        let start = i + p;
        let Some(e) = lower[start..].find('>') else { break };
        let end = start + e;
        let tag = &body[start..end];
        let pname = attr_value(tag, "name").unwrap_or_default().to_ascii_lowercase();
        let pvalue = attr_value(tag, "value").map(|v| decode_entities(&v));
        match pname.as_str() {
            "name" => name = pvalue,
            "local" => local = pvalue.filter(|v| !v.trim().is_empty()),
            _ => {}
        }
        i = end + 1;
    }
    let name = name?;
    Some(TocNode {
        name: name.trim().to_string(),
        local,
        children: Vec::new(),
    })
}

fn attr_value(tag: &str, attr: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(p) = lower[from..].find(attr) {
        let at = from + p;
        let before_ok = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
        let rest = lower[at + attr.len()..].trim_start();
        if before_ok && rest.starts_with('=') {
            let eq = at + attr.len() + (lower[at + attr.len()..].len() - rest.len()) + 1;
            let v = tag[eq..].trim_start();
            let v = if let Some(stripped) = v.strip_prefix('"') {
                stripped.split('"').next().unwrap_or("")
            } else if let Some(stripped) = v.strip_prefix('\'') {
                stripped.split('\'').next().unwrap_or("")
            } else {
                v.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("")
            };
            return Some(v.to_string());
        }
        from = at + attr.len();
    }
    None
}

pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        let tail = &rest[p..];
        if let Some(semi) = tail.find(';').filter(|&x| x <= 10) {
            let ent = &tail[1..semi];
            let decoded = match ent.to_ascii_lowercase().as_str() {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => {
                    if let Some(num) = ent.strip_prefix('#') {
                        let code = if let Some(hex) = num.strip_prefix(['x', 'X']) {
                            u32::from_str_radix(hex, 16).ok()
                        } else {
                            num.parse::<u32>().ok()
                        };
                        code.and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(c) = decoded {
                out.push(c);
                rest = &tail[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn lookup_file(local: &str, base_dir: &str, by_lower: &HashMap<String, String>) -> Option<String> {
    let l = local.split(['#', '?']).next().unwrap_or("").trim();
    if l.is_empty() || l.contains("://") || l.to_ascii_lowercase().starts_with("mk:@") {
        return None;
    }
    let l = percent_decode(l).replace('\\', "/");
    let safe = safe_relative_path(&l)?;
    let mut candidates = Vec::new();
    if !base_dir.is_empty() && !l.starts_with('/') {
        candidates.push(format!("{base_dir}/{safe}").to_ascii_lowercase());
    }
    candidates.push(safe.to_ascii_lowercase());
    for c in candidates {
        if let Some(real) = by_lower.get(&c) {
            return Some(real.clone());
        }
    }
    None
}

fn resolve_toc(nodes: &mut [TocNode], base_dir: &str, by_lower: &HashMap<String, String>) {
    for n in nodes {
        n.local = n
            .local
            .as_deref()
            .and_then(|l| lookup_file(l, base_dir, by_lower))
            .or_else(|| {
                // keep fragment info dropped; unresolved targets become headings
                None
            });
        resolve_toc(&mut n.children, base_dir, by_lower);
    }
}

fn collect_locals(nodes: &[TocNode], out: &mut Vec<String>) {
    for n in nodes {
        if let Some(l) = &n.local {
            out.push(l.clone());
        }
        collect_locals(&n.children, out);
    }
}

fn media_type(name: &str) -> &'static str {
    let l = name.to_ascii_lowercase();
    if is_html_name(&l) {
        "application/xhtml+xml"
    } else if l.ends_with(".css") {
        "text/css"
    } else if l.ends_with(".png") {
        "image/png"
    } else if l.ends_with(".jpg") || l.ends_with(".jpeg") {
        "image/jpeg"
    } else if l.ends_with(".gif") {
        "image/gif"
    } else if l.ends_with(".svg") {
        "image/svg+xml"
    } else if l.ends_with(".bmp") {
        "image/bmp"
    } else if l.ends_with(".js") {
        "application/javascript"
    } else {
        "application/octet-stream"
    }
}

fn uri_encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn build_opf(title: &str, files: &[ContentFile], spine: &[String]) -> String {
    let mut ids: HashMap<String, String> = HashMap::new();
    let mut manifest = String::new();
    let mut n = 0;
    for f in files {
        n += 1;
        let id = format!("f{n}");
        ids.insert(f.oebps_path.clone(), id.clone());
        manifest.push_str(&format!(
            "    <item id=\"{id}\" href=\"{}\" media-type=\"{}\"/>\n",
            escape_html(&uri_encode(&f.oebps_path)),
            media_type(&f.oebps_path)
        ));
    }
    manifest.push_str("    <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n");
    let mut spine_xml = String::new();
    for p in spine {
        if let Some(id) = ids.get(p) {
            spine_xml.push_str(&format!("    <itemref idref=\"{id}\"/>\n"));
        }
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\" unique-identifier=\"bookid\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <dc:title>{}</dc:title>\n    <dc:language>en</dc:language>\n    <dc:identifier id=\"bookid\">sumatrust-chm</dc:identifier>\n  </metadata>\n  <manifest>\n{manifest}  </manifest>\n  <spine toc=\"ncx\">\n{spine_xml}  </spine>\n</package>\n",
        escape_html(title)
    )
}

fn build_ncx(title: &str, toc: &[TocNode]) -> String {
    fn nav(nodes: &[TocNode], counter: &mut usize, out: &mut String, depth: usize) {
        for n in nodes {
            *counter += 1;
            let id = *counter;
            let src = n
                .local
                .clone()
                .or_else(|| first_local(&n.children))
                .map(|l| l.split('#').next().unwrap_or("").to_string())
                .unwrap_or_default();
            let indent = "  ".repeat(depth);
            out.push_str(&format!(
                "{indent}<navPoint id=\"np{id}\" playOrder=\"{id}\">\n{indent}  <navLabel><text>{}</text></navLabel>\n",
                escape_html(&n.name)
            ));
            if !src.is_empty() {
                out.push_str(&format!(
                    "{indent}  <content src=\"{}\"/>\n",
                    escape_html(&uri_encode(&src))
                ));
            }
            nav(&n.children, counter, out, depth + 1);
            out.push_str(&format!("{indent}</navPoint>\n"));
        }
    }
    fn first_local(nodes: &[TocNode]) -> Option<String> {
        for n in nodes {
            if let Some(l) = &n.local {
                return Some(l.clone());
            }
            if let Some(l) = first_local(&n.children) {
                return Some(l);
            }
        }
        None
    }
    let mut body = String::new();
    let mut counter = 0;
    nav(toc, &mut counter, &mut body, 2);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE ncx PUBLIC \"-//NISO//DTD ncx 2005-1//EN\" \"http://www.daisy.org/z3986/2005/ncx-2005-1.dtd\">\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n  <head><meta name=\"dtb:uid\" content=\"sumatrust-chm\"/></head>\n  <docTitle><text>{}</text></docTitle>\n  <navMap>\n{body}  </navMap>\n</ncx>\n",
        escape_html(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HHC: &str = r#"<!DOCTYPE HTML PUBLIC "-//IETF//DTD HTML//EN">
<HTML><BODY>
<UL>
  <LI> <OBJECT type="text/sitemap">
    <param name="Name" value="Introduction">
    <param name="Local" value="intro.htm">
    </OBJECT>
  <UL>
    <LI> <OBJECT type="text/sitemap">
      <param name="Name" value="Getting &amp; Started">
      <param name="Local" value="start.htm#top">
      </OBJECT>
    <LI> <OBJECT type="text/sitemap">
      <param name="Name" value="Chapter Two">
      <param name="Local" value="ch2/two.htm">
      </OBJECT>
  </UL>
  <LI> <OBJECT type="text/sitemap">
    <param name="Name" value="Index Page">
    <param name="Local" value="index.htm">
    </OBJECT>
</UL>
</BODY></HTML>"#;

    #[test]
    fn parses_hierarchical_hhc() {
        let toc = parse_hhc(HHC);
        assert_eq!(toc.len(), 2);
        assert_eq!(toc[0].name, "Introduction");
        assert_eq!(toc[0].local.as_deref(), Some("intro.htm"));
        assert_eq!(toc[0].children.len(), 2);
        assert_eq!(toc[0].children[0].name, "Getting & Started");
        assert_eq!(toc[0].children[1].local.as_deref(), Some("ch2/two.htm"));
        assert_eq!(toc[1].name, "Index Page");
    }

    #[test]
    fn ncx_keeps_hierarchy() {
        let ncx = build_ncx("Book", &parse_hhc(HHC));
        assert!(ncx.contains("<text>Getting &amp; Started</text>"));
        assert!(ncx.contains("<content src=\"start.htm\"/>"));
        let intro = ncx.find("Introduction").unwrap();
        let started = ncx.find("Getting").unwrap();
        let close_intro = ncx.rfind("</navPoint>").unwrap();
        assert!(intro < started && started < close_intro);
    }

    #[test]
    fn normalizes_charset_to_utf8() {
        let h = normalize_html("<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=windows-1256\"></head><body>x</body></html>");
        assert!(h.contains("charset=utf-8"));
        let h2 = normalize_html("<html><body>no head</body></html>");
        assert!(h2.contains("<meta charset=\"utf-8\">"));
    }

    #[test]
    fn rejects_non_chm_data() {
        let dir = std::env::temp_dir().join(format!("sumatrust-not-chm-{}.chm", std::process::id()));
        std::fs::write(&dir, b"this is not a chm file").unwrap();
        assert!(stage_chm(&dir).is_err());
        let _ = std::fs::remove_file(&dir);
        assert!(stage_chm(Path::new("definitely-missing-file.chm")).is_err());
    }
}
