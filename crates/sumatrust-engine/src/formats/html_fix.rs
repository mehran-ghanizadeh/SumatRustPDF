//! HTML/XHTML preprocessing for MuPDF's limited HTML engine.
//!
//! MuPDF paints inline SVG <text> without Arabic joining or bidi reordering, always draws
//! list markers on the left, lays table columns out left-to-right, treats text-align as
//! logical inside RTL content (so `text-align:right` ends up on the left), and ignores CSS
//! custom properties. This module rewrites reflowable HTML so such documents display correctly:
//!
//! * inline <svg> containing Arabic/Persian text is shaped with HarfRust + unicode-bidi (usvg)
//!   and converted to vector <path> outlines,
//! * RTL <ul>/<ol> get bullets/numbers inserted at the logical start (right side),
//! * RTL <table> rows get their cells reversed and visually right-aligned,
//! * simple CSS custom properties (`var(--x)`) are resolved.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Returns true when `c` is an Arabic/Persian letter or mark.
pub fn is_arabic_char(c: char) -> bool {
    matches!(c as u32,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

fn contains_arabic(s: &str) -> bool {
    s.chars().any(is_arabic_char)
}


// ---------------------------------------------------------------------------
// Script-aware font separation: wrap Arabic/Persian runs in <span class="sr-fa">.
//
// Windows Latin fonts (Segoe UI, Arial, ...) also contain Arabic glyphs and the
// embedded Persian fonts contain Latin glyphs, so a single CSS font-family stack
// always lets the first family paint both scripts. Marking each Arabic/Persian
// run lets the user CSS give those runs their own font (see reflow_fonts.rs).
// A run never ends inside a word: ZWNJ/ZWJ, tatweel, Arabic diacritics, Arabic
// digits and entities stay attached to the letters around them, so joining and
// bidi ordering are unchanged.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptKind {
    Arabic,
    Joiner,
    Latin,
    Neutral,
}

fn classify_char(c: char) -> ScriptKind {
    let u = c as u32;
    if is_arabic_char(c) || (0x0870..=0x089F).contains(&u) {
        // Arabic digits, punctuation, tatweel and diacritics live in these blocks too.
        ScriptKind::Arabic
    } else if u == 0x200C || u == 0x200D {
        ScriptKind::Joiner
    } else if c.is_alphabetic() || c.is_ascii_digit() {
        ScriptKind::Latin
    } else {
        ScriptKind::Neutral
    }
}

fn named_entity_char(name: &str) -> Option<char> {
    Some(match name {
        "zwnj" => '\u{200C}',
        "zwj" => '\u{200D}',
        "nbsp" => '\u{A0}',
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "rlm" => '\u{200F}',
        "lrm" => '\u{200E}',
        "hellip" => '\u{2026}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "laquo" => '\u{AB}',
        "raquo" => '\u{BB}',
        _ => return None,
    })
}

/// Parses an entity reference at the given offset (which points at '&').
/// Returns (end offset, decoded character).
fn entity_at(text: &str, start: usize) -> Option<(usize, char)> {
    let rest = &text[start + 1..];
    let semi = rest.find(';')?;
    if semi == 0 || semi > 10 {
        return None;
    }
    let body = &rest[..semi];
    let c = if let Some(num) = body.strip_prefix('#') {
        let v = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        char::from_u32(v)?
    } else {
        if !body.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        named_entity_char(body)?
    };
    Some((start + 1 + semi + 1, c))
}

/// Wraps Arabic/Persian runs of one text node. Returns None when nothing changed.
fn wrap_text_node(text: &str) -> Option<String> {
    if !contains_arabic(text) && !text.contains("&#") {
        return None;
    }
    let mut toks: Vec<(usize, usize, ScriptKind)> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text.as_bytes()[i] == b'&' {
            if let Some((end, c)) = entity_at(text, i) {
                toks.push((i, end, classify_char(c)));
                i = end;
                continue;
            }
        }
        let c = text[i..].chars().next().unwrap();
        let end = i + c.len_utf8();
        toks.push((i, end, classify_char(c)));
        i = end;
    }
    if !toks.iter().any(|t| t.2 == ScriptKind::Arabic) {
        return None;
    }

    // Neutrals/joiners between two Arabic tokens join the Arabic run; neutrals
    // between Arabic and Latin stay outside the span.
    let n = toks.len();
    let strong = |t: &(usize, usize, ScriptKind)| t.2 == ScriptKind::Arabic || t.2 == ScriptKind::Latin;
    let mut arabic_tok = vec![false; n];
    for k in 0..n {
        match toks[k].2 {
            ScriptKind::Arabic => arabic_tok[k] = true,
            ScriptKind::Latin => {}
            ScriptKind::Joiner | ScriptKind::Neutral => {
                let prev = toks[..k].iter().rev().find(|t| strong(t)).map(|t| t.2 == ScriptKind::Arabic);
                let next = toks[k + 1..].iter().find(|t| strong(t)).map(|t| t.2 == ScriptKind::Arabic);
                arabic_tok[k] = match (prev, next) {
                    (Some(p), Some(q)) => p && q,
                    (Some(p), None) => p,
                    (None, Some(q)) => q,
                    (None, None) => false,
                };
            }
        }
    }

    let is_space = |idx: usize| {
        toks[idx].2 == ScriptKind::Neutral
            && text[toks[idx].0..toks[idx].1].chars().all(|c| c.is_whitespace())
    };
    let mut out = String::with_capacity(text.len() + 32);
    let mut k = 0;
    let mut changed = false;
    while k < n {
        if !arabic_tok[k] {
            out.push_str(&text[toks[k].0..toks[k].1]);
            k += 1;
            continue;
        }
        let mut e = k;
        while e + 1 < n && arabic_tok[e + 1] {
            e += 1;
        }
        let mut s = k;
        while s <= e && is_space(s) {
            out.push_str(&text[toks[s].0..toks[s].1]);
            s += 1;
        }
        let mut e2 = e;
        while e2 > s && is_space(e2) {
            e2 -= 1;
        }
        if s <= e2 && (s..=e2).any(|x| toks[x].2 == ScriptKind::Arabic) {
            out.push_str("<span class=\"sr-fa\">");
            out.push_str(&text[toks[s].0..toks[e2].1]);
            out.push_str("</span>");
            changed = true;
        } else if s <= e2 {
            out.push_str(&text[toks[s].0..toks[e2].1]);
        }
        for x in (e2 + 1)..=e {
            out.push_str(&text[toks[x].0..toks[x].1]);
        }
        k = e + 1;
    }
    if changed { Some(out) } else { None }
}

fn is_skipped_content_tag(name: &str) -> bool {
    matches!(name, "script" | "style" | "svg" | "title" | "textarea")
}

/// Wraps Arabic/Persian runs in the text nodes of an HTML document.
pub fn wrap_arabic_runs(html: &str) -> String {
    if !contains_arabic(html) && !html.contains("&#") {
        return html.to_string();
    }
    let b = html.as_bytes();
    let mut out = String::with_capacity(html.len() + 64);
    let mut i = 0;
    let mut text_start = 0;
    let flush = |out: &mut String, text: &str| match wrap_text_node(text) {
        Some(w) => out.push_str(&w),
        None => out.push_str(text),
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            flush(&mut out, &html[text_start..i]);
            let end = html[i + 4..].find("-->").map(|p| i + 4 + p + 3).unwrap_or(b.len());
            out.push_str(&html[i..end]);
            i = end;
            text_start = i;
            continue;
        }
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            flush(&mut out, &html[text_start..i]);
            let end = html[i..].find('>').map(|p| i + p + 1).unwrap_or(b.len());
            out.push_str(&html[i..end]);
            i = end;
            text_start = i;
            continue;
        }
        let mut j = i + 1;
        let closing = j < b.len() && b[j] == b'/';
        if closing {
            j += 1;
        }
        if j >= b.len() || !b[j].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let name_start = j;
        while j < b.len() && is_name_char(b[j]) {
            j += 1;
        }
        let name = html[name_start..j].to_ascii_lowercase();
        let mut quote: Option<u8> = None;
        let mut k = j;
        while k < b.len() {
            let c = b[k];
            match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    }
                }
                None => {
                    if c == b'"' || c == b'\'' {
                        quote = Some(c);
                    } else if c == b'>' {
                        break;
                    }
                }
            }
            k += 1;
        }
        if k >= b.len() {
            break;
        }
        let self_closing = b[k - 1] == b'/';
        let end = k + 1;
        flush(&mut out, &html[text_start..i]);
        if !closing && !self_closing && is_skipped_content_tag(&name) {
            let mut depth = 1usize;
            let mut pos = end;
            let mut close_end = b.len();
            let close_pat = format!("</{name}");
            let open_pat = format!("<{name}");
            while pos < b.len() {
                let Some(rel) = html[pos..].find('<') else { break };
                let p = pos + rel;
                let rest = html[p..].to_ascii_lowercase();
                if rest.starts_with(&close_pat)
                    && rest[close_pat.len()..].chars().next().map(|c| c == '>' || c.is_whitespace()).unwrap_or(true)
                {
                    depth -= 1;
                    let e = html[p..].find('>').map(|x| p + x + 1).unwrap_or(b.len());
                    if depth == 0 {
                        close_end = e;
                        break;
                    }
                    pos = e;
                    continue;
                } else if name == "svg"
                    && rest.starts_with(&open_pat)
                    && rest[open_pat.len()..].chars().next().map(|c| c == '>' || c == '/' || c.is_whitespace()).unwrap_or(false)
                {
                    let e = html[p..].find('>').map(|x| p + x + 1).unwrap_or(b.len());
                    if !html[p..e].ends_with("/>") {
                        depth += 1;
                    }
                    pos = e;
                    continue;
                }
                pos = p + 1;
            }
            out.push_str(&html[i..close_end]);
            i = close_end;
            text_start = i;
            continue;
        }
        out.push_str(&html[i..end]);
        i = end;
        text_start = i;
    }
    flush(&mut out, &html[text_start..]);
    out
}

/// Preprocesses an HTML document. Returns None when nothing needed changing.
fn preprocess_html_extra(html: &str, extra_css: &str, append_extra: bool) -> Option<String> {
    let mut out = html.to_string();
    let mut changed = false;

    if out.contains("var(") {
        let resolved = resolve_css_variables(&out);
        if resolved != out {
            out = resolved;
            changed = true;
        }
    }

    let lower = out.to_ascii_lowercase();
    let svg_text = lower.contains("<svg") && contains_arabic(&out);
    let lists_or_tables = (lower.contains("<li") || lower.contains("<table"))
        && (contains_arabic(&out) || lower.contains("rtl"));
    if svg_text || lists_or_tables {
        // Pass 1: SVG text and list markers.
        let pass1 = rewrite_structure(&out, false);
        // Pass 2: RTL tables (after markers were inserted into cells).
        let pass2 = rewrite_structure(&pass1, true);
        if pass2 != out {
            out = pass2;
            changed = true;
        }
    }

    let gradients = rewrite_gradients_in_html(&out);
    if gradients != out {
        out = gradients;
        changed = true;
    }

    let mut fixed = fix_inline_block(&out, extra_css);
    if append_extra {
        let extra_resolved = resolve_css_variables_with(extra_css, &out);
        let mut overrides = inline_block_overrides(extra_css);
        overrides.push_str(&gradient_overrides(&extra_resolved));
        if !overrides.is_empty() {
            // Linked stylesheets are not modified on disk; override only their inline-block rules.
            let block = format!("<style data-sumatrust=\"linked\">\n{overrides}</style>");
            let lower = fixed.to_ascii_lowercase();
            match lower.rfind("</body>") {
                Some(pos) => fixed.insert_str(pos, &block),
                None => fixed.push_str(&block),
            }
        }
    }
    if fixed != out {
        out = fixed;
        changed = true;
    }

    let wrapped = wrap_arabic_runs(&out);
    if wrapped != out {
        out = wrapped;
        changed = true;
    }

    if changed { Some(out) } else { None }
}

/// Preprocesses an HTML document. Returns None when nothing needed changing.
pub fn preprocess_html(html: &str) -> Option<String> {
    preprocess_html_extra(html, "", false)
}

// ---------------------------------------------------------------------------
// CSS custom properties
// ---------------------------------------------------------------------------

fn collect_custom_properties(html: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < html.len() {
        let Some(pos) = html[i..].find("--") else { break };
        let start = i + pos;
        let prev_ok = start == 0
            || matches!(bytes[start - 1], b'{' | b';' | b' ' | b'\n' | b'\r' | b'\t' | b'"' | b'\'');
        let mut j = start + 2;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_') {
            j += 1;
        }
        let name = &html[start..j];
        let mut k = j;
        while k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
            k += 1;
        }
        if prev_ok && name.len() > 2 && k < bytes.len() && bytes[k] == b':' {
            let value_start = k + 1;
            let mut v = value_start;
            let mut depth = 0;
            while v < bytes.len() {
                match bytes[v] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b';' | b'}' if depth <= 0 => break,
                    b'"' | b'\'' => break,
                    _ => {}
                }
                v += 1;
            }
            let value = html[value_start..v].trim();
            if !value.is_empty() {
                vars.insert(name.to_string(), value.to_string());
            }
            i = v.max(start + 2);
        } else {
            i = start + 2;
        }
    }
    vars
}

fn resolve_css_variables(html: &str) -> String {
    let vars = collect_custom_properties(html);
    if vars.is_empty() {
        return html.to_string();
    }
    let mut out = html.to_string();
    for _ in 0..8 {
        if !out.contains("var(") {
            break;
        }
        let next = replace_var_once(&out, &vars);
        if next == out {
            break;
        }
        out = next;
    }
    out
}

fn replace_var_once(html: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(pos) = rest.find("var(") {
        let boundary_ok = pos == 0 || {
            let p = rest.as_bytes()[pos - 1];
            !(p.is_ascii_alphanumeric() || p == b'-' || p == b'_')
        };
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        if !boundary_ok {
            out.push_str("var(");
            rest = after;
            continue;
        }
        let mut depth = 1;
        let mut end = None;
        for (idx, c) in after.char_indices() {
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
                if depth == 0 {
                    end = Some(idx);
                    break;
                }
            }
        }
        let Some(end) = end else {
            out.push_str("var(");
            rest = after;
            continue;
        };
        let inner = &after[..end];
        let (name, fallback) = match split_top_comma(inner) {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (inner.trim(), None),
        };
        if let Some(v) = vars.get(name) {
            out.push_str(v);
        } else if let Some(f) = fallback {
            out.push_str(f);
        } else {
            out.push_str("var(");
            out.push_str(inner);
            out.push(')');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn split_top_comma(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return Some((&s[..i], &s[i + 1..])),
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tag scanning
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Tag {
    start: usize,
    end: usize,
    name: String,
    closing: bool,
    self_closing: bool,
}

const VOID_TAGS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

fn is_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b':' || b == b'_'
}

/// Scans all tags in document order. Comments, doctypes and processing instructions are skipped.
fn scan_tags(html: &str) -> Vec<Tag> {
    let b = html.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            i = html[i + 4..].find("-->").map(|p| i + 4 + p + 3).unwrap_or(b.len());
            continue;
        }
        let mut j = i + 1;
        let closing = j < b.len() && b[j] == b'/';
        if closing {
            j += 1;
        }
        if j >= b.len() || !b[j].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let name_start = j;
        while j < b.len() && is_name_char(b[j]) {
            j += 1;
        }
        let name = html[name_start..j].to_ascii_lowercase();
        let mut quote: Option<u8> = None;
        let mut k = j;
        while k < b.len() {
            let c = b[k];
            match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    }
                }
                None => {
                    if c == b'"' || c == b'\'' {
                        quote = Some(c);
                    } else if c == b'>' {
                        break;
                    }
                }
            }
            k += 1;
        }
        if k >= b.len() {
            break;
        }
        let self_closing = b[k - 1] == b'/';
        let end = k + 1;
        if !closing && !self_closing && (name == "script" || name == "style" || name == "textarea") {
            let close = format!("</{name}");
            let content_end = html[end..].to_ascii_lowercase().find(&close).map(|p| end + p).unwrap_or(b.len());
            tags.push(Tag { start: i, end, name, closing, self_closing });
            i = content_end;
            continue;
        }
        tags.push(Tag { start: i, end, name, closing, self_closing });
        i = end;
    }
    tags
}

fn tag_source<'a>(html: &'a str, t: &Tag) -> &'a str {
    &html[t.start..t.end]
}

fn attr_span(tag: &str, name: &str) -> Option<(usize, usize, usize)> {
    // returns (attr start, value start, value end)
    let lower = tag.to_ascii_lowercase();
    let b = tag.as_bytes();
    let mut from = 0;
    while let Some(p) = lower[from..].find(name) {
        let at = from + p;
        from = at + name.len();
        let prev_ok = at > 0 && matches!(b[at - 1], b' ' | b'\t' | b'\n' | b'\r');
        if !prev_ok {
            continue;
        }
        let mut k = at + name.len();
        while k < b.len() && b[k].is_ascii_whitespace() {
            k += 1;
        }
        if k >= b.len() || b[k] != b'=' {
            continue;
        }
        k += 1;
        while k < b.len() && b[k].is_ascii_whitespace() {
            k += 1;
        }
        if k >= b.len() {
            return None;
        }
        if b[k] == b'"' || b[k] == b'\'' {
            let q = b[k];
            let s = k + 1;
            let e = tag[s..].find(q as char).map(|x| s + x).unwrap_or(tag.len());
            return Some((at, s, e));
        }
        let s = k;
        let mut e = k;
        while e < b.len() && !b[e].is_ascii_whitespace() && b[e] != b'>' {
            e += 1;
        }
        return Some((at, s, e));
    }
    None
}

fn attr(tag: &str, name: &str) -> Option<String> {
    attr_span(tag, name).map(|(_, s, e)| tag[s..e].replace("&quot;", "\"").replace("&amp;", "&"))
}

fn style_prop(style: &str, prop: &str) -> Option<String> {
    for decl in style.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            if k.trim().eq_ignore_ascii_case(prop) {
                return Some(v.trim().to_ascii_lowercase());
            }
        }
    }
    None
}

fn classes(tag: &str) -> Vec<String> {
    attr(tag, "class")
        .map(|c| c.split_whitespace().map(|s| s.to_string()).collect())
        .unwrap_or_default()
}

/// Sets or replaces an attribute in a tag source.
fn set_attr(tag: &str, name: &str, value: &str) -> String {
    if let Some((_, s, e)) = attr_span(tag, name) {
        let quoted = s > 0 && matches!(tag.as_bytes()[s - 1], b'"' | b'\'');
        if quoted {
            return format!("{}{}{}", &tag[..s], value, &tag[e..]);
        }
        return format!("{}\"{}\"{}", &tag[..s], value, &tag[e..]);
    }
    let trimmed = tag.trim_end_matches('>');
    if let Some(stripped) = trimmed.strip_suffix('/') {
        format!("{} {}=\"{}\"/>", stripped.trim_end(), name, value)
    } else {
        format!("{} {}=\"{}\">", trimmed.trim_end(), name, value)
    }
}

// ---------------------------------------------------------------------------
// CSS rule matching (simple selectors for list-style)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    id: Option<String>,
}

#[derive(Debug, Clone)]
struct Rule {
    chain: Vec<Compound>,
    decls: String,
}

fn parse_compound(s: &str) -> Option<Compound> {
    let mut c = Compound::default();
    let s = s.trim();
    if s.is_empty() || s.contains([':', '[', '*', '>', '+', '~']) {
        return None;
    }
    let mut cur = String::new();
    let mut kind = 't';
    let flush = |kind: char, cur: &str, c: &mut Compound| {
        if cur.is_empty() {
            return;
        }
        match kind {
            't' => c.tag = Some(cur.to_ascii_lowercase()),
            '.' => c.classes.push(cur.to_string()),
            '#' => c.id = Some(cur.to_string()),
            _ => {}
        }
    };
    for ch in s.chars() {
        if ch == '.' || ch == '#' {
            flush(kind, &cur, &mut c);
            cur.clear();
            kind = ch;
        } else {
            cur.push(ch);
        }
    }
    flush(kind, &cur, &mut c);
    Some(c)
}

fn strip_css_comments(css: &str) -> String {
    let mut clean = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(p) = rest.find("/*") {
        clean.push_str(&rest[..p]);
        match rest[p + 2..].find("*/") {
            Some(e) => rest = &rest[p + 2 + e + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    clean.push_str(rest);
    clean
}

fn parse_rules(css: &str) -> Vec<Rule> {
    let clean = strip_css_comments(css);
    let mut rules = Vec::new();
    let b = clean.as_bytes();
    let mut selector = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' {
            let sel = selector.trim().to_string();
            selector.clear();
            let mut depth = 1;
            let mut j = i + 1;
            while j < b.len() && depth > 0 {
                if b[j] == b'{' {
                    depth += 1;
                } else if b[j] == b'}' {
                    depth -= 1;
                }
                j += 1;
            }
            let body_end = j.saturating_sub(1).max(i + 1);
            let body = &clean[i + 1..body_end];
            if sel.starts_with('@') {
                if body.contains('{') {
                    rules.extend(parse_rules(body));
                }
            } else {
                for s in sel.split(',') {
                    let words: Vec<&str> = s.split_whitespace().collect();
                    let parts: Vec<Compound> = words.iter().filter_map(|w| parse_compound(w)).collect();
                    if !parts.is_empty() && parts.len() == words.len() {
                        rules.push(Rule { chain: parts, decls: body.to_string() });
                    }
                }
            }
            i = j;
            continue;
        }
        if b[i] == b'}' {
            selector.clear();
        } else {
            selector.push(clean[i..].chars().next().unwrap_or(' '));
            let ch_len = clean[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            i += ch_len;
            continue;
        }
        i += 1;
    }
    rules
}

#[derive(Debug, Clone)]
struct ElemInfo {
    name: String,
    classes: Vec<String>,
    id: Option<String>,
}

fn compound_matches(c: &Compound, e: &ElemInfo) -> bool {
    if let Some(t) = &c.tag {
        if *t != e.name {
            return false;
        }
    }
    if let Some(id) = &c.id {
        if e.id.as_deref() != Some(id.as_str()) {
            return false;
        }
    }
    c.classes.iter().all(|cl| e.classes.iter().any(|x| x == cl))
}

fn matched_decls<'a>(rules: &'a [Rule], stack: &[ElemInfo], idx: usize) -> Vec<&'a str> {
    let mut out = Vec::new();
    'rule: for r in rules {
        let n = r.chain.len();
        if !compound_matches(&r.chain[n - 1], &stack[idx]) {
            continue;
        }
        let mut pos = idx;
        for part in r.chain[..n - 1].iter().rev() {
            let mut found = false;
            while pos > 0 {
                pos -= 1;
                if compound_matches(part, &stack[pos]) {
                    found = true;
                    break;
                }
            }
            if !found {
                continue 'rule;
            }
        }
        out.push(r.decls.as_str());
    }
    out
}

fn list_style_none(decls: &str) -> Option<bool> {
    let mut result = None;
    for decl in decls.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim().to_ascii_lowercase();
            if k == "list-style-type" {
                result = Some(v.starts_with("none"));
            } else if k == "list-style" {
                result = Some(v.split_whitespace().any(|w| w == "none"));
            }
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Structural rewrite: SVG text, RTL lists, RTL tables
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dir {
    Ltr,
    Rtl,
    Auto,
}

fn explicit_dir(tag: &str) -> Option<Dir> {
    if let Some(style) = attr(tag, "style") {
        if let Some(d) = style_prop(&style, "direction") {
            if d.starts_with("rtl") {
                return Some(Dir::Rtl);
            }
            if d.starts_with("ltr") {
                return Some(Dir::Ltr);
            }
        }
    }
    match attr(tag, "dir").map(|d| d.trim().to_ascii_lowercase()) {
        Some(d) if d == "rtl" => Some(Dir::Rtl),
        Some(d) if d == "ltr" => Some(Dir::Ltr),
        Some(d) if d == "auto" => Some(Dir::Auto),
        _ => None,
    }
}

/// Direction from content: RTL when Arabic letters dominate the strong characters.
fn content_dir(text: &str) -> Option<Dir> {
    let mut rtl = 0usize;
    let mut ltr = 0usize;
    let mut in_tag = false;
    for c in text.chars() {
        if c == '<' {
            in_tag = true;
        } else if c == '>' {
            in_tag = false;
        } else if !in_tag {
            if is_arabic_char(c) {
                if !matches!(c as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9) {
                    rtl += 1;
                }
            } else if c.is_alphabetic() {
                ltr += 1;
            }
        }
    }
    if rtl == 0 && ltr == 0 {
        None
    } else if rtl > ltr {
        Some(Dir::Rtl)
    } else {
        Some(Dir::Ltr)
    }
}

struct OpenElem {
    info: ElemInfo,
    dir: Dir,
}

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

fn resolve_dir(dir: Dir, inner: &str) -> Dir {
    if dir == Dir::Auto {
        content_dir(inner).unwrap_or(Dir::Ltr)
    } else {
        dir
    }
}

fn find_matching_close(tags: &[Tag], open_idx: usize) -> Option<usize> {
    let name = &tags[open_idx].name;
    let mut depth = 0;
    for (i, t) in tags.iter().enumerate().skip(open_idx + 1) {
        if &t.name == name {
            if t.closing {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            } else if !t.self_closing {
                depth += 1;
            }
        }
    }
    None
}

/// End of an <li>: its closing tag, the next <li> at same level, or the closing of its list.
fn find_li_end(tags: &[Tag], li_idx: usize) -> Option<usize> {
    let mut list_depth = 0;
    for (i, t) in tags.iter().enumerate().skip(li_idx + 1) {
        match t.name.as_str() {
            "ul" | "ol" | "menu" => {
                if t.closing {
                    if list_depth == 0 {
                        return Some(i);
                    }
                    list_depth -= 1;
                } else if !t.self_closing {
                    list_depth += 1;
                }
            }
            "li" if list_depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn is_list(name: &str) -> bool {
    matches!(name, "ul" | "ol" | "menu")
}

/// tables_pass=false rewrites SVG text and list markers; tables_pass=true rewrites RTL tables.
fn rewrite_structure(html: &str, tables_pass: bool) -> String {
    let tags = scan_tags(html);
    let mut css = String::new();
    {
        let lower = html.to_ascii_lowercase();
        let mut from = 0;
        while let Some(p) = lower[from..].find("<style") {
            let s = from + p;
            let Some(open_end) = lower[s..].find('>').map(|x| s + x + 1) else { break };
            let close = lower[open_end..].find("</style").map(|x| open_end + x).unwrap_or(lower.len());
            css.push_str(&html[open_end..close]);
            css.push('\n');
            from = close.max(open_end);
            if from >= lower.len() {
                break;
            }
        }
    }
    let rules = parse_rules(&css);

    // Root direction: explicit dir on <html>/<body>, otherwise auto-detect from Arabic content.
    let mut root_dir = Dir::Ltr;
    let mut explicit_root = false;
    for t in &tags {
        if !t.closing && (t.name == "html" || t.name == "body") {
            if let Some(d) = explicit_dir(tag_source(html, t)) {
                root_dir = d;
                explicit_root = true;
                if t.name == "html" {
                    break;
                }
            }
        }
    }
    if !explicit_root && contains_arabic(html) {
        root_dir = Dir::Auto;
    }
    let body_inner = {
        let lower = html.to_ascii_lowercase();
        let s = lower
            .find("<body")
            .and_then(|p| lower[p..].find('>').map(|e| p + e + 1))
            .unwrap_or(0);
        let e = lower.rfind("</body>").unwrap_or(html.len());
        &html[s.min(e)..e]
    };
    root_dir = resolve_dir(root_dir, body_inner);

    let mut edits: Vec<Edit> = Vec::new();
    let mut stack: Vec<OpenElem> = Vec::new();
    // (ordered, next number, active, stack depth of the list element)
    let mut lists: Vec<(bool, i64, bool, usize)> = Vec::new();

    let mut ti = 0;
    while ti < tags.len() {
        let t = &tags[ti];
        if t.closing {
            if let Some(pos) = stack.iter().rposition(|e| e.info.name == t.name) {
                if is_list(&t.name) && lists.last().map(|l| l.3) == Some(pos) {
                    lists.pop();
                }
                stack.truncate(pos);
            }
            ti += 1;
            continue;
        }

        let src = tag_source(html, t);
        let parent_dir = stack.last().map(|e| e.dir).unwrap_or(root_dir);
        let dir = explicit_dir(src).unwrap_or(parent_dir);
        let info = ElemInfo { name: t.name.clone(), classes: classes(src), id: attr(src, "id") };
        let is_void = t.self_closing || VOID_TAGS.contains(&t.name.as_str());

        if t.name == "svg" && !t.self_closing {
            if let Some(close_idx) = find_matching_close(&tags, ti) {
                let svg_end = tags[close_idx].end;
                if !tables_pass {
                    let svg = &html[t.start..svg_end];
                    if contains_arabic(svg) {
                        if let Some(paths) = svg_text_to_paths(svg) {
                            edits.push(Edit { start: t.start, end: svg_end, text: paths });
                        }
                    }
                }
                ti = close_idx + 1;
                continue;
            }
        }

        if is_list(&t.name) {
            let close_idx = find_matching_close(&tags, ti);
            let inner_end = close_idx.map(|c| tags[c].start).unwrap_or(html.len());
            let inner = &html[t.end..inner_end];
            let list_dir = resolve_dir(dir, inner);
            let mut none = false;
            let mut probe: Vec<ElemInfo> = stack.iter().map(|e| e.info.clone()).collect();
            probe.push(info.clone());
            let idx = probe.len() - 1;
            for d in matched_decls(&rules, &probe, idx) {
                if let Some(n) = list_style_none(d) {
                    none = n;
                }
            }
            if let Some(s) = attr(src, "style") {
                if let Some(n) = list_style_none(&s) {
                    none = n;
                }
            }
            let active = !tables_pass && list_dir == Dir::Rtl && !none;
            let start = attr(src, "start").and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(1);
            if active {
                let mut style = attr(src, "style").unwrap_or_default();
                if !style.is_empty() && !style.trim_end().ends_with(';') {
                    style.push(';');
                }
                style.push_str("list-style-type:none;padding-left:0;padding-right:1.4em");
                let tagged = set_attr(src, "style", &style);
                edits.push(Edit { start: t.start, end: t.end, text: tagged });
            }
            if !is_void {
                stack.push(OpenElem { info, dir: list_dir });
                lists.push((t.name == "ol", start, active, stack.len() - 1));
            }
            ti += 1;
            continue;
        }

        if t.name == "li" && !tables_pass {
            if let Some(&(ordered, counter, active, depth)) = lists.last() {
                let direct = stack.len() <= depth + 1 || !stack[depth + 1..].iter().any(|e| e.info.name == "li");
                let value = attr(src, "value").and_then(|v| v.trim().parse::<i64>().ok());
                if active && direct && !t.self_closing {
                    let close_idx = find_li_end(&tags, ti);
                    let inner_end = close_idx.map(|c| tags[c].start).unwrap_or(html.len());
                    let inner = &html[t.end..inner_end];
                    let li_none = attr(src, "style").and_then(|s| list_style_none(&s)).unwrap_or(false);
                    let trimmed = inner.trim_start();
                    let already = trimmed.starts_with('•')
                        || trimmed.starts_with("&#8226;")
                        || trimmed.starts_with("&bull;")
                        || trimmed.starts_with("<span class=\"sumatrust-marker\"");
                    if !li_none && !already {
                        let marker = if ordered {
                            format!("{}.", value.unwrap_or(counter))
                        } else {
                            "&#8226;".to_string()
                        };
                        let insert_at = t.end + (inner.len() - trimmed.len());
                        edits.push(Edit {
                            start: insert_at,
                            end: insert_at,
                            text: format!(
                                "<span class=\"sumatrust-marker\" style=\"margin-left:6px\">{marker}</span> "
                            ),
                        });
                    }
                }
                if direct {
                    if let Some(l) = lists.last_mut() {
                        l.1 = value.unwrap_or(counter) + 1;
                    }
                }
            }
        }

        if t.name == "table" && tables_pass && !t.self_closing {
            if let Some(close_idx) = find_matching_close(&tags, ti) {
                let table_end = tags[close_idx].start;
                let inner = &html[t.end..table_end];
                let table_dir = match explicit_dir(src) {
                    Some(Dir::Auto) => content_dir(inner).unwrap_or(Dir::Ltr),
                    Some(d) => d,
                    None => resolve_dir(dir, inner),
                };
                if table_dir == Dir::Rtl {
                    if let Some(new_inner) = rewrite_rtl_table(html, &tags, ti, close_idx) {
                        edits.push(Edit { start: t.end, end: table_end, text: new_inner });
                    }
                    ti = close_idx + 1;
                    continue;
                }
            }
        }

        if !is_void {
            stack.push(OpenElem { info, dir });
        }
        ti += 1;
    }

    apply_edits(html, edits)
}

fn apply_edits(html: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    let mut out = String::with_capacity(html.len() + 1024);
    let mut pos = 0;
    for e in edits {
        if e.start < pos {
            continue;
        }
        out.push_str(&html[pos..e.start]);
        out.push_str(&e.text);
        pos = e.end;
    }
    out.push_str(&html[pos..]);
    out
}

// ---------------------------------------------------------------------------
// RTL tables
// ---------------------------------------------------------------------------

struct Cell {
    open_start: usize,
    open_end: usize,
    close_end: usize,
    colspan: usize,
    rowspan: usize,
}

fn make_cell(html: &str, open_start: usize, open_end: usize, close_end: usize) -> Cell {
    let src = &html[open_start..open_end];
    let colspan = attr(src, "colspan").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).max(1);
    let rowspan = attr(src, "rowspan").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).max(1);
    Cell { open_start, open_end, close_end, colspan, rowspan }
}

/// Rewrites the inside of an RTL table: reverses cell order in each row and fixes alignment.
fn rewrite_rtl_table(html: &str, tags: &[Tag], open_idx: usize, close_idx: usize) -> Option<String> {
    let inner_start = tags[open_idx].end;
    let inner_end = tags[close_idx].start;
    let inner = &html[inner_start..inner_end];

    let mut rows: Vec<usize> = Vec::new(); // tr open tag indexes
    let mut nested = 0i32;
    let mut i = open_idx + 1;
    while i < close_idx {
        let t = &tags[i];
        if t.name == "table" {
            if t.closing {
                nested -= 1;
            } else if !t.self_closing {
                nested += 1;
            }
        } else if nested == 0 && t.name == "tr" && !t.closing {
            rows.push(i);
        }
        i += 1;
    }

    let mut row_cells: Vec<Vec<Cell>> = Vec::new();
    for (ri, &r) in rows.iter().enumerate() {
        // Row content ends at the next row start, or at a section close, or at table close.
        let mut ce = inner_end;
        let mut j = r + 1;
        let mut nest = 0i32;
        while j < close_idx {
            let t = &tags[j];
            if t.name == "table" {
                if t.closing {
                    nest -= 1;
                } else if !t.self_closing {
                    nest += 1;
                }
            } else if nest == 0
                && ((t.name == "tr") || (t.closing && matches!(t.name.as_str(), "thead" | "tbody" | "tfoot")))
            {
                ce = t.start;
                break;
            }
            j += 1;
        }
        let _ = ri;
        let mut cells = Vec::new();
        let mut j = r + 1;
        let mut nest = 0i32;
        let mut open_cell: Option<(usize, usize)> = None;
        while j < close_idx && tags[j].start < ce {
            let t = &tags[j];
            if t.name == "table" {
                if t.closing {
                    nest -= 1;
                } else if !t.self_closing {
                    nest += 1;
                }
            } else if nest == 0 && (t.name == "td" || t.name == "th") {
                if !t.closing {
                    if let Some((os, oe)) = open_cell.take() {
                        cells.push(make_cell(html, os, oe, t.start));
                    }
                    if t.self_closing {
                        cells.push(make_cell(html, t.start, t.end, t.end));
                    } else {
                        open_cell = Some((t.start, t.end));
                    }
                } else if let Some((os, oe)) = open_cell.take() {
                    cells.push(make_cell(html, os, oe, t.end));
                }
            }
            j += 1;
        }
        if let Some((os, oe)) = open_cell.take() {
            cells.push(make_cell(html, os, oe, ce));
        }
        row_cells.push(cells);
    }

    let has_rowspan = row_cells.iter().flatten().any(|c| c.rowspan > 1);
    let orders: Vec<Vec<usize>> = if has_rowspan {
        reorder_with_rowspan(&row_cells)
    } else {
        row_cells.iter().map(|cells| (0..cells.len()).rev().collect()).collect()
    };

    let mut edits: Vec<Edit> = Vec::new();
    for (ri, cells) in row_cells.iter().enumerate() {
        if cells.is_empty() {
            continue;
        }
        let order = &orders[ri];
        let identity = order.len() != cells.len() || order.iter().enumerate().all(|(k, &v)| k == v);
        if identity || cells.len() < 2 {
            for c in cells {
                let src = &html[c.open_start..c.open_end];
                if let Some(new_tag) = rtl_cell_alignment(src) {
                    edits.push(Edit { start: c.open_start, end: c.open_end, text: new_tag });
                }
                // Nested RTL tables inside the cell.
                nested_tables_in(html, c.open_end, c.close_end, &mut edits);
            }
            continue;
        }
        let row_start = cells[0].open_start;
        let row_end = cells[cells.len() - 1].close_end;
        let mut rebuilt = String::new();
        for (k, &ci) in order.iter().enumerate() {
            let c = &cells[ci];
            if k > 0 {
                rebuilt.push(' ');
            }
            let mut piece = html[c.open_start..c.close_end].to_string();
            let src = &html[c.open_start..c.open_end];
            if let Some(new_tag) = rtl_cell_alignment(src) {
                piece = format!("{new_tag}{}", &html[c.open_end..c.close_end]);
            }
            piece = rewrite_nested_tables(&piece);
            rebuilt.push_str(&piece);
        }
        edits.push(Edit { start: row_start, end: row_end, text: rebuilt });
    }

    if edits.is_empty() {
        return None;
    }
    // Apply edits and cut out the inner range, accounting for length changes.
    let mut sorted = edits;
    sorted.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    let mut out = String::with_capacity(inner.len() + 256);
    let mut pos = inner_start;
    for e in sorted {
        if e.start < pos || e.end > inner_end {
            continue;
        }
        out.push_str(&html[pos..e.start]);
        out.push_str(&e.text);
        pos = e.end;
    }
    out.push_str(&html[pos..inner_end]);
    if out == inner { None } else { Some(out) }
}

fn nested_tables_in(html: &str, start: usize, end: usize, edits: &mut Vec<Edit>) {
    let segment = &html[start..end.min(html.len())];
    if !segment.to_ascii_lowercase().contains("<table") {
        return;
    }
    let rewritten = rewrite_nested_tables(segment);
    if rewritten != segment {
        edits.push(Edit { start, end: end.min(html.len()), text: rewritten });
    }
}

/// Rewrites nested tables inside a fragment (used for tables inside RTL cells).
fn rewrite_nested_tables(fragment: &str) -> String {
    if !fragment.to_ascii_lowercase().contains("<table") {
        return fragment.to_string();
    }
    rewrite_structure(fragment, true)
}

/// Places cells on a grid, mirrors columns, and returns for each row the cell indices in new order.
fn reorder_with_rowspan(rows: &[Vec<Cell>]) -> Vec<Vec<usize>> {
    let mut grid: Vec<Vec<bool>> = vec![Vec::new(); rows.len()];
    let mut placed: Vec<Vec<(usize, usize)>> = vec![Vec::new(); rows.len()];
    let mut width = 0;
    for (r, cells) in rows.iter().enumerate() {
        let mut col = 0;
        for (ci, c) in cells.iter().enumerate() {
            while grid[r].get(col).copied().unwrap_or(false) {
                col += 1;
            }
            for dr in 0..c.rowspan {
                if r + dr < rows.len() {
                    let row = &mut grid[r + dr];
                    if row.len() < col + c.colspan {
                        row.resize(col + c.colspan, false);
                    }
                    for dc in 0..c.colspan {
                        row[col + dc] = true;
                    }
                }
            }
            placed[r].push((col, ci));
            width = width.max(col + c.colspan);
            col += c.colspan;
        }
        width = width.max(grid[r].len());
    }
    placed
        .iter()
        .enumerate()
        .map(|(r, cells)| {
            let mut v: Vec<(usize, usize)> = cells
                .iter()
                .map(|&(col, ci)| {
                    let span = rows[r][ci].colspan;
                    (width.saturating_sub(col + span), ci)
                })
                .collect();
            v.sort_by_key(|&(c, _)| c);
            v.into_iter().map(|(_, ci)| ci).collect()
        })
        .collect()
}

/// MuPDF treats text-align as logical inside RTL content: text-align:right renders on the left
/// and text-align:left renders on the right. Adjust cell tags so the visual alignment is right
/// unless the author explicitly asked for something else.
fn rtl_cell_alignment(src: &str) -> Option<String> {
    let style = attr(src, "style");
    let inline_align = style.as_deref().and_then(|s| style_prop(s, "text-align"));
    let attr_align = attr(src, "align").map(|a| a.trim().to_ascii_lowercase());
    let explicit = inline_align.clone().or(attr_align.clone());
    match explicit.as_deref() {
        Some(a) if a.starts_with("left") => Some(swap_align(src, style.as_deref(), "right")),
        Some(a) if a.starts_with("right") => Some(swap_align(src, style.as_deref(), "left")),
        Some(_) => None,
        None => {
            let mut s = style.clone().unwrap_or_default();
            if !s.is_empty() && !s.trim_end().ends_with(';') {
                s.push(';');
            }
            s.push_str("text-align:left");
            Some(set_attr(src, "style", &s))
        }
    }
}

fn swap_align(src: &str, style: Option<&str>, new: &str) -> String {
    if let Some(s) = style {
        if style_prop(s, "text-align").is_some() {
            let mut out: Vec<String> = Vec::new();
            for decl in s.split(';') {
                if let Some((k, _)) = decl.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("text-align") {
                        out.push(format!("text-align:{new}"));
                        continue;
                    }
                }
                if !decl.trim().is_empty() {
                    out.push(decl.trim().to_string());
                }
            }
            return set_attr(src, "style", &out.join(";"));
        }
    }
    if attr(src, "align").is_some() {
        return set_attr(src, "align", new);
    }
    src.to_string()
}

// ---------------------------------------------------------------------------
// SVG text shaping through usvg (HarfRust + unicode-bidi)
// ---------------------------------------------------------------------------

pub(crate) fn svg_persian_family() -> &'static str {
    let s = crate::reflow_fonts::current_reflow_fonts();
    if s.override_persian_font {
        s.persian_font.family()
    } else {
        "Vazirmatn"
    }
}

pub(crate) fn svg_font_db() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Mutex<HashMap<String, Arc<usvg::fontdb::Database>>>> = OnceLock::new();
    let settings = crate::reflow_fonts::current_reflow_fonts();
    let key = format!("{settings:?}");
    let cache = DB.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(db) = map.get(&key) {
            return db.clone();
        }
    }
    let mut db = usvg::fontdb::Database::new();
    use sumatrust_core::fonts::*;
    for bytes in [
        VAZIRMATN_REGULAR,
        VAZIRMATN_BOLD,
        SAHEL_REGULAR,
        SAHEL_BOLD,
        ESTEDAD_REGULAR,
        ESTEDAD_BOLD,
        GANDOM_REGULAR,
    ] {
        db.load_font_data(bytes.to_vec());
    }
    let latin: Vec<&str> = if settings.override_english_font {
        vec![settings.english_font.regular_path(), settings.english_font.bold_path()]
    } else {
        vec![
            "C:/Windows/Fonts/segoeui.ttf",
            "C:/Windows/Fonts/segoeuib.ttf",
            "C:/Windows/Fonts/tahoma.ttf",
            "C:/Windows/Fonts/arial.ttf",
        ]
    };
    for p in latin {
        if let Ok(bytes) = std::fs::read(p) {
            db.load_font_data(bytes);
        }
    }
    let persian = svg_persian_family();
    db.set_sans_serif_family(persian);
    db.set_serif_family(persian);
    let db = Arc::new(db);
    if let Ok(mut map) = cache.lock() {
        map.insert(key, db.clone());
    }
    db
}

/// Converts text in an SVG fragment into shaped vector paths. Returns None on failure.
fn svg_text_to_paths(svg: &str) -> Option<String> {
    let mut source = svg.to_string();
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
        source = source.replacen("<svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"", 1);
        source = source.replacen("<SVG", "<svg xmlns=\"http://www.w3.org/2000/svg\"", 1);
    }
    let settings = crate::reflow_fonts::current_reflow_fonts();
    let family = svg_persian_family();
    let mut opt = usvg::Options::default();
    opt.font_family = family.to_string();
    opt.fontdb = svg_font_db();
    if settings.override_persian_font {
        opt.style_sheet = Some(format!("text, tspan {{ font-family: \"{family}\" !important; }}"));
    }
    let tree = usvg::Tree::from_str(&source, &opt).ok()?;
    let mut out = tree.to_string(&usvg::WriteOptions::default());
    if out.contains("<text") {
        return None;
    }
    let open_end = svg.find('>')?;
    let orig_open = &svg[..open_end];
    if let Some(end) = out.find('>') {
        let mut head = out[..end].to_string();
        if let Some(vb) = attr(orig_open, "viewBox").or_else(|| attr(orig_open, "viewbox")) {
            if !head.contains("viewBox") {
                head.push_str(&format!(" viewBox=\"{vb}\""));
            }
        }
        for a in ["class", "style", "id", "width", "height"] {
            if let Some(v) = attr(orig_open, a) {
                head = set_attr(&format!("{head}>"), a, &v.replace('"', "&quot;"));
                head = head.trim_end_matches('>').to_string();
            }
        }
        out = format!("{head}{}", &out[end..]);
    }
    Some(out)
}


// ---------------------------------------------------------------------------
// display:inline-block -> display:inline
//
// MuPDF's HTML engine does not support inline-block and lays such boxes out as
// blocks, so <span class="fa">, <code>, .badge and .pill break onto their own
// full-width lines. Rewriting them to display:inline keeps them in the text flow.
// Block-level elements (e.g. <p class="fa">) that were inline-block are pinned to
// display:block so they keep starting on their own line.
// ---------------------------------------------------------------------------


/// MuPDF paints backgrounds only for block boxes, so an inline-block badge that
/// becomes inline loses its background. If such a rule paints light text (e.g.
/// white) on a solid background, recolor the text with that background color so
/// the label stays visible.
fn recolor_invisible_inline_labels(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    if !lower.contains("inline-block") {
        return css.to_string();
    }
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' {
            let mut depth = 1;
            let mut j = i + 1;
            while j < b.len() && depth > 0 {
                if b[j] == b'{' { depth += 1; }
                if b[j] == b'}' { depth -= 1; }
                j += 1;
            }
            let body_end = j.saturating_sub(1).max(i + 1);
            let body = &css[i + 1..body_end];
            out.push('{');
            if !body.contains('{') {
                out.push_str(&recolor_rule_body(body));
            } else {
                out.push_str(&recolor_invisible_inline_labels(body));
            }
            if body_end < css.len() && css.as_bytes()[body_end] == b'}' {
                out.push('}');
                i = body_end + 1;
            } else {
                i = j;
            }
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decl_value(decls: &str, prop: &str) -> Option<String> {
    let mut result = None;
    for decl in decls.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            if k.trim().eq_ignore_ascii_case(prop) {
                result = Some(v.trim().to_string());
            }
        }
    }
    result
}

fn parse_css_color(v: &str) -> Option<(u8, u8, u8, f32)> {
    let v = v.trim().to_ascii_lowercase();
    let v = v.split("!important").next().unwrap_or("").trim().to_string();
    if v == "white" { return Some((255, 255, 255, 1.0)); }
    if let Some(hex) = v.strip_prefix('#') {
        let hex: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.to_string() };
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some((r, g, b, 1.0));
        }
        return None;
    }
    None
}

fn recolor_rule_body(body: &str) -> String {
    let Some((d, _)) = display_decl(body) else { return body.to_string() };
    if d != "inline-block" {
        return body.to_string();
    }
    let Some(color) = decl_value(body, "color") else { return body.to_string() };
    let Some((r, g, b, _)) = parse_css_color(&color) else { return body.to_string() };
    let lum = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
    if lum < 220.0 {
        return body.to_string();
    }
    let bg = decl_value(body, "background-color").or_else(|| decl_value(body, "background"));
    let Some(bg) = bg else { return body.to_string() };
    let Some((br, bgc, bb, ba)) = parse_css_color(&bg) else { return body.to_string() };
    if ba < 0.9 {
        return body.to_string();
    }
    let bg_lum = 0.299 * br as f32 + 0.587 * bgc as f32 + 0.114 * bb as f32;
    if bg_lum > 200.0 {
        return body.to_string();
    }
    let bg_clean = bg.split("!important").next().unwrap_or("").trim();
    format!("{body};color:{bg_clean} !important")
}
fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

// ---------------------------------------------------------------------------
// CSS gradient fallback
// ---------------------------------------------------------------------------

/// MuPDF's HTML engine ignores CSS gradients, so "background: linear-gradient(...)"
/// leaves the element transparent while its (often white) text color still applies.
/// This pass replaces gradient backgrounds with the first color stop as a solid color.

const CSS_NAMED_COLORS: &str = "aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan teal thistle tomato transparent turquoise violet wheat white whitesmoke yellow yellowgreen currentcolor";

const GRADIENT_FUNCTIONS: [&str; 4] = [
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "linear-gradient",
    "radial-gradient",
];

/// Index of the ")" matching the "(" at "open", or None.
fn matching_paren(s: &str, open: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut i = open;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Splits on commas that are not inside parentheses or quotes.
fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut quote = 0u8;
    let mut start = 0;
    for i in 0..b.len() {
        let c = b[i];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
        } else if c == b',' && depth == 0 {
            parts.push(&s[start..i]);
            start = i + 1;
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Splits on ASCII whitespace that is not inside parentheses.
fn split_top_level_ws(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for i in 0..b.len() {
        let c = b[i];
        if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
        }
        if c.is_ascii_whitespace() && depth == 0 {
            if let Some(st) = start.take() {
                parts.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        parts.push(&s[st..]);
    }
    parts
}

fn is_number(s: &str) -> bool {
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.chars().any(|c| c.is_ascii_digit())
}

/// A bare number or a number with a CSS unit/percentage (angle, length, position).
fn is_numeric_token(tok: &str) -> bool {
    let t = tok.to_ascii_lowercase();
    let end = t
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || *c == '.' || *c == '+' || *c == '-'))
        .map(|(i, _)| i)
        .unwrap_or(t.len());
    if end == 0 || !is_number(&t[..end]) {
        return false;
    }
    matches!(
        &t[end..],
        "" | "%" | "deg" | "grad" | "rad" | "turn" | "px" | "em" | "rem" | "ex" | "ch" | "vw" | "vh"
            | "vmin" | "vmax" | "cm" | "mm" | "in" | "pt" | "pc" | "q"
    )
}

fn is_named_color(tok: &str) -> bool {
    let t = tok.to_ascii_lowercase();
    CSS_NAMED_COLORS.split(' ').any(|c| c == t)
}

/// If "tok" starts with a color, returns that color without any trailing stop position.
fn color_token(tok: &str) -> Option<String> {
    let t = tok.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(hex) = t.strip_prefix('#') {
        let n = hex.chars().take_while(|c| c.is_ascii_hexdigit()).count();
        if matches!(n, 3 | 4 | 6 | 8) {
            return Some(format!("#{}", &hex[..n]));
        }
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if let Some(open) = lower.find('(') {
        let name = lower[..open].trim();
        let is_color_fn = matches!(
            name,
            "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "lab" | "lch" | "oklab" | "oklch" | "color" | "color-mix"
        );
        if is_color_fn && lower[..open].trim_end() == name {
            let close = matching_paren(t, open)?;
            return Some(t[..=close].to_string());
        }
        return None;
    }
    if is_named_color(t) {
        return Some(t.to_string());
    }
    None
}

/// True when a gradient argument is a direction/angle/shape/size prelude rather than a color stop.
fn is_gradient_prelude(arg: &str) -> bool {
    let a = arg.trim().to_ascii_lowercase();
    if a.starts_with("to ") || a == "to" {
        return true;
    }
    let words = split_top_level_ws(&a);
    if words.iter().any(|w| {
        matches!(
            *w,
            "circle" | "ellipse" | "at" | "closest-side" | "closest-corner" | "farthest-side" | "farthest-corner"
        )
    }) {
        return true;
    }
    // Angle or size list such as "135deg", "0.5turn", "50% 50%".
    let first = words.first().copied().unwrap_or("");
    if !words.is_empty()
        && words.iter().all(|w| is_numeric_token(w))
        && color_token(first).is_none()
    {
        return true;
    }
    false
}

/// First color stop of a gradient argument list.
fn first_gradient_color(args: &str) -> Option<String> {
    for arg in split_top_level_commas(args) {
        let arg = arg.trim();
        if arg.is_empty() || is_gradient_prelude(arg) {
            continue;
        }
        // Interpolation hints ("in oklab", "in hsl longer hue") are not colors.
        if arg.to_ascii_lowercase().starts_with("in ") {
            continue;
        }
        let tokens = split_top_level_ws(arg);
        if let Some(first) = tokens.first() {
            if let Some(color) = color_token(first) {
                return Some(color);
            }
        }
    }
    None
}

/// Finds the next gradient function at or after "from": (start of name, index of "(", index of ")").
fn find_gradient(lower: &str, from: usize) -> Option<(usize, usize, usize)> {
    let mut search = from;
    while let Some(p) = lower[search..].find("gradient(") {
        let g = search + p;
        let open = g + "gradient".len();
        let mut start = g;
        let lb = lower.as_bytes();
        while start > 0 && (is_css_ident_byte(lb[start - 1])) {
            start -= 1;
        }
        let name = &lower[start..g + "gradient".len()];
        let base = name
            .strip_prefix("-webkit-")
            .or_else(|| name.strip_prefix("-moz-"))
            .or_else(|| name.strip_prefix("-o-"))
            .or_else(|| name.strip_prefix("-ms-"))
            .unwrap_or(name);
        if GRADIENT_FUNCTIONS.contains(&base) {
            if let Some(close) = matching_paren(lower, open) {
                return Some((start, open, close));
            }
        }
        search = open + 1;
    }
    None
}

/// Rewrites "background" and "background-image" declarations that use gradients to a solid color.
pub fn rewrite_gradient_css(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    if !lower.contains("gradient(") {
        return css.to_string();
    }
    let lb = lower.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut copied = 0;
    let mut i = 0;
    while i < lb.len() {
        if lb[i..].starts_with(b"background")
            && (i == 0 || !(is_css_ident_byte(lb[i - 1]) || lb[i - 1] == b'.' || lb[i - 1] == b'#'))
        {
            let mut name_end = i + "background".len();
            let is_image = lb[name_end..].starts_with(b"-image");
            if is_image {
                name_end += "-image".len();
            }
            let name_ok = name_end >= lb.len() || !is_css_ident_byte(lb[name_end]);
            let mut k = name_end;
            while k < lb.len() && lb[k].is_ascii_whitespace() {
                k += 1;
            }
            if name_ok && k < lb.len() && lb[k] == b':' {
                // Read the declaration value up to a top-level ';', '}', '{' or end.
                let vstart = k + 1;
                let mut v = vstart;
                let mut depth = 0i32;
                let mut quote = 0u8;
                let mut selector = false;
                while v < lb.len() {
                    let c = lb[v];
                    if quote != 0 {
                        if c == quote {
                            quote = 0;
                        }
                    } else if c == b'"' || c == b'\'' {
                        quote = c;
                    } else if c == b'(' {
                        depth += 1;
                    } else if c == b')' {
                        depth -= 1;
                    } else if depth <= 0 && (c == b';' || c == b'}') {
                        break;
                    } else if depth <= 0 && c == b'{' {
                        selector = true;
                        break;
                    }
                    v += 1;
                }
                if !selector {
                    let value = &css[vstart..v];
                    let vlower = &lower[vstart..v];
                    if let Some((_, open, close)) = find_gradient(vlower, 0) {
                        if let Some(color) = first_gradient_color(&value[open + 1..close]) {
                            let important = vlower.contains("!important");
                            out.push_str(&css[copied..i]);
                            out.push_str(if is_image { "background-color" } else { "background" });
                            out.push_str(&css[name_end..vstart]);
                            let lead = value.len() - value.trim_start().len();
                            out.push_str(&value[..lead]);
                            out.push_str(&color);
                            if important {
                                out.push_str(" !important");
                            }
                            copied = v;
                        }
                    }
                    i = v.max(i + 1);
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&css[copied..]);
    out
}

/// Applies the gradient fallback to <style> blocks and inline style attributes of an HTML document.
fn rewrite_gradients_in_html(html: &str) -> String {
    if !html.to_ascii_lowercase().contains("gradient(") {
        return html.to_string();
    }
    let tags = scan_tags(html);
    let mut edits: Vec<Edit> = Vec::new();
    for (s, e) in style_ranges(html, &tags) {
        let css = &html[s..e];
        let new = rewrite_gradient_css(css);
        if new != css {
            edits.push(Edit { start: s, end: e, text: new });
        }
    }
    for t in &tags {
        if t.closing {
            continue;
        }
        let src = tag_source(html, t);
        if let Some((_, s, e)) = attr_span(src, "style") {
            let val = &src[s..e];
            let new = rewrite_gradient_css(val);
            if new != val {
                edits.push(Edit { start: t.start + s, end: t.start + e, text: new });
            }
        }
    }
    apply_edits(html, edits)
}

/// Resolves var(--x) references in "text", also using custom properties defined in "defs".
fn resolve_css_variables_with(text: &str, defs: &str) -> String {
    if !text.contains("var(") {
        return text.to_string();
    }
    const MARK: &str = "\n/*sumatrust-defs-end*/\n";
    let combined = format!("{defs}{MARK}{text}");
    let resolved = resolve_css_variables(&combined);
    match resolved.find(MARK) {
        Some(p) => resolved[p + MARK.len()..].to_string(),
        None => resolve_css_variables(text),
    }
}

/// Rewrites a standalone stylesheet (EPUB/CHM .css): inline-block, variables, gradients.
pub fn rewrite_stylesheet_css(css: &str, defs: &str) -> String {
    let mut text = rewrite_inline_block_css(css);
    if text.contains("var(") {
        text = resolve_css_variables_with(&text, defs);
    }
    rewrite_gradient_css(&text)
}

/// Override rules giving a solid background for selectors whose linked-stylesheet rule
/// paints a gradient (linked stylesheets are not modified on disk).
fn gradient_overrides(css: &str) -> String {
    let clean = strip_css_comments(css);
    if !clean.to_ascii_lowercase().contains("gradient(") {
        return String::new();
    }
    let mut out = String::new();
    let b = clean.as_bytes();
    let mut selector = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' {
            let sel = selector.trim().to_string();
            selector.clear();
            let mut depth = 1;
            let mut j = i + 1;
            while j < b.len() && depth > 0 {
                if b[j] == b'{' {
                    depth += 1;
                } else if b[j] == b'}' {
                    depth -= 1;
                }
                j += 1;
            }
            let body_end = j.saturating_sub(1).max(i + 1);
            let body = &clean[i + 1..body_end];
            if sel.starts_with('@') {
                if body.contains('{') {
                    out.push_str(&gradient_overrides(body));
                }
            } else if !sel.is_empty() {
                let fixed = rewrite_gradient_css(body);
                if fixed != body {
                    // Re-emit the rewritten background declarations with !important.
                    let mut decls = Vec::new();
                    for d in fixed.split(';') {
                        let dl = d.trim().to_ascii_lowercase();
                        if dl.starts_with("background") {
                            let base = d.split("!important").next().unwrap_or(d).trim();
                            decls.push(format!("{base} !important"));
                        }
                    }
                    if !decls.is_empty() {
                        out.push_str(&format!("{sel} {{ {}; }}\n", decls.join("; ")));
                    }
                }
            }
            i = j;
            continue;
        }
        if b[i] == b'}' {
            selector.clear();
        } else {
            let ch = clean[i..].chars().next().unwrap_or(' ');
            selector.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
    }
    out
}


/// Rewrites every "display: inline-block" declaration (any case, any whitespace
/// around the colon, "!important" preserved) to "display: inline".
pub fn rewrite_inline_block_css(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut copied = 0;
    let mut i = 0;
    while i < lb.len() {
        if lb[i..].starts_with(b"display")
            && (i == 0 || !is_css_ident_byte(lb[i - 1]))
            && (i + 7 >= lb.len() || !is_css_ident_byte(lb[i + 7]))
        {
            let mut k = i + 7;
            while k < lb.len() && lb[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < lb.len() && lb[k] == b':' {
                k += 1;
                while k < lb.len() && lb[k].is_ascii_whitespace() {
                    k += 1;
                }
                if lb[k..].starts_with(b"inline-block") {
                    let end = k + "inline-block".len();
                    if end >= lb.len() || !is_css_ident_byte(lb[end]) {
                        out.push_str(&css[copied..k]);
                        out.push_str("inline");
                        copied = end;
                        i = end;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    out.push_str(&css[copied..]);
    out
}

/// Last "display" declaration in a declaration list: Some((value, important)).
fn display_decl(decls: &str) -> Option<(String, bool)> {
    let mut result = None;
    for decl in decls.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            if k.trim().eq_ignore_ascii_case("display") {
                let v = v.trim().to_ascii_lowercase();
                let important = v.contains("!important");
                let value = v.replace("!important", "").trim().to_string();
                result = Some((value, important));
            }
        }
    }
    result
}

fn is_block_level_tag(name: &str) -> bool {
    matches!(
        name,
        "address" | "article" | "aside" | "blockquote" | "center" | "dd" | "details" | "dialog"
            | "div" | "dl" | "dt" | "fieldset" | "figcaption" | "figure" | "footer" | "form"
            | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "li"
            | "main" | "nav" | "ol" | "p" | "pre" | "section" | "summary" | "table" | "ul"
            | "caption"
    )
}

fn style_ranges(html: &str, tags: &[Tag]) -> Vec<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let mut ranges = Vec::new();
    for t in tags {
        if t.name == "style" && !t.closing {
            let start = t.end;
            let end = lower[start..].find("</style").map(|p| start + p).unwrap_or(html.len());
            ranges.push((start, end));
        }
    }
    ranges
}

/// Applies the inline-block fix to an HTML document. "extra_css" holds linked
/// stylesheets that are not part of the document (used only for matching).
fn fix_inline_block(html: &str, extra_css: &str) -> String {
    let tags = scan_tags(html);
    let ranges = style_ranges(html, &tags);
    let mut css = String::new();
    for (s, e) in &ranges {
        css.push_str(&html[*s..*e]);
        css.push('\n');
    }
    css.push_str(extra_css);
    let rules = parse_rules(&css);

    let mut edits: Vec<Edit> = Vec::new();
    let mut stack: Vec<ElemInfo> = Vec::new();
    for t in &tags {
        if t.closing {
            if let Some(pos) = stack.iter().rposition(|e| e.name == t.name) {
                stack.truncate(pos);
            }
            continue;
        }
        let src = tag_source(html, t);
        stack.push(ElemInfo {
            name: t.name.clone(),
            classes: classes(src),
            id: attr(src, "id"),
        });
        if is_block_level_tag(&t.name) {
            let idx = stack.len() - 1;
            let mut display: Option<(String, bool)> = None;
            for decls in matched_decls(&rules, &stack, idx) {
                if let Some((v, imp)) = display_decl(decls) {
                    let cur_imp = display.as_ref().map(|d| d.1).unwrap_or(false);
                    if imp || !cur_imp {
                        display = Some((v, imp));
                    }
                }
            }
            if let Some(style) = attr(src, "style") {
                if let Some((v, imp)) = display_decl(&style) {
                    let cur_imp = display.as_ref().map(|d| d.1).unwrap_or(false);
                    if imp || !cur_imp || !style.is_empty() {
                        // Inline styles beat non-important stylesheet rules.
                        if imp || !cur_imp {
                            display = Some((v, imp));
                        }
                    }
                }
            }
            if let Some((v, imp)) = display {
                if v == "inline-block" {
                    // !important so linked-stylesheet overrides cannot undo it.
                    let decl = "display:block !important";
                    let _ = imp;
                    let new_tag = match attr(src, "style") {
                        Some(style) => {
                            let trimmed = style.trim().trim_end_matches(';');
                            let joined = if trimmed.is_empty() {
                                decl.to_string()
                            } else {
                                format!("{trimmed};{decl}")
                            };
                            set_attr(src, "style", &joined)
                        }
                        None => set_attr(src, "style", decl),
                    };
                    edits.push(Edit { start: t.start, end: t.end, text: new_tag });
                }
            }
        }
        let void = t.self_closing
            || matches!(
                t.name.as_str(),
                "br" | "img" | "hr" | "meta" | "link" | "input" | "col" | "area" | "base" | "wbr" | "source"
            );
        if void {
            stack.pop();
        }
    }
    let out = apply_edits(html, edits);

    let tags = scan_tags(&out);
    let ranges = style_ranges(&out, &tags);
    let mut edits: Vec<Edit> = Vec::new();
    for (s, e) in ranges {
        let css = &out[s..e];
        let recolored = recolor_invisible_inline_labels(css);
        let new = rewrite_inline_block_css(&recolored);
        if new != css {
            edits.push(Edit { start: s, end: e, text: new });
        }
    }
    for t in &tags {
        if t.closing {
            continue;
        }
        let src = tag_source(&out, t);
        if let Some((_, s, e)) = attr_span(src, "style") {
            let val = &src[s..e];
            let new = rewrite_inline_block_css(val);
            if new != val {
                edits.push(Edit { start: t.start + s, end: t.start + e, text: new });
            }
        }
    }
    apply_edits(&out, edits)
}


/// Builds override rules (display:inline !important) for every selector whose
/// declarations set display:inline-block. Used for linked stylesheets, which are
/// not rewritten in place, without changing the rest of their cascade.
fn inline_block_overrides(css: &str) -> String {
    let clean = strip_css_comments(css);
    let mut out = String::new();
    let b = clean.as_bytes();
    let mut selector = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' {
            let sel = selector.trim().to_string();
            selector.clear();
            let mut depth = 1;
            let mut j = i + 1;
            while j < b.len() && depth > 0 {
                if b[j] == b'{' {
                    depth += 1;
                } else if b[j] == b'}' {
                    depth -= 1;
                }
                j += 1;
            }
            let body_end = j.saturating_sub(1).max(i + 1);
            let body = &clean[i + 1..body_end];
            if sel.starts_with('@') {
                if body.contains('{') {
                    out.push_str(&inline_block_overrides(body));
                }
            } else if display_decl(body).map(|d| d.0 == "inline-block").unwrap_or(false) && !sel.is_empty() {
                out.push_str(&format!("{sel} {{ display: inline !important; }}\n"));
            }
            i = j;
            continue;
        }
        if b[i] == b'}' {
            selector.clear();
        } else {
            let ch = clean[i..].chars().next().unwrap_or(' ');
            selector.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
    }
    out
}

/// Preprocesses HTML with extra stylesheet text used for matching (not appended).
pub fn preprocess_html_with_css(html: &str, extra_css: &str) -> Option<String> {
    preprocess_html_extra(html, extra_css, false)
}

/// Linked stylesheets referenced by <link rel="stylesheet">, resolved against base_dir.
pub fn linked_stylesheets(html: &str, base_dir: Option<&Path>) -> String {
    let Some(base) = base_dir else { return String::new() };
    let mut css = String::new();
    for t in scan_tags(html) {
        if t.name != "link" || t.closing {
            continue;
        }
        let src = tag_source(html, &t);
        let rel = attr(src, "rel").unwrap_or_default().to_ascii_lowercase();
        if !rel.split_whitespace().any(|r| r == "stylesheet") {
            continue;
        }
        let Some(href) = attr(src, "href") else { continue };
        let lower = href.to_ascii_lowercase();
        if lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("//") || lower.starts_with("data:") {
            continue;
        }
        let href = href.split(['?', '#']).next().unwrap_or("").replace("%20", " ");
        let path = if lower.starts_with("file:") {
            continue;
        } else {
            base.join(href.replace('/', std::path::MAIN_SEPARATOR_STR))
        };
        if let Ok(bytes) = std::fs::read(&path) {
            css.push_str(&super::decode_text(&bytes));
            css.push('\n');
        }
    }
    css
}

/// Preprocesses an HTML file's text, also considering stylesheets linked from base_dir.
pub fn preprocess_html_with_base(html: &str, base_dir: Option<&Path>) -> Option<String> {
    let extra = linked_stylesheets(html, base_dir);
    preprocess_html_extra(html, &extra, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_simple_css_variables() {
        let html = "<style>:root{--line:#e4e8ef;--card:#fff} table{border:1px solid var(--line);background:var(--card)} p{color:var(--missing, #123)}</style>";
        let out = resolve_css_variables(html);
        assert!(out.contains("border:1px solid #e4e8ef"), "{out}");
        assert!(out.contains("background:#fff"), "{out}");
        assert!(out.contains("color:#123"), "{out}");
        assert!(!out.contains("var(--line)"), "{out}");
    }

    #[test]
    fn rtl_lists_get_right_side_markers_and_ltr_lists_stay() {
        let html = "<html dir=\"rtl\"><head><style>.plain{list-style:none}</style></head><body><ul><li>یک</li><li>دو</li></ul><ol><li>اول</li><li>دوم</li></ol><ol class=\"plain\"><li>بی نشان</li></ol><ul dir=\"ltr\"><li>left</li></ul></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(out.contains("<li><span class=\"sumatrust-marker\" style=\"margin-left:6px\">&#8226;</span> <span class=\"sr-fa\">یک</span>"), "{out}");
        assert!(out.contains(">1.</span> <span class=\"sr-fa\">اول</span>"), "{out}");
        assert!(out.contains(">2.</span> <span class=\"sr-fa\">دوم</span>"), "{out}");
        assert!(out.contains("<li><span class=\"sr-fa\">بی نشان</span></li>"), "{out}");
        assert!(out.contains("<li>left</li>"), "{out}");
    }

    #[test]
    fn rtl_tables_reverse_columns_and_align_right() {
        let html = "<html dir=\"rtl\"><body><table><tr><th>ستون</th><th>توضیح</th></tr><tr><td>نام</td><td>شرح</td></tr></table><table dir=\"ltr\"><tr><td>A</td><td>B</td></tr></table></body></html>";
        let out = preprocess_html(html).expect("changed");
        let th_desc = out.find("توضیح").unwrap();
        let th_col = out.find("ستون").unwrap();
        assert!(th_desc < th_col, "first column moves to the right: {out}");
        assert!(out.find("شرح").unwrap() < out.find(">نام<").unwrap(), "{out}");
        assert!(out.contains("text-align:left"), "{out}");
        assert!(out.contains("<tr><td>A</td><td>B</td></tr>"), "LTR table untouched: {out}");
    }

    #[test]
    fn rtl_table_rowspan_keeps_grid() {
        let html = "<html dir=\"rtl\"><body><table><tr><td rowspan=\"2\">A</td><td>B</td></tr><tr><td>C</td></tr></table></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(out.find(">B<").unwrap() < out.find(">A<").unwrap(), "{out}");
        let row2 = out.rfind("<tr>").unwrap();
        assert!(out[row2..].contains(">C<"), "{out}");
    }

    #[test]
    fn inline_svg_persian_text_becomes_paths() {
        let html = "<html dir=\"rtl\"><body><svg viewBox=\"0 0 760 320\" xmlns=\"http://www.w3.org/2000/svg\"><text x=\"380\" y=\"42\" text-anchor=\"middle\" font-size=\"20\" font-weight=\"bold\" fill=\"#164a9e\">یک قانون = شرط‌ها + اقدام</text><text x=\"169\" y=\"166\" text-anchor=\"middle\" font-size=\"13\">افزایش امتیاز (± پله)</text></svg></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(!out.contains("<text"), "{out}");
        assert!(out.contains("<path"), "paths expected");
        assert!(out.contains("viewBox=\"0 0 760 320\""), "viewBox kept: {}", &out[..out.len().min(300)]);
    }

    #[test]
    fn plain_documents_are_untouched() {
        assert!(preprocess_html("<html><body><p>Hello</p><ul><li>a</li></ul><table><tr><td>x</td></tr></table></body></html>").is_none());
    }

    #[test]
    fn inline_block_css_rewrite_handles_case_whitespace_and_important() {
        assert_eq!(rewrite_inline_block_css("a{display:inline-block}"), "a{display:inline}");
        assert_eq!(rewrite_inline_block_css("a{DISPLAY :  INLINE-BLOCK ;}"), "a{DISPLAY :  inline ;}");
        assert_eq!(
            rewrite_inline_block_css("a{display:\tinline-block !important}"),
            "a{display:\tinline !important}"
        );
        assert_eq!(rewrite_inline_block_css("a{display:inline-blockish}"), "a{display:inline-blockish}");
        assert_eq!(rewrite_inline_block_css("a{xdisplay:inline-block}"), "a{xdisplay:inline-block}");
        assert_eq!(rewrite_inline_block_css("a{display:block}"), "a{display:block}");
    }

    #[test]
    fn inline_block_in_style_blocks_and_attributes_becomes_inline() {
        let html = "<html><head><style>.badge{display:inline-block;color:#fff} code{Display : Inline-Block !important}</style></head><body><p>x <span class=\"badge\" style=\"display:inline-block\">تبلیغ</span> <span style='DISPLAY: inline-block'>y</span></p></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(!out.to_ascii_lowercase().contains("inline-block"), "{out}");
        assert!(out.contains(".badge{display:inline;color:#fff}"), "{out}");
        assert!(out.contains("code{Display : inline !important}"), "{out}");
        assert!(out.contains("style=\"display:inline\""), "{out}");
        assert!(out.contains("style='DISPLAY: inline'"), "{out}");
    }

    #[test]
    fn block_level_inline_block_elements_stay_blocks() {
        let html = "<html dir=\"rtl\"><head><style>.fa{direction:ltr;display:inline-block} div.box{display:inline-block !important}</style></head><body><p class=\"fa\">پاراگراف</p><div class=\"box\">جعبه</div><p>متن <span class=\"fa\">Emirates</span></p><p style=\"display:inline-block\">inline style</p></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(out.contains("<p class=\"fa\" style=\"display:block !important\">"), "{out}");
        assert!(out.contains("<div class=\"box\" style=\"display:block !important\">"), "{out}");
        assert!(out.contains("<span class=\"fa\">Emirates</span>"), "inline span untouched: {out}");
        assert!(out.contains("<p style=\"display:inline;display:block !important\">inline style</p>"), "{out}");
        assert!(out.contains(".fa{direction:ltr;display:inline}"), "{out}");
    }

    #[test]
    fn linked_stylesheet_inline_block_gets_override_rules() {
        let dir = std::env::temp_dir().join(format!("sumatrust-css-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("site.css"), ".pill{display:inline-block;padding:2px} p.fa{display:inline-block}").unwrap();
        let html = "<html><head><link rel=\"stylesheet\" href=\"site.css\"></head><body><p class=\"fa\">پاراگراف</p><span class=\"pill\">Admin</span></body></html>";
        let out = preprocess_html_with_base(html, Some(&dir)).expect("changed");
        assert!(out.contains(".pill { display: inline !important; }"), "{out}");
        assert!(out.contains("p.fa { display: inline !important; }"), "{out}");
        assert!(out.contains("<p class=\"fa\" style=\"display:block !important\">"), "{out}");
        assert!(out.contains("<link rel=\"stylesheet\" href=\"site.css\">"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gradient_fallback_angles_directions_and_important() {
        assert_eq!(
            rewrite_gradient_css("header.hero{background:linear-gradient(135deg,#1f6feb,#164a9e);color:#fff}"),
            "header.hero{background:#1f6feb;color:#fff}"
        );
        assert_eq!(
            rewrite_gradient_css("a { BACKGROUND : LINEAR-GRADIENT( to right , red , blue ) !important ; }"),
            "a { background : red !important; }"
        );
        assert_eq!(
            rewrite_gradient_css("a{background:linear-gradient(to bottom left, #abc 0%, #000 100%)}"),
            "a{background:#abc}"
        );
        assert_eq!(
            rewrite_gradient_css("a{background:linear-gradient(0.5turn, gold, navy)}"),
            "a{background:gold}"
        );
        assert_eq!(
            rewrite_gradient_css("a{background:linear-gradient(2rad, gold, navy)}"),
            "a{background:gold}"
        );
        assert_eq!(
            rewrite_gradient_css("a{background-image:repeating-linear-gradient(45deg, teal 0 10px, white 10px 20px)}"),
            "a{background-color:teal}"
        );
        // Selectors that merely contain the word background are not declarations.
        let sel = ".background:hover{color:red}";
        assert_eq!(rewrite_gradient_css(sel), sel);
        let other = "a{border-image:linear-gradient(red, blue)}";
        assert_eq!(rewrite_gradient_css(other), other);
    }

    #[test]
    fn gradient_fallback_nested_functions_and_radial() {
        assert_eq!(
            rewrite_gradient_css("a{background:linear-gradient(90deg, rgba(31, 111, 235, 0.9) 0%, rgb(0,0,0) 100%)}"),
            "a{background:rgba(31, 111, 235, 0.9)}"
        );
        assert_eq!(
            rewrite_gradient_css("a{background:radial-gradient(circle at center, hsl(210, 80%, 50%), white)}"),
            "a{background:hsl(210, 80%, 50%)}"
        );
        assert_eq!(
            rewrite_gradient_css("a{background-image:repeating-radial-gradient(ellipse farthest-corner at 20% 30%, #123456, #fff) !important}"),
            "a{background-color:#123456 !important}"
        );
        assert_eq!(
            rewrite_gradient_css("a{background:radial-gradient(rgba(1, 2, 3, .5), rgba(4, 5, 6, .5))}"),
            "a{background:rgba(1, 2, 3, .5)}"
        );
        // Unresolvable first stop: leave the declaration alone.
        assert_eq!(rewrite_gradient_css("a{background:linear-gradient(var(--missing), blue)}"), "a{background:blue}");
        let unresolved = "a{background:linear-gradient(var(--missing), var(--other))}";
        assert_eq!(rewrite_gradient_css(unresolved), unresolved);
    }

    #[test]
    fn gradient_fallback_runs_after_css_variable_resolution() {
        let html = "<html><head><style>:root{--brand:#1f6feb;--brand-dark:#164a9e} header.hero{background:linear-gradient(135deg,var(--brand),var(--brand-dark));color:#fff}</style></head><body><header class=\"hero\"><h1>Title</h1></header></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(out.contains("header.hero{background:#1f6feb;color:#fff}"), "{out}");
        assert!(!out.contains("gradient("), "{out}");
    }

    #[test]
    fn gradient_fallback_in_inline_style_attributes() {
        let html = "<html><body><div style=\"padding:4px; background-image: linear-gradient(to right, rgb(10, 20, 30), #fff); color: white\">x</div><p style='background:radial-gradient(red, blue) !important'>y</p></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(out.contains("style=\"padding:4px; background-color: rgb(10, 20, 30); color: white\""), "{out}");
        assert!(out.contains("style='background:red !important'"), "{out}");
    }

    #[test]
    fn gradient_fallback_in_stylesheets_and_linked_overrides() {
        let css = ":root{--brand:#1f6feb} .hero{background:linear-gradient(135deg,var(--brand),#000)} .x{display:inline-block}";
        let out = rewrite_stylesheet_css(css, "");
        assert!(out.contains(".hero{background:#1f6feb}"), "{out}");
        assert!(out.contains("display:inline"), "{out}");
        let split = rewrite_stylesheet_css(".hero{background:linear-gradient(var(--brand),#000)}", ":root{--brand:#abcdef}");
        assert!(split.contains("background:#abcdef"), "{split}");

        let over = gradient_overrides(".hero { background: linear-gradient(135deg, #1f6feb, #164a9e); color: #fff } p { color: red }");
        assert_eq!(over.trim(), ".hero { background: #1f6feb !important; }");
    }


    #[test]
    fn arabic_runs_are_wrapped_for_script_fonts() {
        let html = "<html><body><p>جستجو هم‌زمان روی نام (مثلاً Emirates) و چه کد خام (مثلاً EK)</p></body></html>";
        let out = preprocess_html(html).expect("changed");
        assert!(out.contains("<span class=\"sr-fa\">جستجو هم‌زمان روی نام (مثلاً</span> Emirates) <span class=\"sr-fa\">و چه کد خام (مثلاً</span> EK)"), "{out}");
    }

    #[test]
    fn zwnj_words_stay_in_one_span() {
        let out = wrap_arabic_runs("<p>می‌شود و شرط‌ها و صفحه‌ی بعد</p>");
        assert_eq!(out, "<p><span class=\"sr-fa\">می‌شود و شرط‌ها و صفحه‌ی بعد</span></p>");
        let out = wrap_arabic_runs("<p>می&zwnj;شود &#x0645;&#1740;&zwj;</p>");
        assert_eq!(out, "<p><span class=\"sr-fa\">می&zwnj;شود &#x0645;&#1740;&zwj;</span></p>");
        let out = wrap_arabic_runs("<p>وضعیت (Status)</p><p>اقدام (Action)</p>");
        assert_eq!(out, "<p><span class=\"sr-fa\">وضعیت</span> (Status)</p><p><span class=\"sr-fa\">اقدام</span> (Action)</p>");
    }

    #[test]
    fn arabic_wrapping_skips_markup_scripts_styles_svg_and_title() {
        let html = "<html><head><title>فارسی</title><style>p::before{content:\"فارسی\"}</style></head><body><!-- فارسی --><svg><text>فارسی</text></svg><script>var a = \"فارسی\";</script><p title=\"فارسی\">فارسی</p></body></html>";
        let out = wrap_arabic_runs(html);
        assert_eq!(out.matches("sr-fa").count(), 1, "{out}");
        assert!(out.contains("<p title=\"فارسی\"><span class=\"sr-fa\">فارسی</span></p>"), "{out}");
        assert_eq!(wrap_arabic_runs("<p>English only</p>"), "<p>English only</p>");
    }
}

/// A preprocessed copy written next to the original HTML file so relative resources keep working.
/// Deleted when the document closes.
#[derive(Debug)]
pub struct SidecarFile {
    path: PathBuf,
}

impl SidecarFile {
    pub fn create_next_to(original: &Path, contents: &[u8]) -> std::io::Result<Self> {
        let ext = original.extension().and_then(|s| s.to_str()).unwrap_or("html");
        Self::create_next_to_as(original, contents, ext)
    }

    /// Like `create_next_to`, but the sidecar gets the given extension (e.g. `html`
    /// for Markdown sources so MuPDF opens the generated HTML as HTML).
    pub fn create_next_to_as(original: &Path, contents: &[u8], ext: &str) -> std::io::Result<Self> {
        let dir = original.parent().unwrap_or_else(|| Path::new("."));
        let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or("document");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!(".{stem}.sumatrust-{}-{nanos}.{ext}", std::process::id()));
        std::fs::write(&path, contents)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SidecarFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Preprocesses HTML bytes (any supported encoding) and returns UTF-8 bytes when changed.
pub fn preprocess_html_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let text = super::decode_text(bytes);
    preprocess_html(&text).map(|s| s.into_bytes())
}

/// Rewrites HTML/XHTML entries of an EPUB archive when preprocessing changes them.
/// Returns None when nothing changed or the archive cannot be read.
pub fn preprocess_epub_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut entries: Vec<(String, Vec<u8>)> = Vec::with_capacity(archive.len());
    let mut changed = false;
    // Collect stylesheets first so block-level elements styled inline-block by
    // external CSS can be kept as blocks.
    let mut all_css = String::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).ok()?;
        if file.name().to_ascii_lowercase().ends_with(".css") {
            let mut data = Vec::new();
            file.read_to_end(&mut data).ok()?;
            all_css.push_str(&super::decode_text(&data));
            all_css.push('\n');
        }
    }
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).ok()?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().to_string();
        let mut data = Vec::new();
        file.read_to_end(&mut data).ok()?;
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm") {
            let text = super::decode_text(&data);
            if let Some(new) = preprocess_html_extra(&text, &all_css, false) {
                data = new.into_bytes();
                changed = true;
            }
        } else if lower.ends_with(".css") {
            let text = super::decode_text(&data);
            let new = rewrite_stylesheet_css(&text, &all_css);
            if new != text {
                data = new.into_bytes();
                changed = true;
            }
        }
        entries.push((name, data));
    }
    if !changed {
        return None;
    }
    let mut writer = super::zipstore::StoredZipWriter::new();
    // EPUB requires the mimetype entry first.
    if let Some(pos) = entries.iter().position(|(n, _)| n == "mimetype") {
        let (n, d) = entries.remove(pos);
        writer.add(&n, &d);
    }
    for (n, d) in &entries {
        writer.add(n, d);
    }
    Some(writer.finish())
}

/// Stages a preprocessed EPUB next to temporary files when needed.
pub fn stage_epub_if_needed(path: &Path) -> Option<(super::staging::StagingDir, PathBuf)> {
    let bytes = std::fs::read(path).ok()?;
    let new = preprocess_epub_bytes(&bytes)?;
    let dir = super::staging::StagingDir::create().ok()?;
    let out = dir.write("book.epub", &new).ok()?;
    Some((dir, out))
}

/// Preprocesses a staged HTML file in place when needed.
pub fn preprocess_file_in_place(path: &Path) {
    if let Ok(bytes) = std::fs::read(path) {
        let text = super::decode_text(&bytes);
        if let Some(new) = preprocess_html_with_base(&text, path.parent()) {
            let _ = std::fs::write(path, new.into_bytes());
        }
    }
}

/// Rewrites relative src/href/poster URLs to absolute paths inside base_dir.
pub fn absolutize_relative_urls(html: &str, base_dir: Option<&Path>) -> String {
    let Some(base) = base_dir else { return html.to_string() };
    let base = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let mut base = base.to_string_lossy().to_string();
    if let Some(stripped) = base.strip_prefix("\\\\?\\") {
        base = stripped.to_string();
    }
    let base = base.replace('\\', "/");
    let base = base.trim_end_matches('/').to_string();
    let mut out = html.to_string();
    for name in ["src", "href", "poster"] {
        out = rewrite_attr_urls(&out, name, &base);
    }
    out
}

fn rewrite_attr_urls(html: &str, name: &str, base: &str) -> String {
    let tags = scan_tags(html);
    let mut edits = Vec::new();
    for t in &tags {
        if t.closing {
            continue;
        }
        let src = tag_source(html, t);
        if let Some((_, s, e)) = attr_span(src, name) {
            let value = src[s..e].trim();
            let lower = value.to_ascii_lowercase();
            if value.is_empty()
                || value.starts_with('#')
                || lower.starts_with("http:")
                || lower.starts_with("https:")
                || lower.starts_with("data:")
                || lower.starts_with("mailto:")
                || lower.starts_with("file:")
                || lower.starts_with("javascript:")
                || (value.len() > 1 && value.as_bytes()[1] == b':')
                || value.starts_with('/')
            {
                continue;
            }
            let joined = format!("{base}/{value}");
            edits.push(Edit { start: t.start + s, end: t.start + e, text: joined });
        }
    }
    apply_edits(html, edits)
}
