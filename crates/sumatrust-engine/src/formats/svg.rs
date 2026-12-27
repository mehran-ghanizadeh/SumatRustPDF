//! Standalone SVG (`.svg`) and SVGZ (`.svgz`) documents.
//!
//! The SVG is normalized with usvg (the same shaper used for inline SVG in HTML), which
//! resolves CSS, `<use>`, transforms, gradients and shapes text (including Persian/Arabic
//! with HarfRust + unicode-bidi) into vector paths. The normalized SVG is staged as a
//! temporary `.svg` file that MuPDF opens with its native SVG document handler, so the
//! page stays vector and renders crisply at any zoom level.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::formats::StagingDir;

/// Decodes SVG bytes: gzip-compressed SVGZ, UTF-8/UTF-16 (with or without BOM), or a legacy code page.
pub fn decode_svg(bytes: &[u8]) -> Result<String, String> {
    if bytes.starts_with(&[0x1F, 0x8B]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut out)
            .map_err(|e| format!("cannot decompress SVGZ: {e}"))?;
        return Ok(crate::formats::decode_text(&out));
    }
    Ok(crate::formats::decode_text(bytes))
}

fn standalone_font_db() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = (*crate::formats::html_fix::svg_font_db()).clone();
        // Standalone drawings often name specific fonts (Arial, Times New Roman, ...);
        // make the installed fonts available while keeping the Persian fallback families.
        if let Ok(entries) = std::fs::read_dir("C:/Windows/Fonts") {
            for entry in entries.flatten() {
                let path = entry.path();
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .unwrap_or_default();
                if matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
                    if let Ok(bytes) = std::fs::read(&path) {
                        db.load_font_data(bytes);
                    }
                }
            }
        }
        Arc::new(db)
    })
    .clone()
}

/// Normalizes an SVG document through usvg, converting text to shaped vector paths.
/// Returns None if usvg cannot parse the document (the original is then used as-is).
pub fn normalize_svg(svg: &str, base_dir: Option<&Path>) -> Option<String> {
    let mut source = svg.trim_start_matches('\u{feff}').to_string();
    for (ent, rep) in [
        ("&nbsp;", "&#160;"),
        ("&hellip;", "&#8230;"),
        ("&rlm;", "&#8207;"),
        ("&lrm;", "&#8206;"),
        ("&zwnj;", "&#8204;"),
        ("&zwj;", "&#8205;"),
    ] {
        if source.contains(ent) {
            source = source.replace(ent, rep);
        }
    }
    if !source.contains("xmlns=") {
        if let Some(pos) = source.find("<svg") {
            source.insert_str(pos + 4, " xmlns=\"http://www.w3.org/2000/svg\"");
        }
    }
    let settings = crate::reflow_fonts::current_reflow_fonts();
    let family = crate::formats::html_fix::svg_persian_family();
    let mut opt = usvg::Options {
        resources_dir: base_dir.map(|d| d.to_path_buf()),
        ..Default::default()
    };
    opt.font_family = family.to_string();
    opt.fontdb = standalone_font_db();
    if settings.override_persian_font {
        opt.style_sheet = Some(format!("text, tspan {{ font-family: \"{family}\" !important; }}"));
    }
    let tree = usvg::Tree::from_str(&source, &opt).ok()?;
    let size = tree.size();
    let mut out = tree.to_string(&usvg::WriteOptions::default());
    // usvg writes the resolved size; make sure width/height are explicit so MuPDF's
    // SVG page bounds match the drawing's aspect ratio exactly.
    if let Some(end) = out.find('>') {
        let head = &out[..end];
        if !head.contains(" width=") || !head.contains(" height=") {
            let mut new_head = head.to_string();
            if !head.contains(" width=") {
                new_head.push_str(&format!(" width=\"{}\"", size.width()));
            }
            if !head.contains(" height=") {
                new_head.push_str(&format!(" height=\"{}\"", size.height()));
            }
            out = format!("{new_head}{}", &out[end..]);
        }
    }
    Some(out)
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(rel) = tag[from..].find(name) {
        let pos = from + rel;
        let before_ok = pos == 0 || tag.as_bytes()[pos - 1].is_ascii_whitespace();
        let rest = &tag[pos + name.len()..];
        let rest_trim = rest.trim_start();
        if before_ok && rest_trim.starts_with('=') {
            let v = rest_trim[1..].trim_start();
            let quote = v.chars().next()?;
            if quote == '"' || quote == '\'' {
                let end = v[1..].find(quote)?;
                return Some(v[1..1 + end].to_string());
            }
        }
        from = pos + name.len();
    }
    None
}

/// MuPDF's SVG renderer has no gradient support (gradient fills come out black), so every
/// gradient paint server is replaced by the solid color of its first stop.
pub fn flatten_gradients(svg: &str) -> String {
    let mut colors: Vec<(String, String)> = Vec::new();
    let mut search = 0;
    while let Some(rel) = svg[search..].find("Gradient") {
        let gpos = search + rel;
        let Some(start) = svg[..gpos].rfind('<') else { break };
        let tag_name_ok = svg[start..].starts_with("<linearGradient") || svg[start..].starts_with("<radialGradient");
        let Some(open_end) = svg[gpos..].find('>').map(|e| gpos + e) else { break };
        if !tag_name_ok {
            search = gpos + 8;
            continue;
        }
        let tag = &svg[start..open_end];
        let id = attr_value(tag, "id");
        let body_end = if tag.ends_with('/') {
            open_end
        } else {
            svg[open_end..].find("Gradient>").map(|e| open_end + e).unwrap_or(svg.len())
        };
        let body = &svg[open_end..body_end.max(open_end)];
        let mut color = None;
        let mut opacity = None;
        if let Some(s) = body.find("<stop") {
            let stop_end = body[s..].find('>').map(|e| s + e).unwrap_or(body.len());
            let stop = &body[s..stop_end];
            color = attr_value(stop, "stop-color");
            opacity = attr_value(stop, "stop-opacity");
            if let Some(style) = attr_value(stop, "style") {
                for decl in style.split(';') {
                    if let Some((k, v)) = decl.split_once(':') {
                        match k.trim() {
                            "stop-color" => color = Some(v.trim().to_string()),
                            "stop-opacity" => opacity = Some(v.trim().to_string()),
                            _ => {}
                        }
                    }
                }
            }
        }
        if let Some(href) = attr_value(tag, "href").or_else(|| attr_value(tag, "xlink:href")) {
            if color.is_none() {
                let hid = href.trim_start_matches('#').to_string();
                color = colors.iter().find(|(i, _)| *i == hid).map(|(_, c)| c.clone());
            }
        }
        let mut color = color.unwrap_or_else(|| "#000000".to_string());
        if opacity.as_deref().is_some_and(|o| o.trim().parse::<f32>().map(|v| v <= 0.0).unwrap_or(false)) {
            color = "none".to_string();
        }
        if let Some(id) = id {
            colors.push((id, color));
        }
        search = body_end.max(gpos + 8);
    }
    if colors.is_empty() {
        return svg.to_string();
    }
    let mut out = svg.to_string();
    for (id, color) in &colors {
        for q in ['"', '\''] {
            out = out.replace(&format!("url({q}#{id}{q})"), color);
        }
        out = out.replace(&format!("url(#{id})"), color);
    }
    out
}

/// Reads an SVG/SVGZ file, normalizes it and stages it as `document.svg`.
pub fn stage_svg(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read SVG file: {e}"))?;
    let text = decode_svg(&bytes)?;
    if !text.contains("<svg") && !text.contains("<SVG") {
        return Err("not an SVG document".into());
    }
    let normalized = normalize_svg(&text, path.parent()).unwrap_or(text);
    let normalized = flatten_gradients(&normalized);
    let dir = StagingDir::create().map_err(|e| e.to_string())?;
    let staged = dir
        .write("document.svg", normalized.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok((dir, staged))
}
