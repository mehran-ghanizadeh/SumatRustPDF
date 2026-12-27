//! Native Markdown (`.md`, `.markdown`, `.mkd`) support.
//!
//! Markdown is converted to a styled HTML document with pulldown-cmark (pure Rust,
//! CommonMark + GitHub Flavored Markdown) and then passed through the same HTML
//! preprocessor used for HTML/EPUB/CHM, so RTL lists and tables, inline SVG,
//! CSS gradient fallbacks and the separate Persian/English font overrides all
//! apply to Markdown documents as well.
//!
//! The generated HTML is written next to the original `.md` file (a hidden sidecar
//! that is deleted when the document closes) so relative images such as
//! `![alt](img.png)` keep resolving. When the folder is read-only the HTML is
//! staged in a temporary directory and relative URLs are rewritten to absolute paths.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::path::{Path, PathBuf};

/// Markdown extensions handled by this module.
pub fn is_markdown_extension(ext: &str) -> bool {
    matches!(ext, "md" | "markdown" | "mkd")
}

fn options() -> Options {
    let mut o = Options::empty();
    o.insert(
        Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_HEADING_ATTRIBUTES,
    );
    o
}

/// GitHub-like stylesheet written for MuPDF's HTML engine (no CSS variables,
/// no flex/grid, no inline-block).
const STYLE: &str = r#"
body { margin: 24pt 28pt; line-height: 1.5; color: #1f2328; }
h1, h2, h3, h4, h5, h6 { margin-top: 18pt; margin-bottom: 8pt; line-height: 1.25; font-weight: bold; }
h1 { font-size: 2em; border-bottom: 1px solid #d1d9e0; padding-bottom: 4pt; }
h2 { font-size: 1.5em; border-bottom: 1px solid #d1d9e0; padding-bottom: 3pt; }
h3 { font-size: 1.25em; }
h4 { font-size: 1em; }
h5 { font-size: 0.875em; }
h6 { font-size: 0.85em; color: #59636e; }
p { margin-top: 0; margin-bottom: 10pt; }
a { color: #0969da; text-decoration: none; }
hr { border: 0; border-top: 1px solid #d1d9e0; margin: 16pt 0; }
blockquote { margin: 0 0 10pt 0; padding: 0 10pt; color: #59636e; border-left: 3px solid #d1d9e0; }
ul, ol { margin-top: 0; margin-bottom: 10pt; padding-left: 24pt; }
li { margin-bottom: 2pt; }
li.task-list-item { list-style-type: none; }
code { font-family: monospace; font-size: 0.9em; background-color: #eff1f3; }
pre { font-family: monospace; font-size: 0.9em; background-color: #f6f8fa; border: 1px solid #d1d9e0; padding: 8pt 10pt; margin: 0 0 10pt 0; direction: ltr; text-align: left; }
pre code { background-color: transparent; font-size: 1em; }
table { border-collapse: collapse; margin-bottom: 10pt; }
th, td { border: 1px solid #d1d9e0; padding: 4pt 8pt; }
th { background-color: #f6f8fa; font-weight: bold; }
img { max-width: 100%; }
del { text-decoration: line-through; }
.footnote-definition { font-size: 0.9em; color: #59636e; border-top: 1px solid #d1d9e0; margin-top: 6pt; }
"#;

/// RTL variant: blockquote bar and list padding move to the right.
const STYLE_RTL: &str = r#"
blockquote { border-left: 0; border-right: 3px solid #d1d9e0; }
ul, ol { padding-left: 0; padding-right: 24pt; }
"#;

fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    escape_text(s, &mut out);
    out
}

/// Collects the visible text of an image's alt content.
fn alt_text<'a, I: Iterator<Item = Event<'a>>>(iter: &mut I) -> String {
    let mut alt = String::new();
    let mut depth = 0usize;
    for ev in iter.by_ref() {
        match ev {
            Event::Start(Tag::Image { .. }) => depth += 1,
            Event::End(TagEnd::Image) => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            Event::Text(t) | Event::Code(t) => alt.push_str(&t),
            Event::SoftBreak | Event::HardBreak => alt.push(' '),
            _ => {}
        }
    }
    alt
}

fn is_url_like(text: &str) -> bool {
    let t = text.trim();
    t.contains("://") || t.starts_with("www.") || t.starts_with("mailto:")
}

/// Decides whether the document is predominantly Persian/Arabic.
///
/// Only visible prose is counted: code blocks, inline code, raw HTML and URL-like
/// text are ignored. RTL is chosen when Arabic/Persian letters are more than 40%
/// of all letters, or at least as many as Latin letters (with at least one).
pub fn detect_rtl(markdown: &str) -> bool {
    let mut arabic = 0usize;
    let mut latin = 0usize;
    let mut code_depth = 0usize;
    for ev in Parser::new_ext(markdown, options()) {
        match ev {
            Event::Start(Tag::CodeBlock(_)) => code_depth += 1,
            Event::End(TagEnd::CodeBlock) => code_depth = code_depth.saturating_sub(1),
            Event::Text(t) if code_depth == 0 && !is_url_like(&t) => {
                for c in t.chars() {
                    if !c.is_alphabetic() {
                        continue;
                    }
                    if super::html_fix::is_arabic_char(c) {
                        arabic += 1;
                    } else if c.is_ascii_alphabetic() || ('\u{00C0}'..='\u{024F}').contains(&c) {
                        latin += 1;
                    }
                }
            }
            _ => {}
        }
    }
    if arabic == 0 {
        return false;
    }
    let total = arabic + latin;
    arabic * 100 > total * 40 || arabic >= latin
}

/// Converts Markdown source to an HTML body fragment.
fn markdown_to_body(markdown: &str, rtl: bool) -> String {
    let mut out = String::with_capacity(markdown.len() * 2);
    let mut iter = Parser::new_ext(markdown, options()).into_iter();
    let mut heading_no = 0usize;
    let mut footnote_numbers: Vec<String> = Vec::new();

    while let Some(ev) = iter.next() {
        match ev {
            Event::Start(tag) => match tag {
                Tag::HtmlBlock => {}
                Tag::Paragraph => out.push_str("<p>"),
                Tag::Heading { level, id, classes, attrs } => {
                    heading_no += 1;
                    let n = level as usize;
                    out.push_str(&format!("<h{n}"));
                    match id {
                        Some(id) if !id.is_empty() => out.push_str(&format!(" id=\"{}\"", escape_attr(&id))),
                        _ => out.push_str(&format!(" id=\"h-{heading_no}\"")),
                    }
                    if !classes.is_empty() {
                        let joined: Vec<String> = classes.iter().map(|c| escape_attr(c)).collect();
                        out.push_str(&format!(" class=\"{}\"", joined.join(" ")));
                    }
                    for (k, v) in attrs {
                        out.push_str(&format!(" {}=\"{}\"", escape_attr(&k), escape_attr(v.as_deref().unwrap_or(""))));
                    }
                    out.push('>');
                }
                Tag::BlockQuote(_) => out.push_str("<blockquote>\n"),
                Tag::CodeBlock(kind) => {
                    out.push_str("<pre dir=\"ltr\"><code");
                    if let pulldown_cmark::CodeBlockKind::Fenced(info) = kind {
                        let lang = info.split_whitespace().next().unwrap_or("");
                        if !lang.is_empty() {
                            out.push_str(&format!(" class=\"language-{}\"", escape_attr(lang)));
                        }
                    }
                    out.push('>');
                }
                Tag::List(start) => {
                    match start {
                        Some(1) => out.push_str("<ol>\n"),
                        Some(n) => out.push_str(&format!("<ol start=\"{n}\">\n")),
                        None => out.push_str("<ul>\n"),
                    }
                }
                Tag::Item => out.push_str("<li>"),
                Tag::FootnoteDefinition(name) => {
                    let number = footnote_number(&mut footnote_numbers, &name);
                    out.push_str(&format!(
                        "<div class=\"footnote-definition\" id=\"fn-{}\"><sup class=\"footnote-definition-label\">{number}</sup> ",
                        escape_attr(&name)
                    ));
                }
                Tag::Table(_) => out.push_str("<table>"),
                Tag::TableHead => out.push_str("<thead><tr>"),
                Tag::TableRow => out.push_str("<tr>"),
                Tag::TableCell => {
                    out.push_str(TABLE_CELL_PLACEHOLDER);
                }
                Tag::Emphasis => out.push_str("<em>"),
                Tag::Strong => out.push_str("<strong>"),
                Tag::Strikethrough => out.push_str("<del>"),
                Tag::Superscript => out.push_str("<sup>"),
                Tag::Subscript => out.push_str("<sub>"),
                Tag::Link { link_type, dest_url, title, .. } => {
                    let href = if link_type == pulldown_cmark::LinkType::Email && !dest_url.starts_with("mailto:") {
                        format!("mailto:{dest_url}")
                    } else {
                        dest_url.to_string()
                    };
                    out.push_str(&format!("<a href=\"{}\"", escape_attr(&href)));
                    if !title.is_empty() {
                        out.push_str(&format!(" title=\"{}\"", escape_attr(&title)));
                    }
                    out.push('>');
                }
                Tag::Image { dest_url, title, .. } => {
                    let alt = alt_text(&mut iter);
                    out.push_str(&format!("<img src=\"{}\" alt=\"{}\"", escape_attr(&dest_url), escape_attr(&alt)));
                    if !title.is_empty() {
                        out.push_str(&format!(" title=\"{}\"", escape_attr(&title)));
                    }
                    out.push_str(" />");
                }
                Tag::DefinitionList => out.push_str("<dl>\n"),
                Tag::DefinitionListTitle => out.push_str("<dt>"),
                Tag::DefinitionListDefinition => out.push_str("<dd>"),
                Tag::MetadataBlock(_) => {}
            },
            Event::End(tag) => match tag {
                TagEnd::HtmlBlock => {}
                TagEnd::Paragraph => out.push_str("</p>\n"),
                TagEnd::Heading(level) => out.push_str(&format!("</h{}>\n", level as usize)),
                TagEnd::BlockQuote(_) => out.push_str("</blockquote>\n"),
                TagEnd::CodeBlock => out.push_str("</code></pre>\n"),
                TagEnd::List(ordered) => {
                    out.push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
                }
                TagEnd::Item => out.push_str("</li>\n"),
                TagEnd::FootnoteDefinition => out.push_str("</div>\n"),
                TagEnd::Table => out.push_str("</table>\n"),
                TagEnd::TableHead => out.push_str("</tr></thead><tbody>\n"),
                TagEnd::TableRow => out.push_str("</tr>\n"),
                TagEnd::TableCell => out.push_str(TABLE_CELL_END_PLACEHOLDER),
                TagEnd::Emphasis => out.push_str("</em>"),
                TagEnd::Strong => out.push_str("</strong>"),
                TagEnd::Strikethrough => out.push_str("</del>"),
                TagEnd::Superscript => out.push_str("</sup>"),
                TagEnd::Subscript => out.push_str("</sub>"),
                TagEnd::Link => out.push_str("</a>"),
                TagEnd::Image => {}
                TagEnd::DefinitionList => out.push_str("</dl>\n"),
                TagEnd::DefinitionListTitle => out.push_str("</dt>\n"),
                TagEnd::DefinitionListDefinition => out.push_str("</dd>\n"),
                TagEnd::MetadataBlock(_) => {}
            },
            Event::Text(t) => escape_text(&t, &mut out),
            Event::Code(t) => {
                out.push_str("<code>");
                escape_text(&t, &mut out);
                out.push_str("</code>");
            }
            Event::Html(h) | Event::InlineHtml(h) => out.push_str(&h),
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak => out.push_str("<br />\n"),
            Event::Rule => out.push_str("<hr />\n"),
            Event::FootnoteReference(name) => {
                let number = footnote_number(&mut footnote_numbers, &name);
                out.push_str(&format!(
                    "<sup class=\"footnote-reference\"><a href=\"#fn-{}\">{number}</a></sup>",
                    escape_attr(&name)
                ));
            }
            Event::TaskListMarker(checked) => {
                // Turn the enclosing <li> into a bullet-less task item.
                if let Some(pos) = out.rfind("<li>") {
                    if out[pos + 4..].trim().is_empty() {
                        out.replace_range(pos..pos + 4, "<li class=\"task-list-item\" style=\"list-style-type: none\">");
                    }
                }
                // Inline SVG checkboxes look right in LTR, but MuPDF places inline SVG at the
                // visual left of RTL lines where it overlaps the text, so RTL documents use
                // textual [x] / [ ] markers instead.
                out.push_str(match (rtl, checked) {
                    (false, true) => TASK_CHECKED,
                    (false, false) => TASK_UNCHECKED,
                    (true, true) => TASK_CHECKED_TEXT,
                    (true, false) => TASK_UNCHECKED_TEXT,
                });
            }
            _ => {}
        }
    }
    out
}

/// Task list checkboxes drawn as tiny inline SVG boxes, so they render regardless of
/// which fonts are installed or overridden (font glyphs such as U+2610/U+2611 may be missing).
const TASK_CHECKED: &str = "<svg class=\"task-marker\" width=\"11\" height=\"11\" viewBox=\"0 0 12 12\" xmlns=\"http://www.w3.org/2000/svg\"><rect x=\"0.6\" y=\"0.6\" width=\"10.8\" height=\"10.8\" rx=\"2\" fill=\"#0969da\" stroke=\"#0969da\" stroke-width=\"1.2\"/><path d=\"M3 6.3 L5.1 8.4 L9 3.9\" fill=\"none\" stroke=\"#ffffff\" stroke-width=\"1.6\"/></svg> ";
const TASK_CHECKED_TEXT: &str = "<bdi class=\"task-marker\">[x]</bdi> ";
const TASK_UNCHECKED: &str = "<svg class=\"task-marker\" width=\"11\" height=\"11\" viewBox=\"0 0 12 12\" xmlns=\"http://www.w3.org/2000/svg\"><rect x=\"0.6\" y=\"0.6\" width=\"10.8\" height=\"10.8\" rx=\"2\" fill=\"#ffffff\" stroke=\"#6e7781\" stroke-width=\"1.2\"/></svg> ";
const TASK_UNCHECKED_TEXT: &str = "<bdi class=\"task-marker\">[&nbsp;]</bdi> ";

const TABLE_CELL_PLACEHOLDER: &str = "\u{0}td\u{0}";
const TABLE_CELL_END_PLACEHOLDER: &str = "\u{0}/td\u{0}";

fn footnote_number(numbers: &mut Vec<String>, name: &str) -> usize {
    if let Some(i) = numbers.iter().position(|n| n == name) {
        i + 1
    } else {
        numbers.push(name.to_string());
        numbers.len()
    }
}

/// Re-runs the parser to resolve table cell tags (th/td) and column alignments,
/// replacing the placeholders emitted by `markdown_to_body` in order.
fn resolve_table_cells(markdown: &str, body: String) -> String {
    use pulldown_cmark::Alignment;
    let mut cells: Vec<(bool, Alignment)> = Vec::new();
    let mut aligns: Vec<Alignment> = Vec::new();
    let mut in_head = false;
    let mut idx = 0usize;
    for ev in Parser::new_ext(markdown, options()) {
        match ev {
            Event::Start(Tag::Table(a)) => aligns = a,
            Event::Start(Tag::TableHead) => {
                in_head = true;
                idx = 0;
            }
            Event::End(TagEnd::TableHead) => in_head = false,
            Event::Start(Tag::TableRow) => idx = 0,
            Event::Start(Tag::TableCell) => {
                cells.push((in_head, aligns.get(idx).copied().unwrap_or(Alignment::None)));
                idx += 1;
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(body.len());
    let mut rest = body.as_str();
    let mut ci = 0usize;
    while let Some(pos) = rest.find('\u{0}') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if tail.starts_with(TABLE_CELL_PLACEHOLDER) {
            let (head, align) = cells.get(ci).copied().unwrap_or((false, Alignment::None));
            ci += 1;
            let tag = if head { "th" } else { "td" };
            out.push_str(&format!("<{tag}"));
            match align {
                Alignment::Left => out.push_str(" style=\"text-align: left\""),
                Alignment::Center => out.push_str(" style=\"text-align: center\""),
                Alignment::Right => out.push_str(" style=\"text-align: right\""),
                Alignment::None => {}
            }
            out.push('>');
            rest = &tail[TABLE_CELL_PLACEHOLDER.len()..];
        } else if tail.starts_with(TABLE_CELL_END_PLACEHOLDER) {
            // Closing tag matches the opening one: look back at the last opened cell.
            let head = ci.checked_sub(1).and_then(|i| cells.get(i)).map(|c| c.0).unwrap_or(false);
            out.push_str(if head { "</th>" } else { "</td>" });
            rest = &tail[TABLE_CELL_END_PLACEHOLDER.len()..];
        } else {
            out.push('\u{0}');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Converts Markdown text into a complete, styled HTML document.
/// Returns the HTML and whether RTL was detected.
pub fn markdown_to_html(markdown: &str) -> (String, bool) {
    let rtl = detect_rtl(markdown);
    let body = resolve_table_cells(markdown, markdown_to_body(markdown, rtl));
    let title = first_heading_text(markdown).unwrap_or_default();
    let mut html = String::with_capacity(body.len() + STYLE.len() + 512);
    if rtl {
        html.push_str("<!DOCTYPE html>\n<html lang=\"fa\" dir=\"rtl\">\n");
    } else {
        html.push_str("<!DOCTYPE html>\n<html dir=\"ltr\">\n");
    }
    html.push_str("<head><meta charset=\"utf-8\"><title>");
    escape_text(&title, &mut html);
    html.push_str("</title><style>");
    html.push_str(STYLE);
    if rtl {
        html.push_str(STYLE_RTL);
    }
    html.push_str("</style></head>\n<body>\n");
    html.push_str(&body);
    html.push_str("</body>\n</html>\n");
    (html, rtl)
}

fn first_heading_text(markdown: &str) -> Option<String> {
    let mut in_heading = false;
    let mut text = String::new();
    for ev in Parser::new_ext(markdown, options()) {
        match ev {
            Event::Start(Tag::Heading { .. }) => in_heading = true,
            Event::End(TagEnd::Heading(_)) => {
                if !text.trim().is_empty() {
                    return Some(text.trim().to_string());
                }
                in_heading = false;
            }
            Event::Text(t) | Event::Code(t) if in_heading => text.push_str(&t),
            _ => {}
        }
    }
    None
}


fn mime_from_name(name: &str) -> Option<&'static str> {
    let l = name.to_ascii_lowercase();
    let l = l.split(['?', '#']).next().unwrap_or("");
    Some(if l.ends_with(".png") {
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
    } else {
        return None;
    })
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

fn unescape_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Embeds local images referenced by `<img src="...">` as `data:` URIs.
///
/// MuPDF's HTML handler does not load external files, so relative images next to
/// the Markdown file (and absolute local paths) are inlined. Remote URLs and
/// existing data URIs are left unchanged, as are images that cannot be read.
pub fn inline_local_images(html: &str, base_dir: Option<&Path>) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<img") {
        let start = pos + rel;
        let Some(end_rel) = lower[start..].find('>') else { break };
        let end = start + end_rel;
        let tag = &html[start..end];
        out.push_str(&html[pos..start]);
        match img_src_span(tag).and_then(|(s, e)| {
            let src = unescape_attr(tag[s..e].trim());
            local_image_data_uri(&src, base_dir).map(|uri| (s, e, uri))
        }) {
            Some((s, e, uri)) => {
                out.push_str(&tag[..s]);
                out.push_str(&uri);
                out.push_str(&tag[e..]);
            }
            None => out.push_str(tag),
        }
        pos = end;
    }
    out.push_str(&html[pos..]);
    out
}

/// Byte span of the src attribute value inside an `<img ...` tag.
fn img_src_span(tag: &str) -> Option<(usize, usize)> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 4;
    while let Some(rel) = lower[from..].find("src") {
        let at = from + rel;
        let before_ok = lower.as_bytes()[at - 1].is_ascii_whitespace();
        let mut j = at + 3;
        while j < lower.len() && lower.as_bytes()[j].is_ascii_whitespace() {
            j += 1;
        }
        if before_ok && lower.as_bytes().get(j) == Some(&b'=') {
            j += 1;
            while j < lower.len() && lower.as_bytes()[j].is_ascii_whitespace() {
                j += 1;
            }
            let quote = *tag.as_bytes().get(j)?;
            if quote == b'"' || quote == b'\'' {
                let vs = j + 1;
                let ve = tag[vs..].find(quote as char)? + vs;
                return Some((vs, ve));
            }
            let vs = j;
            let ve = tag[vs..].find(|c: char| c.is_ascii_whitespace()).map(|k| k + vs).unwrap_or(tag.len());
            return Some((vs, ve));
        }
        from = at + 3;
    }
    None
}

fn local_image_data_uri(src: &str, base_dir: Option<&Path>) -> Option<String> {
    let lower = src.to_ascii_lowercase();
    if src.is_empty()
        || lower.starts_with("data:")
        || lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("//")
    {
        return None;
    }
    let raw = if lower.starts_with("file:///") {
        percent_decode(&src[8..])
    } else if lower.starts_with("file://") {
        percent_decode(&src[7..])
    } else {
        percent_decode(src)
    };
    let raw = raw.split(['?', '#']).next().unwrap_or("").to_string();
    let mime = mime_from_name(&raw)?;
    let p = Path::new(&raw);
    let is_abs = p.is_absolute() || (raw.len() > 1 && raw.as_bytes()[1] == b':') || raw.starts_with('/') || raw.starts_with('\\');
    let full: PathBuf = if is_abs {
        PathBuf::from(raw.replace('/', std::path::MAIN_SEPARATOR_STR))
    } else {
        base_dir?.join(raw.replace('/', std::path::MAIN_SEPARATOR_STR))
    };
    let data = std::fs::read(&full).ok()?;
    if data.len() > 64 * 1024 * 1024 {
        return None;
    }
    Some(format!("data:{mime};base64,{}", base64_encode(&data)))
}

/// Where the generated HTML was placed.
#[derive(Debug)]
pub enum MarkdownStaging {
    /// Hidden sidecar next to the original file (relative resources resolve).
    Sidecar(super::html_fix::SidecarFile),
    /// Temporary directory used when the original folder is not writable.
    Temp(super::StagingDir),
}

/// Reads a Markdown file, converts it to preprocessed HTML and stages it for MuPDF.
pub fn stage_markdown(path: &Path) -> Result<(MarkdownStaging, PathBuf), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read Markdown file: {e}"))?;
    let text = super::decode_text(&bytes);
    let (html, _) = markdown_to_html(&text);
    let base = path.parent();
    let fixed = super::html_fix::preprocess_html_with_base(&html, base).unwrap_or(html);
    let fixed = inline_local_images(&fixed, base);
    match super::html_fix::SidecarFile::create_next_to_as(path, fixed.as_bytes(), "html") {
        Ok(side) => {
            let p = side.path().to_path_buf();
            Ok((MarkdownStaging::Sidecar(side), p))
        }
        Err(_) => {
            let dir = super::StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
            let fixed = super::html_fix::absolutize_relative_urls(&fixed, base);
            let staged = dir
                .write("document.html", fixed.as_bytes())
                .map_err(|e| format!("cannot write staged Markdown document: {e}"))?;
            Ok((MarkdownStaging::Temp(dir), staged))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_gfm_features_with_heading_anchors_and_task_markers() {
        let md = "# Title\n\n## Section {#custom}\n\n| A | B |\n|---|--:|\n| 1 | 2 |\n\n- [x] done\n- [ ] todo\n\n> quoted\n\n~~gone~~ and `code`\n\n```rust\nfn main() {}\n```\n\n[link](https://example.com) ![pic](img.png)\n\nNote[^a]\n\n[^a]: foot\n";
        let (html, rtl) = markdown_to_html(md);
        assert!(!rtl);
        assert!(html.contains("<html dir=\"ltr\">"), "{html}");
        assert!(html.contains("<h1 id=\"h-1\">Title</h1>"), "{html}");
        assert!(html.contains("<h2 id=\"custom\">Section</h2>"), "{html}");
        assert!(html.contains("<th>A</th><th style=\"text-align: right\">B</th>"), "{html}");
        assert!(html.contains("<td>1</td><td style=\"text-align: right\">2</td>"), "{html}");
        assert!(html.contains("<li class=\"task-list-item\" style=\"list-style-type: none\"><svg class=\"task-marker\""), "{html}");
        assert!(html.contains("</svg> todo"), "{html}");
        assert!(html.contains("<blockquote>"), "{html}");
        assert!(html.contains("<del>gone</del>"), "{html}");
        assert!(html.contains("<pre dir=\"ltr\"><code class=\"language-rust\">"), "{html}");
        assert!(html.contains("<a href=\"https://example.com\">link</a>"), "{html}");
        assert!(html.contains("<img src=\"img.png\" alt=\"pic\" />"), "{html}");
        assert!(html.contains("footnote-reference"), "{html}");
        assert!(!html.contains('\u{0}'), "{html}");
        assert!(!html.contains("<input"), "{html}");
    }

    #[test]
    fn detects_persian_documents_as_rtl_ignoring_code_and_urls() {
        let fa = "# راهنمای فارسی\n\nاین یک متن فارسی است که کلمات English و Rust دارد.\n\n```\nfn main() { println!(\"hello world from rust code\"); }\n```\n\nhttps://example.com/some/very/long/english/url\n";
        let (html, rtl) = markdown_to_html(fa);
        assert!(rtl);
        assert!(html.contains("<html lang=\"fa\" dir=\"rtl\">"), "{html}");
        assert!(html.contains("border-right: 3px solid"), "{html}");
        assert!(!detect_rtl("# English\n\nMostly English text with one کلمه.\n"));
        assert!(!detect_rtl("plain english"));
        assert!(detect_rtl("سلام"));
    }

    #[test]
    fn stages_markdown_next_to_source_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("sumatrust-md-stage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.markdown");
        std::fs::write(&path, "# سلام\n\n![x](pic.png)\n".as_bytes()).unwrap();
        let sidecar_path;
        {
            let (staging, html) = stage_markdown(&path).expect("stage");
            assert!(matches!(staging, MarkdownStaging::Sidecar(_)));
            assert_eq!(html.extension().and_then(|e| e.to_str()), Some("html"));
            assert_eq!(html.parent(), Some(dir.as_path()));
            let text = std::fs::read_to_string(&html).unwrap();
            assert!(text.contains("dir=\"rtl\""), "{text}");
            assert!(text.contains("sr-fa"), "Persian runs should be marked: {text}");
            sidecar_path = html;
        }
        assert!(!sidecar_path.exists(), "sidecar removed on drop");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
