use super::staging::{safe_relative_path, StagingDir};
use super::{decode_text, wrap_plain_text_as_html};
use mail_parser::{MessageParser, PartKind};
use std::collections::HashMap;
use std::path::PathBuf;

pub(crate) struct Resource {
    keys: Vec<String>,
    local: String,
    is_css: bool,
    /// data: URI with the resource bytes (MuPDF's HTML handler does not load external files).
    data_uri: String,
}

/// Converts an MHTML archive into a staged index.html plus extracted resources.
pub fn stage_mhtml(bytes: &[u8]) -> Result<(StagingDir, PathBuf), String> {
    let msg = MessageParser::default()
        .parse(bytes)
        .ok_or_else(|| "could not parse MHTML archive".to_string())?;

    let snapshot = msg
        .headers()
        .iter()
        .find(|h| h.name().as_str().eq_ignore_ascii_case("Snapshot-Content-Location"))
        .map(|h| String::from_utf8_lossy(h.raw_value()).trim().to_string())
        .or_else(|| None::<String>);

    let parts: Vec<_> = msg.parts().collect();
    let is_html = |p: &mail_parser::MessagePart| matches!(p.kind(), PartKind::Html);
    let is_text = |p: &mail_parser::MessagePart| matches!(p.kind(), PartKind::Text);

    // Root HTML part.
    let mut root_idx: Option<usize> = None;
    if let Some(snap) = &snapshot {
        root_idx = parts.iter().position(|p| {
            p.content_location()
                .is_some_and(|loc| loc.trim().eq_ignore_ascii_case(snap))
                && (is_html(p) || is_text(p))
        });
    }
    if root_idx.is_none() {
        root_idx = parts
            .iter()
            .position(|p| is_html(p));
    }
    let root_is_text = root_idx.is_none();
    if root_idx.is_none() {
        root_idx = parts
            .iter()
            .position(|p| is_text(p));
    }
    let root_idx = root_idx.ok_or_else(|| "MHTML archive has no HTML or text part".to_string())?;
    let root = parts[root_idx];

    let mut html = root
        .text()
        .map(|t| t.into_owned())
        .unwrap_or_else(|| decode_text(&root.decoded()));
    if root_is_text && !is_html(&root) {
        html = wrap_plain_text_as_html(&html);
    }

    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;

    // Extract resources.
    let mut resources: Vec<Resource> = Vec::new();
    let mut used: HashMap<String, usize> = HashMap::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx == root_idx || part.is_multipart() {
            continue;
        }
        let location = part.content_location().map(|s| s.trim().to_string());
        let cid = part
            .content_id()
            .map(|s| s.trim().trim_matches(|c| c == '<' || c == '>').to_string());
        let name_hint = location
            .as_deref()
            .and_then(|l| l.rsplit(['/', '\\']).next())
            .filter(|s| !s.is_empty())
            .map(|s| s.split(['?', '#']).next().unwrap_or(s).to_string())
            .or_else(|| part.attachment_name().map(|s| s.to_string()))
            .unwrap_or_else(|| format!("part{idx}"));
        let safe_full = safe_relative_path(&name_hint).unwrap_or_else(|| format!("part{idx}"));
        let safe = safe_full.rsplit('/').next().unwrap_or(&safe_full).to_string();
        let count = used.entry(safe.to_ascii_lowercase()).or_insert(0);
        *count += 1;
        let local = if *count > 1 {
            format!("res/{}_{}", *count, safe)
        } else {
            format!("res/{safe}")
        };

        let is_css = part
            .content_type()
            .is_some_and(|ct| ct.subtype().is_some_and(|s| s.eq_ignore_ascii_case("css")))
            || safe.to_ascii_lowercase().ends_with(".css");
        let data: Vec<u8> = if is_css {
            part.text()
                .map(|t| t.into_owned().into_bytes())
                .unwrap_or_else(|| part.decoded().into_owned())
        } else {
            part.decoded().into_owned()
        };
        if dir.write(&local, &data).is_err() {
            continue;
        }

        let mut keys = Vec::new();
        if let Some(loc) = &location {
            keys.push(loc.clone());
            if let Some(file) = loc.rsplit('/').next() {
                if !file.is_empty() {
                    keys.push(file.to_string());
                }
            }
        }
        if let Some(cid) = &cid {
            keys.push(format!("cid:{cid}"));
        }
        let mime = part
            .content_type()
            .map(|ct| format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("octet-stream")))
            .unwrap_or_else(|| mime_from_name(&safe).to_string());
        let data_uri = format!("data:{mime};base64,{}", base64_encode(&data));
        resources.push(Resource { keys, local, is_css, data_uri });
    }

    // Rewrite CSS url(...) references relative to the CSS file's folder (res/).
    let mut rewritten_css: Vec<(String, String)> = Vec::new();
    for res in resources.iter().filter(|r| r.is_css) {
        if let Ok(css_bytes) = std::fs::read(dir.path().join(&res.local)) {
            let css = decode_text(&css_bytes);
            let rewritten = rewrite_references(&css, &resources, true);
            rewritten_css.push((res.local.clone(), rewritten.clone()));
            let _ = std::fs::write(dir.path().join(&res.local), rewritten.as_bytes());
        }
    }

    let mut rewritten = rewrite_references(&html, &resources, false);
    // Inline stylesheets: external CSS files are not loaded by MuPDF's HTML handler.
    rewritten = inline_stylesheets(&rewritten, &rewritten_css);
    let index = dir
        .write("index.html", rewritten.as_bytes())
        .map_err(|e| format!("cannot write staged MHTML document: {e}"))?;
    Ok((dir, index))
}

fn lookup(resources: &[Resource], reference: &str, css_relative: bool) -> Option<String> {
    let r = reference.trim();
    if r.is_empty() || r.starts_with("data:") || r.starts_with('#') {
        return None;
    }
    let decoded = percent_decode(r);
    let candidates = [r.to_string(), decoded];
    for cand in &candidates {
        for res in resources {
            if res.keys.iter().any(|k| k == cand || k.eq_ignore_ascii_case(cand)) {
                return Some(local_for(res, css_relative));
            }
        }
    }
    let no_query = candidates[1].split(['?', '#']).next().unwrap_or("").to_string();
    for res in resources {
        for k in &res.keys {
            let kk = percent_decode(k);
            if !no_query.is_empty()
                && (kk.ends_with(&format!("/{no_query}")) || no_query.ends_with(&format!("/{kk}")))
            {
                return Some(local_for(res, css_relative));
            }
        }
    }
    None
}

fn local_for(res: &Resource, css_relative: bool) -> String {
    if !res.is_css {
        return res.data_uri.clone();
    }
    if css_relative {
        res.local.strip_prefix("res/").unwrap_or(&res.local).to_string()
    } else {
        res.local.clone()
    }
}

/// Rewrites src/href/background attributes and url(...) references to local files.
/// css_relative: true when rewriting a CSS file stored in res/.
pub(crate) fn rewrite_references(input: &str, resources: &[Resource], css_relative: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let mut i = 0;
    while i < bytes.len() {
        let rest_lower = &lower[i..];
        let attr = ["src", "href", "background"].iter().find(|a| {
            rest_lower.starts_with(*a)
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
                && rest_lower[a.len()..].trim_start().starts_with('=')
        });
        if let Some(a) = attr {
            let eq = i + a.len() + rest_lower[a.len()..].find('=').unwrap_or(0);
            let mut j = eq + 1;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            let quote = if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                let q = bytes[j];
                j += 1;
                Some(q)
            } else {
                None
            };
            let start = j;
            while j < bytes.len() {
                let c = bytes[j];
                match quote {
                    Some(q) if c == q => break,
                    None if (c as char).is_whitespace() || c == b'>' => break,
                    _ => {}
                }
                j += 1;
            }
            let value = &input[start..j];
            out.push_str(&input[i..start]);
            match lookup(resources, &value.replace("&amp;", "&"), css_relative) {
                Some(local) => out.push_str(&local),
                None => out.push_str(value),
            }
            i = j;
            continue;
        }
        if rest_lower.starts_with("url(") {
            let mut j = i + 4;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            let quote = if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                let q = bytes[j];
                j += 1;
                Some(q)
            } else {
                None
            };
            let start = j;
            while j < bytes.len() && bytes[j] != b')' && quote.is_none_or(|q| bytes[j] != q) {
                j += 1;
            }
            let mut end = j;
            if quote.is_some() {
                while end < bytes.len() && bytes[end] != b')' {
                    end += 1;
                }
            }
            let value = input[start..j].trim();
            out.push_str(&input[i..start]);
            match lookup(resources, &value.replace("&amp;", "&"), css_relative) {
                Some(local) => out.push_str(&local),
                None => out.push_str(&input[start..j]),
            }
            out.push_str(&input[j..end.min(bytes.len())]);
            i = end;
            continue;
        }
        let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&input[i..i + ch_len]);
        i += ch_len;
    }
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


fn mime_from_name(name: &str) -> &'static str {
    let l = name.to_ascii_lowercase();
    if l.ends_with(".png") {
        "image/png"
    } else if l.ends_with(".jpg") || l.ends_with(".jpeg") {
        "image/jpeg"
    } else if l.ends_with(".gif") {
        "image/gif"
    } else if l.ends_with(".svg") {
        "image/svg+xml"
    } else if l.ends_with(".bmp") {
        "image/bmp"
    } else if l.ends_with(".webp") {
        "image/webp"
    } else if l.ends_with(".css") {
        "text/css"
    } else if l.ends_with(".woff") {
        "font/woff"
    } else if l.ends_with(".ttf") {
        "font/ttf"
    } else {
        "application/octet-stream"
    }
}

fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Replaces <link ... href="res/x.css" ...> tags with <style> blocks holding the CSS.
fn inline_stylesheets(html: &str, css: &[(String, String)]) -> String {
    if css.is_empty() {
        return html.to_string();
    }
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while let Some(p) = lower[i..].find("<link") {
        let start = i + p;
        let Some(e) = lower[start..].find('>') else { break };
        let end = start + e + 1;
        let tag = &html[start..end];
        let matched = css.iter().find(|(local, _)| tag.contains(local.as_str()));
        out.push_str(&html[i..start]);
        match matched {
            Some((_, content)) => {
                out.push_str("<style>");
                out.push_str(content);
                out.push_str("</style>");
            }
            None => out.push_str(tag),
        }
        i = end;
    }
    out.push_str(&html[i..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_cid_and_location_references() {
        let resources = vec![
            Resource {
                keys: vec!["http://example.com/style.css".into(), "style.css".into()],
                local: "res/style.css".into(),
                is_css: true,
                data_uri: String::new(),
            },
            Resource {
                keys: vec!["cid:img1@x".into(), "http://example.com/pic.png".into()],
                local: "res/pic.png".into(),
                is_css: false,
                data_uri: "data:image/png;base64,AAAA".into(),
            },
        ];
        let html = r#"<link href="http://example.com/style.css"><img src="cid:img1@x"><img src='pic.png'><a href="https://other/">x</a>"#;
        let out = rewrite_references(html, &resources, false);
        assert!(out.contains(r#"href="res/style.css""#));
        assert!(out.contains(r#"src="data:image/png;base64,AAAA""#));
        assert!(out.contains("src='data:image/png;base64,AAAA'"));
        assert!(out.contains(r#"href="https://other/""#));

        let css = "body { background: url(http://example.com/pic.png); }";
        let css_out = rewrite_references(css, &resources, true);
        assert!(css_out.contains("url(data:image/png;base64,AAAA)"));
    }
}
