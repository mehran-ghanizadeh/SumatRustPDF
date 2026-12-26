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

/// Preprocesses an HTML document. Returns None when nothing needed changing.
pub fn preprocess_html(html: &str) -> Option<String> {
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

    if changed { Some(out) } else { None }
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

fn active_persian_family() -> &'static str {
    let s = crate::reflow_fonts::current_reflow_fonts();
    if s.override_persian_font {
        s.persian_font.family()
    } else {
        "Vazirmatn"
    }
}

fn font_db() -> Arc<usvg::fontdb::Database> {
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
    let persian = active_persian_family();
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
    let family = active_persian_family();
    let mut opt = usvg::Options::default();
    opt.font_family = family.to_string();
    opt.fontdb = font_db();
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
        assert!(out.contains("<li><span class=\"sumatrust-marker\" style=\"margin-left:6px\">&#8226;</span> یک"), "{out}");
        assert!(out.contains(">1.</span> اول"), "{out}");
        assert!(out.contains(">2.</span> دوم"), "{out}");
        assert!(out.contains("<li>بی نشان</li>"), "{out}");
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
}

/// A preprocessed copy written next to the original HTML file so relative resources keep working.
/// Deleted when the document closes.
#[derive(Debug)]
pub struct SidecarFile {
    path: PathBuf,
}

impl SidecarFile {
    pub fn create_next_to(original: &Path, contents: &[u8]) -> std::io::Result<Self> {
        let dir = original.parent().unwrap_or_else(|| Path::new("."));
        let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or("document");
        let ext = original.extension().and_then(|s| s.to_str()).unwrap_or("html");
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
            if let Some(new) = preprocess_html_bytes(&data) {
                data = new;
                changed = true;
            }
        } else if lower.ends_with(".css") {
            let text = super::decode_text(&data);
            if text.contains("var(") {
                let resolved = resolve_css_variables(&text);
                if resolved != text {
                    data = resolved.into_bytes();
                    changed = true;
                }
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
        if let Some(new) = preprocess_html_bytes(&bytes) {
            let _ = std::fs::write(path, new);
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
