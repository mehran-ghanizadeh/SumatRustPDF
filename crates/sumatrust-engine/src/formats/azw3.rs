//! DRM-free Kindle KF8 (.azw3) support in pure Rust.
//!
//! The mobi 0.8 crate only concatenates the raw text records: it knows nothing about the KF8
//! FDST flow table or the skeleton/fragment indexes, so KF8 markup comes out split and out of
//! order, mixed with CSS flows. This module reads the PalmDB container itself, locates the KF8
//! header (record 0 of a standalone AZW3, or the record after BOUNDARY in a joint MOBI6+KF8
//! file), decompresses the text records (none / PalmDOC / HUFF-CDIC), rebuilds the original
//! XHTML parts from skeletons and fragments, resolves kindle:embed images and kindle:flow
//! stylesheets, and packages everything as a stored-ZIP EPUB for MuPDF.

use crate::formats::escape_html;
use crate::formats::mobi::{
    HuffTables, be16, be32, huff_decode_record, load_huff_tables, palmdoc_decompress,
    strip_trailing,
};
use crate::formats::staging::StagingDir;
use crate::formats::zipstore::StoredZipWriter;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const DRM_MESSAGE: &str =
    "This AZW3 (Kindle) file is DRM-protected. DRM-protected AZW3/Kindle files are not supported.";

const MAX_TEXT_BYTES: usize = 256 * 1024 * 1024;
const NONE: u32 = 0xFFFF_FFFF;

struct Pdb<'a> {
    records: Vec<&'a [u8]>,
}

impl<'a> Pdb<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        let n = be16(bytes, 76).ok_or("not a Kindle/PalmDB file (truncated header)")? as usize;
        if n == 0 {
            return Err("Kindle file contains no records.".into());
        }
        let mut offs = Vec::with_capacity(n + 1);
        for i in 0..n {
            let o = be32(bytes, 78 + 8 * i).ok_or("truncated PalmDB record list")? as usize;
            if o > bytes.len() || offs.last().is_some_and(|&p| o < p) {
                return Err("damaged PalmDB record list".into());
            }
            offs.push(o);
        }
        offs.push(bytes.len());
        let records = (0..n).map(|i| &bytes[offs[i]..offs[i + 1]]).collect();
        Ok(Self { records })
    }

    fn rec(&self, i: usize) -> Option<&'a [u8]> {
        self.records.get(i).copied()
    }
}

fn version_of(r0: &[u8]) -> Option<u32> {
    if r0.get(16..20)? != b"MOBI" {
        return None;
    }
    be32(r0, 16 + 0x14)
}

/// Reads EXTH records of a record-0 header: (type, data).
fn exth_records(r0: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = Vec::new();
    let Some(header_len) = be32(r0, 16 + 4) else {
        return out;
    };
    let flags = be32(r0, 16 + 0x70).unwrap_or(0);
    let start = 16 + header_len as usize;
    if flags & 0x40 == 0 || r0.get(start..start + 4) != Some(b"EXTH") {
        return out;
    }
    let count = be32(r0, start + 8).unwrap_or(0) as usize;
    let mut pos = start + 12;
    for _ in 0..count.min(4096) {
        let (Some(kind), Some(len)) = (be32(r0, pos), be32(r0, pos + 4)) else {
            break;
        };
        let len = len as usize;
        if len < 8 || pos + len > r0.len() {
            break;
        }
        out.push((kind, &r0[pos + 8..pos + len]));
        pos += len;
    }
    out
}

fn exth_u32(r0: &[u8], kind: u32) -> Option<u32> {
    exth_records(r0)
        .iter()
        .find(|(k, _)| *k == kind)
        .and_then(|(_, d)| be32(d, 0))
}

fn exth_text(r0: &[u8], kind: u32) -> Option<String> {
    exth_records(r0)
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, d)| {
            String::from_utf8_lossy(d)
                .trim_matches('\0')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
}

/// Locates the KF8 header record. Returns None when the file has no KF8 part.
fn find_kf8_base(pdb: &Pdb) -> Option<usize> {
    let r0 = pdb.rec(0)?;
    if version_of(r0)? >= 8 {
        return Some(0);
    }
    if let Some(b) = exth_u32(r0, 121) {
        let b = b as usize;
        if b != NONE as usize {
            for cand in [b + 1, b] {
                if pdb.rec(cand).and_then(version_of).is_some_and(|v| v >= 8) {
                    return Some(cand);
                }
            }
        }
    }
    let boundary = pdb
        .records
        .iter()
        .position(|r| r.starts_with(b"BOUNDARY"))?;
    (boundary + 1..pdb.records.len())
        .find(|&i| pdb.rec(i).and_then(version_of).is_some_and(|v| v >= 8))
}

fn encryption_of(r0: &[u8]) -> u16 {
    be16(r0, 12).unwrap_or(0)
}

/// Decompresses the text records that follow the KF8 header record.
fn read_raw_text(pdb: &Pdb, base: usize) -> Result<Vec<u8>, String> {
    let r0 = pdb.rec(base).ok_or("missing KF8 header record")?;
    let compression = be16(r0, 0).unwrap_or(0);
    let text_len = be32(r0, 4).unwrap_or(0) as usize;
    let text_records = be16(r0, 8).unwrap_or(0) as usize;
    let header_len = be32(r0, 16 + 4).unwrap_or(0) as usize;
    let extra_flags = if header_len >= 0xE4 && r0.len() >= 16 + 0xE4 {
        be16(r0, 16 + 0xE2).unwrap_or(0)
    } else {
        0
    };
    // The HUFF loader slices a flat buffer by offsets; build a concatenation of the records.
    let huff = if compression == 17480 {
        let mut offsets = Vec::with_capacity(pdb.records.len() + 1);
        let mut joined = Vec::new();
        for r in &pdb.records {
            offsets.push(joined.len());
            joined.extend_from_slice(r);
        }
        offsets.push(joined.len());
        let tables = load_huff_tables_rel(&joined, &offsets, r0, base)
            .ok_or("cannot read HUFF/CDIC tables of this AZW3 file")?;
        Some(tables)
    } else {
        None
    };
    let mut out = Vec::with_capacity(text_len.min(MAX_TEXT_BYTES));
    for i in 1..=text_records {
        let Some(r) = pdb.rec(base + i) else { break };
        let r = strip_trailing(r, extra_flags);
        match compression {
            1 => out.extend_from_slice(r),
            2 => out.extend_from_slice(&palmdoc_decompress(r)),
            17480 => {
                let piece = huff_decode_record(r, huff.as_ref().unwrap())
                    .ok_or("cannot decompress HUFF/CDIC text of this AZW3 file")?;
                out.extend_from_slice(&piece);
            }
            other => return Err(format!("unsupported AZW3 text compression ({other}).")),
        }
        if out.len() > MAX_TEXT_BYTES {
            return Err("AZW3 text is too large (over 256 MB).".into());
        }
    }
    if text_len > 0 && text_len < out.len() {
        out.truncate(text_len);
    }
    Ok(out)
}

/// HUFF/CDIC tables, with record indexes relative to the KF8 header record.
fn load_huff_tables_rel(
    joined: &[u8],
    offsets: &[usize],
    r0: &[u8],
    base: usize,
) -> Option<HuffTables> {
    if base == 0 {
        return load_huff_tables(joined, offsets, r0, 16);
    }
    let start = be32(r0, 16 + 0x60)?;
    let mut patched = r0.to_vec();
    patched[16 + 0x60..16 + 0x64].copy_from_slice(&start.checked_add(base as u32)?.to_be_bytes());
    load_huff_tables(joined, offsets, &patched, 16)
}

// ---------------------------------------------------------------- index (INDX) parsing

fn varint(data: &[u8], pos: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for _ in 0..5 {
        let b = *data.get(*pos)?;
        *pos += 1;
        v = (v << 7) | u32::from(b & 0x7F);
        if b & 0x80 != 0 {
            return Some(v);
        }
    }
    Some(v)
}

struct IndexEntry {
    key: String,
    tags: HashMap<u8, Vec<u32>>,
}

struct Index {
    entries: Vec<IndexEntry>,
    cncx: HashMap<u32, String>,
}

fn read_index(pdb: &Pdb, base: usize, index_rec: u32) -> Option<Index> {
    if index_rec == NONE {
        return None;
    }
    let meta_no = base + index_rec as usize;
    let meta = pdb.rec(meta_no)?;
    if meta.get(0..4)? != b"INDX" {
        return None;
    }
    let header_len = be32(meta, 4)? as usize;
    let record_count = be32(meta, 24)? as usize;
    let cncx_count = be32(meta, 52).unwrap_or(0) as usize;
    let tagx_at = match be32(meta, 180) {
        Some(t) if t != 0 && meta.get(t as usize..t as usize + 4) == Some(b"TAGX") => t as usize,
        _ => header_len,
    };
    if meta.get(tagx_at..tagx_at + 4)? != b"TAGX" {
        return None;
    }
    let tagx_len = be32(meta, tagx_at + 4)? as usize;
    let control_bytes = be32(meta, tagx_at + 8)? as usize;
    let mut tag_table: Vec<(u8, u8, u8, u8)> = Vec::new();
    let mut p = tagx_at + 12;
    while p + 4 <= tagx_at + tagx_len && p + 4 <= meta.len() {
        tag_table.push((meta[p], meta[p + 1], meta[p + 2], meta[p + 3]));
        p += 4;
    }

    let mut entries = Vec::new();
    for r in 1..=record_count {
        let Some(rec) = pdb.rec(meta_no + r) else {
            break;
        };
        if rec.get(0..4) != Some(b"INDX") {
            continue;
        }
        let idxt = be32(rec, 20).unwrap_or(0) as usize;
        let count = be32(rec, 24).unwrap_or(0) as usize;
        if rec.get(idxt..idxt + 4) != Some(b"IDXT") {
            continue;
        }
        let mut starts = Vec::with_capacity(count);
        for i in 0..count {
            if let Some(o) = be16(rec, idxt + 4 + 2 * i) {
                starts.push(o as usize);
            }
        }
        for (i, &start) in starts.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(idxt).min(rec.len());
            if start >= end {
                continue;
            }
            let e = &rec[start..end];
            let key_len = e[0] as usize;
            if 1 + key_len > e.len() {
                continue;
            }
            let key = String::from_utf8_lossy(&e[1..1 + key_len]).into_owned();
            let ctrl_start = 1 + key_len;
            let Some(ctrl) = e.get(ctrl_start..ctrl_start + control_bytes) else {
                continue;
            };
            let mut pos = ctrl_start + control_bytes;
            let mut ctrl_idx = 0usize;
            // (tag, value count (None: a byte count follows), values per entry)
            let mut pending: Vec<(u8, Option<u32>, u8)> = Vec::new();
            for &(tag, vpe, mask, end_flag) in &tag_table {
                if end_flag == 1 {
                    ctrl_idx += 1;
                    continue;
                }
                let Some(&cb) = ctrl.get(ctrl_idx) else { break };
                let value = cb & mask;
                if value == 0 {
                    continue;
                }
                let mut m = mask;
                let mut shifted = 0;
                while m & 1 == 0 && m != 0 {
                    m >>= 1;
                    shifted += 1;
                }
                if value == mask && m.count_ones() > 1 {
                    pending.push((tag, None, vpe));
                } else {
                    pending.push((tag, Some(u32::from(value >> shifted)), vpe));
                }
            }
            let mut tags: HashMap<u8, Vec<u32>> = HashMap::new();
            for (tag, count, vpe) in pending {
                let mut values = Vec::new();
                match count {
                    Some(c) => {
                        for _ in 0..(c as usize * vpe as usize).min(1024) {
                            let Some(v) = varint(e, &mut pos) else { break };
                            values.push(v);
                        }
                    }
                    None => {
                        let Some(nbytes) = varint(e, &mut pos) else {
                            break;
                        };
                        let target = (pos + nbytes as usize).min(e.len());
                        while pos < target {
                            let Some(v) = varint(e, &mut pos) else { break };
                            values.push(v);
                        }
                    }
                }
                tags.entry(tag).or_default().extend(values);
            }
            entries.push(IndexEntry { key, tags });
        }
    }

    let mut cncx = HashMap::new();
    for c in 0..cncx_count {
        let Some(rec) = pdb.rec(meta_no + record_count + 1 + c) else {
            break;
        };
        let mut pos = 0usize;
        while pos < rec.len() {
            let offset = pos;
            let Some(len) = varint(rec, &mut pos) else {
                break;
            };
            let len = len as usize;
            if len == 0 || pos + len > rec.len() {
                break;
            }
            let s = String::from_utf8_lossy(&rec[pos..pos + len]).into_owned();
            cncx.insert(((c as u32) << 16) + offset as u32, s);
            pos += len;
        }
    }
    Some(Index { entries, cncx })
}

// ---------------------------------------------------------------- KF8 assembly

struct Skeleton {
    frag_count: usize,
    start: usize,
    len: usize,
}

struct Fragment {
    insert: usize,
    start: usize,
    len: usize,
}

fn slice(data: &[u8], start: usize, len: usize) -> &[u8] {
    let s = start.min(data.len());
    let e = start.saturating_add(len).min(data.len());
    &data[s..e]
}

/// Rebuilds the XHTML parts. Also returns, for each fragment number, the part it belongs to.
fn build_parts(
    flow0: &[u8],
    skel: Option<&Index>,
    frag: Option<&Index>,
) -> (Vec<Vec<u8>>, Vec<usize>) {
    let Some(skel) = skel.filter(|s| !s.entries.is_empty()) else {
        return (vec![flow0.to_vec()], Vec::new());
    };
    let skeletons: Vec<Skeleton> = skel
        .entries
        .iter()
        .map(|e| {
            let g = e.tags.get(&6);
            Skeleton {
                frag_count: e.tags.get(&1).and_then(|v| v.first()).copied().unwrap_or(0) as usize,
                start: g.and_then(|v| v.first()).copied().unwrap_or(0) as usize,
                len: g.and_then(|v| v.get(1)).copied().unwrap_or(0) as usize,
            }
        })
        .collect();
    let fragments: Vec<Fragment> = frag
        .map(|f| {
            f.entries
                .iter()
                .map(|e| {
                    let g = e.tags.get(&6);
                    Fragment {
                        insert: e.key.trim().parse::<usize>().unwrap_or(0),
                        start: g.and_then(|v| v.first()).copied().unwrap_or(0) as usize,
                        len: g.and_then(|v| v.get(1)).copied().unwrap_or(0) as usize,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let mut parts = Vec::with_capacity(skeletons.len());
    let mut frag_part = vec![0usize; fragments.len()];
    let mut fragptr = 0usize;
    for (k, s) in skeletons.iter().enumerate() {
        let mut skeleton = slice(flow0, s.start, s.len).to_vec();
        let baseptr = s.start + s.len;
        for _ in 0..s.frag_count {
            let Some(f) = fragments.get(fragptr) else {
                break;
            };
            let piece = slice(flow0, baseptr + f.start, f.len).to_vec();
            let mut insert = f.insert.saturating_sub(s.start);
            if insert > skeleton.len() {
                insert = skeleton.len();
            }
            skeleton.splice(insert..insert, piece);
            frag_part[fragptr] = k;
            fragptr += 1;
        }
        parts.push(skeleton);
    }
    (parts, frag_part)
}

fn flows_of(pdb: &Pdb, base: usize, raw: &[u8]) -> Vec<(usize, usize)> {
    let r0 = pdb.rec(base).unwrap_or(&[]);
    let header_len = be32(r0, 16 + 4).unwrap_or(0) as usize;
    let fdst = be32(r0, 16 + 0xB0).unwrap_or(NONE);
    let flow_count = be32(r0, 16 + 0xB4).unwrap_or(0);
    if header_len >= 0xB8 && fdst != NONE && flow_count > 1 {
        if let Some(rec) = pdb.rec(base + fdst as usize) {
            if rec.get(0..4) == Some(b"FDST") {
                let n = be32(rec, 8).unwrap_or(0) as usize;
                let mut flows = Vec::new();
                for i in 0..n.min(65536) {
                    let (Some(s), Some(e)) = (be32(rec, 12 + 8 * i), be32(rec, 16 + 8 * i)) else {
                        break;
                    };
                    flows.push((s as usize, e as usize));
                }
                if !flows.is_empty() {
                    return flows;
                }
            }
        }
    }
    vec![(0, raw.len())]
}

// ---------------------------------------------------------------- link rewriting

fn base32(s: &str) -> Option<usize> {
    let mut v = 0usize;
    let mut any = false;
    for c in s.chars() {
        let d = match c.to_ascii_uppercase() {
            d @ '0'..='9' => d as usize - '0' as usize,
            d @ 'A'..='V' => d as usize - 'A' as usize + 10,
            _ => return None,
        };
        v = v.checked_mul(32)?.checked_add(d)?;
        any = true;
    }
    any.then_some(v)
}

fn sniff(data: &[u8]) -> Option<(&'static str, &'static str)> {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some(("png", "image/png"))
    } else if data.starts_with(&[0xFF, 0xD8]) {
        Some(("jpg", "image/jpeg"))
    } else if data.starts_with(b"GIF8") {
        Some(("gif", "image/gif"))
    } else if data.starts_with(b"BM") {
        Some(("bmp", "image/bmp"))
    } else if data.len() > 12 && &data[8..12] == b"WEBP" {
        Some(("webp", "image/webp"))
    } else {
        None
    }
}

struct Resources<'a> {
    pdb: &'a Pdb<'a>,
    first: usize,
}

impl<'a> Resources<'a> {
    /// Resource number n (1-based, as in kindle:embed) -> record.
    fn get(&self, n: usize) -> Option<&'a [u8]> {
        if n == 0 {
            return None;
        }
        self.pdb.rec(self.first + n - 1)
    }
}

struct RewriteCtx<'a> {
    res: &'a Resources<'a>,
    flows: &'a [Vec<u8>],
    frag_part: &'a [usize],
    part_count: usize,
    images: HashMap<usize, (String, &'static str)>,
    flow_files: HashMap<usize, (String, &'static str)>,
}

/// Replaces every kindle:... URL in attribute values and CSS url().
fn rewrite_kindle_urls(text: &str, ctx: &mut RewriteCtx) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("kindle:") {
        let start = pos + rel;
        out.push_str(&text[pos..start]);
        let rest = &text[start..];
        let end = rest
            .find(|c: char| {
                c == '"' || c == '\'' || c == ')' || c.is_whitespace() || c == '<' || c == '>'
            })
            .unwrap_or(rest.len());
        let url = &rest[..end];
        out.push_str(&resolve_kindle_url(url, ctx));
        pos = start + end;
    }
    out.push_str(&text[pos..]);
    out
}

fn resolve_kindle_url(url: &str, ctx: &mut RewriteCtx) -> String {
    let l = url.to_ascii_lowercase();
    if let Some(r) = l.strip_prefix("kindle:embed:") {
        let id: String = r
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if let Some(n) = base32(&id) {
            if let Some((name, _)) = ctx.images.get(&n) {
                return name.clone();
            }
            if let Some(data) = ctx.res.get(n) {
                if let Some((ext, media)) = sniff(data) {
                    let name = format!("images/res{n:04}.{ext}");
                    ctx.images.insert(n, (name.clone(), media));
                    return name;
                }
            }
        }
        return String::new();
    }
    if let Some(r) = l.strip_prefix("kindle:flow:") {
        let id: String = r
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if let Some(n) = base32(&id) {
            if let Some((name, _)) = ctx.flow_files.get(&n) {
                return name.clone();
            }
            if let Some(flow) = ctx.flows.get(n) {
                let head =
                    String::from_utf8_lossy(&flow[..flow.len().min(512)]).to_ascii_lowercase();
                let (name, media) = if head.contains("<svg") {
                    (format!("flows/flow{n:04}.svg"), "image/svg+xml")
                } else {
                    (format!("flows/flow{n:04}.css"), "text/css")
                };
                ctx.flow_files.insert(n, (name.clone(), media));
                return name;
            }
        }
        return String::new();
    }
    if let Some(r) = l.strip_prefix("kindle:pos:fid:") {
        let fid: String = r
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if let Some(f) = base32(&fid) {
            let part = ctx.frag_part.get(f).copied().unwrap_or(0);
            if part < ctx.part_count {
                return format!("part{part:04}.xhtml");
            }
        }
        return String::new();
    }
    String::new()
}

/// Turns aid attributes into ids so in-part anchors keep working.
fn aid_to_id(html: &str) -> String {
    html.replace(" aid=\"", " id=\"aid-")
        .replace(" aid='", " id='aid-")
}

fn part_document(part: &[u8]) -> String {
    let text = String::from_utf8_lossy(part).into_owned();
    let t = text.trim_start_matches('\u{feff}');
    if t.trim().is_empty() {
        return "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title></title></head><body></body></html>".into();
    }
    t.to_string()
}

// ---------------------------------------------------------------- main entry

fn full_title(r0: &[u8]) -> Option<String> {
    let off = be32(r0, 16 + 0x44)? as usize;
    let len = be32(r0, 16 + 0x48)? as usize;
    if len == 0 || off + len > r0.len() {
        return None;
    }
    let t = String::from_utf8_lossy(&r0[off..off + len])
        .trim_matches('\0')
        .trim()
        .to_string();
    (!t.is_empty()).then_some(t)
}

/// Stages a DRM-free AZW3 / KF8 file as an EPUB. Returns the staging dir and the EPUB path.
/// Files without a KF8 part fall back to the MOBI6 handler.
pub fn stage_azw3(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read AZW3 file: {e}"))?;
    let pdb = Pdb::parse(&bytes).map_err(|e| format!("cannot parse AZW3 file: {e}"))?;
    let r0 = pdb.rec(0).ok_or("empty AZW3 file")?;
    if encryption_of(r0) != 0 {
        return Err(DRM_MESSAGE.to_string());
    }
    let Some(base) = find_kf8_base(&pdb) else {
        return crate::formats::mobi::stage_mobi(path);
    };
    let k0 = pdb.rec(base).ok_or("missing KF8 header")?;
    if encryption_of(k0) != 0 {
        return Err(DRM_MESSAGE.to_string());
    }
    let raw = read_raw_text(&pdb, base)?;
    if raw.iter().all(|b| b.is_ascii_whitespace() || *b == 0) {
        return Err("AZW3 file contains no readable text (unsupported or damaged file).".into());
    }

    let flows = flows_of(&pdb, base, &raw);
    let (f0s, f0e) = flows[0];
    let flow0 = slice(&raw, f0s, f0e.saturating_sub(f0s));
    let other_flows: Vec<Vec<u8>> = flows
        .iter()
        .map(|&(s, e)| slice(&raw, s, e.saturating_sub(s)).to_vec())
        .collect();

    let field = |off: usize| -> u32 {
        if k0.len() >= off + 4 {
            be32(k0, off).unwrap_or(NONE)
        } else {
            NONE
        }
    };
    let skel_idx = field(0xFC);
    let frag_idx = field(0xF8);
    let ncx_idx = field(0xF4);
    let skel = read_index(&pdb, base, skel_idx);
    let frag = read_index(&pdb, base, frag_idx);
    let (parts, frag_part) = build_parts(flow0, skel.as_ref(), frag.as_ref());

    let first_res = be32(k0, 16 + 0x5C).unwrap_or(NONE);
    let res = Resources {
        pdb: &pdb,
        first: if first_res == NONE {
            pdb.records.len()
        } else {
            base + first_res as usize
        },
    };
    let mut ctx = RewriteCtx {
        res: &res,
        flows: &other_flows,
        frag_part: &frag_part,
        part_count: parts.len(),
        images: HashMap::new(),
        flow_files: HashMap::new(),
    };

    let mut title = full_title(k0)
        .or_else(|| exth_text(k0, 503))
        .or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "AZW3".into());
    if title.trim().is_empty() {
        title = "AZW3".into();
    }
    let author = exth_text(k0, 100).or_else(|| if base != 0 { exth_text(r0, 100) } else { None });
    let language = exth_text(k0, 524).unwrap_or_else(|| "en".into());

    // Cover (EXTH 201, 0-based resource number).
    let cover = exth_u32(k0, 201).filter(|&c| c != NONE).and_then(|c| {
        res.get(c as usize + 1)
            .and_then(sniff)
            .map(|(ext, media)| (c as usize + 1, ext, media))
    });

    let mut docs: Vec<(String, String)> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let html = part_document(p);
        let html = rewrite_kindle_urls(&html, &mut ctx);
        let html = aid_to_id(&html);
        let html = crate::formats::html_fix::preprocess_html(&html).unwrap_or(html);
        docs.push((format!("part{i:04}.xhtml"), html));
    }

    // Table of contents from the KF8 NCX index, otherwise from headings.
    let mut toc: Vec<(String, String)> = Vec::new();
    if let Some(ncx) = read_index(&pdb, base, ncx_idx) {
        for e in &ncx.entries {
            let Some(label) = e
                .tags
                .get(&3)
                .and_then(|v| v.first())
                .and_then(|o| ncx.cncx.get(o))
            else {
                continue;
            };
            let part = e
                .tags
                .get(&6)
                .and_then(|v| v.first())
                .and_then(|&f| frag_part.get(f as usize).copied())
                .unwrap_or(0)
                .min(docs.len().saturating_sub(1));
            toc.push((label.trim().to_string(), format!("part{part:04}.xhtml")));
        }
    }
    if toc.is_empty() {
        for (name, html) in &docs {
            let lower = html.to_ascii_lowercase();
            let mut pos = 0;
            while let Some(rel) = lower[pos..].find("<h") {
                let s = pos + rel;
                let lvl = lower.as_bytes().get(s + 2).copied().unwrap_or(b'0');
                if (b'1'..=b'3').contains(&lvl) {
                    if let Some(open_end) = lower[s..].find('>').map(|i| s + i) {
                        let close = format!("</h{}", lvl as char);
                        let end = lower[open_end..]
                            .find(&close)
                            .map(|i| open_end + i)
                            .unwrap_or(html.len());
                        let text = strip_tags(&html[open_end + 1..end]);
                        if !text.is_empty() {
                            toc.push((text, name.clone()));
                        }
                        pos = end;
                        continue;
                    }
                }
                pos = s + 2;
            }
        }
    }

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
        "    <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n",
    );
    let mut spine = String::new();
    if let Some((n, ext, media)) = cover {
        let name = format!("images/res{n:04}.{ext}");
        ctx.images.entry(n).or_insert((name.clone(), media));
        manifest.push_str(&format!(
            "    <item id=\"cover-image\" href=\"{name}\" media-type=\"{media}\"/>\n"
        ));
        let page = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>COVER</title></head><body style=\"margin:0;text-align:center\"><img src=\"{name}\" alt=\"cover\" style=\"max-width:100%\"/></body></html>"
        );
        zip.add("OEBPS/cover.xhtml", page.as_bytes());
        manifest.push_str(
            "    <item id=\"cover\" href=\"cover.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
        );
        spine.push_str("    <itemref idref=\"cover\"/>\n");
    }
    for (i, (name, html)) in docs.iter().enumerate() {
        manifest.push_str(&format!(
            "    <item id=\"p{i}\" href=\"{name}\" media-type=\"application/xhtml+xml\"/>\n"
        ));
        spine.push_str(&format!("    <itemref idref=\"p{i}\"/>\n"));
        zip.add(&format!("OEBPS/{name}"), html.as_bytes());
    }
    // CSS flows may reference images, so rewrite them before collecting image records.
    let mut flow_ids: Vec<(usize, String, &'static str)> = ctx
        .flow_files
        .iter()
        .map(|(n, (name, media))| (*n, name.clone(), *media))
        .collect();
    flow_ids.sort();
    for (n, name, media) in &flow_ids {
        manifest.push_str(&format!(
            "    <item id=\"flow{n}\" href=\"{name}\" media-type=\"{media}\"/>\n"
        ));
        if let Some(flow) = other_flows.get(*n) {
            let data = if name.ends_with(".css") {
                let css = String::from_utf8_lossy(flow).into_owned();
                rewrite_kindle_urls(&css, &mut ctx).into_bytes()
            } else {
                flow.clone()
            };
            zip.add(&format!("OEBPS/{name}"), &data);
        }
    }
    let mut img_ids: Vec<(usize, String, &'static str)> = ctx
        .images
        .iter()
        .map(|(n, (name, media))| (*n, name.clone(), *media))
        .collect();
    img_ids.sort();
    for (n, name, media) in &img_ids {
        if cover.is_some_and(|(c, _, _)| c == *n) {
            continue;
        }
        manifest.push_str(&format!(
            "    <item id=\"img{n}\" href=\"{name}\" media-type=\"{media}\"/>\n"
        ));
    }
    for (n, name, _) in &img_ids {
        if let Some(data) = res.get(*n) {
            zip.add(&format!("OEBPS/{name}"), data);
        }
    }

    let creator = author
        .as_deref()
        .map(|a| "    <dc:creator>CREATOR</dc:creator>\n".replace("CREATOR", &escape_html(a)))
        .unwrap_or_default();
    let cover_meta = if cover.is_some() {
        "    <meta name=\"cover\" content=\"cover-image\"/>\n"
    } else {
        ""
    };
    let opf = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\" unique-identifier=\"bookid\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <dc:title>TITLE</dc:title>\nCREATOR    <dc:language>LANG</dc:language>\n    <dc:identifier id=\"bookid\">sumatrust-azw3</dc:identifier>\nCOVERMETA  </metadata>\n  <manifest>\nMANIFEST  </manifest>\n  <spine toc=\"ncx\">\nSPINE  </spine>\n</package>\n"
    .replace("TITLE", &escape_html(&title))
    .replace("CREATOR", &creator)
    .replace("LANG", &escape_html(&language))
    .replace("COVERMETA", cover_meta)
    .replace("MANIFEST", &manifest)
    .replace("SPINE", &spine);
    zip.add("OEBPS/content.opf", opf.as_bytes());
    zip.add("OEBPS/toc.ncx", build_ncx(&title, &toc).as_bytes());

    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
    let epub = dir
        .write("book.epub", &zip.finish())
        .map_err(|e| format!("cannot write staged EPUB: {e}"))?;
    Ok((dir, epub))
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

fn build_ncx(title: &str, toc: &[(String, String)]) -> String {
    let mut body = String::new();
    if toc.is_empty() {
        body.push_str(
            &"    <navPoint id=\"n1\" playOrder=\"1\"><navLabel><text>TITLE</text></navLabel><content src=\"part0000.xhtml\"/></navPoint>\n"
                .replace("TITLE", &escape_html(title)),
        );
    }
    for (i, (label, href)) in toc.iter().enumerate() {
        body.push_str(&format!(
            "    <navPoint id=\"n{}\" playOrder=\"{}\"><navLabel><text>{}</text></navLabel><content src=\"{}\"/></navPoint>\n",
            i + 1,
            i + 1,
            escape_html(label),
            href
        ));
    }
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n  <head><meta name=\"dtb:uid\" content=\"sumatrust-azw3\"/></head>\n  <docTitle><text>TITLE</text></docTitle>\n  <navMap>\nBODY  </navMap>\n</ncx>\n"
    .replace("TITLE", &escape_html(title))
    .replace("BODY", &body)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn p16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_be_bytes());
    }
    fn p32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_be_bytes());
    }
    fn vint(mut v: u32) -> Vec<u8> {
        let mut out = vec![(v & 0x7F) as u8 | 0x80];
        v >>= 7;
        while v > 0 {
            out.insert(0, (v & 0x7F) as u8);
            v >>= 7;
        }
        out
    }

    /// Builds an INDX meta record + one entry record.
    fn index_records(
        tags: &[(u8, u8, u8, u8)],
        entries: &[(String, u8, Vec<u32>)],
        cncx: &[&str],
    ) -> Vec<Vec<u8>> {
        let mut meta = Vec::new();
        meta.extend_from_slice(b"INDX");
        p32(&mut meta, 192);
        p32(&mut meta, 0);
        p32(&mut meta, 0);
        p32(&mut meta, 0);
        p32(&mut meta, 0); // idxt
        p32(&mut meta, 1); // one entry record
        p32(&mut meta, 65001);
        p32(&mut meta, 0);
        p32(&mut meta, entries.len() as u32);
        while meta.len() < 52 {
            p32(&mut meta, 0);
        }
        p32(&mut meta, if cncx.is_empty() { 0 } else { 1 });
        while meta.len() < 192 {
            meta.push(0);
        }
        let tagx_len = 12 + 4 * tags.len();
        meta.extend_from_slice(b"TAGX");
        p32(&mut meta, tagx_len as u32);
        p32(&mut meta, 1);
        for t in tags {
            meta.extend_from_slice(&[t.0, t.1, t.2, t.3]);
        }

        let mut rec = vec![0u8; 192];
        rec[0..4].copy_from_slice(b"INDX");
        rec[4..8].copy_from_slice(&192u32.to_be_bytes());
        let mut offsets = Vec::new();
        for (key, ctrl, values) in entries {
            offsets.push(rec.len() as u16);
            rec.push(key.len() as u8);
            rec.extend_from_slice(key.as_bytes());
            rec.push(*ctrl);
            for v in values {
                rec.extend_from_slice(&vint(*v));
            }
        }
        let idxt = rec.len() as u32;
        rec[20..24].copy_from_slice(&idxt.to_be_bytes());
        rec[24..28].copy_from_slice(&(entries.len() as u32).to_be_bytes());
        rec.extend_from_slice(b"IDXT");
        for o in offsets {
            p16(&mut rec, o);
        }
        let mut out = vec![meta, rec];
        if !cncx.is_empty() {
            let mut c = Vec::new();
            for s in cncx {
                c.extend_from_slice(&vint(s.len() as u32));
                c.extend_from_slice(s.as_bytes());
            }
            out.push(c);
        }
        out
    }

    fn palmdoc_compress_literal(data: &[u8]) -> Vec<u8> {
        // Literal encoding: bytes 0x09..=0x7F as-is; others via a 1-byte literal run is not
        // possible for arbitrary bytes, so emit runs of up to 8 raw bytes prefixed by count
        // for bytes outside that range.
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            let b = data[i];
            if (0x09..=0x7F).contains(&b) {
                out.push(b);
                i += 1;
            } else {
                let mut run = Vec::new();
                while i < data.len() && run.len() < 8 && !(0x09..=0x7F).contains(&data[i]) {
                    run.push(data[i]);
                    i += 1;
                }
                out.push(run.len() as u8);
                out.extend_from_slice(&run);
            }
        }
        out
    }

    pub(crate) struct Kf8Options {
        pub encryption: u16,
        pub palmdoc: bool,
        pub joint: bool,
    }

    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x02, 0x00, 0x00, 0x00, 0xFD,
        0xD4, 0x9A, 0x73, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
        0xCF, 0xC0, 0xC0, 0xF0, 0x9F, 0x81, 0x01, 0x00, 0x09, 0xFE, 0x01, 0xFF, 0xD1, 0x73, 0x1D,
        0x20, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn kf8_header(
        text_len: usize,
        text_records: u16,
        compression: u16,
        encryption: u16,
        version: u32,
        records: &[u32; 5],
        title: &str,
        exth: &[(u32, Vec<u8>)],
    ) -> Vec<u8> {
        let mut r0 = Vec::new();
        p16(&mut r0, compression);
        p16(&mut r0, 0);
        p32(&mut r0, text_len as u32);
        p16(&mut r0, text_records);
        p16(&mut r0, 4096);
        p16(&mut r0, encryption);
        p16(&mut r0, 0);
        let m = r0.len();
        r0.extend_from_slice(b"MOBI");
        p32(&mut r0, 264);
        p32(&mut r0, 2);
        p32(&mut r0, 65001);
        p32(&mut r0, 1);
        p32(&mut r0, version);
        while r0.len() < m + 0x40 {
            p32(&mut r0, NONE);
        }
        p32(&mut r0, 0); // first non-book
        let name_off_pos = r0.len();
        p32(&mut r0, 0);
        p32(&mut r0, title.len() as u32);
        p32(&mut r0, 0x409);
        while r0.len() < m + 0x5C {
            r0.push(0);
        }
        p32(&mut r0, records[4]); // first resource
        while r0.len() < m + 0x70 {
            r0.push(0);
        }
        p32(&mut r0, 0x40); // EXTH present
        while r0.len() < m + 0xB0 {
            r0.push(0);
        }
        p32(&mut r0, records[3]); // FDST
        p32(&mut r0, 2); // flow count
        while r0.len() < m + 0xE4 {
            r0.push(0);
        }
        p32(&mut r0, 0); // 0xF4 ncx
        p32(&mut r0, records[1]); // fragment
        p32(&mut r0, records[0]); // skeleton
        p32(&mut r0, NONE);
        p32(&mut r0, NONE);
        let hlen = (r0.len() - m) as u32;
        r0[m + 4..m + 8].copy_from_slice(&hlen.to_be_bytes());
        // EXTH
        let mut body = Vec::new();
        let mut count = 0;
        for (k, d) in exth {
            p32(&mut body, *k);
            p32(&mut body, (d.len() + 8) as u32);
            body.extend_from_slice(d);
            while body.len() % 4 != 0 {
                body.push(0);
            }
            count += 1;
        }
        r0.extend_from_slice(b"EXTH");
        p32(&mut r0, (body.len() + 12) as u32);
        p32(&mut r0, count);
        r0.extend_from_slice(&body);
        while r0.len() % 4 != 0 {
            r0.push(0);
        }
        let off = r0.len() as u32;
        r0[name_off_pos..name_off_pos + 4].copy_from_slice(&off.to_be_bytes());
        r0.extend_from_slice(title.as_bytes());
        r0.extend_from_slice(&[0, 0]);
        r0
    }

    fn pdb(records: &[Vec<u8>]) -> Vec<u8> {
        let n = records.len();
        let mut out = vec![0u8; 32];
        out[..4].copy_from_slice(b"Test");
        out.extend_from_slice(&[0; 28]);
        out.extend_from_slice(b"BOOKMOBI");
        out.extend_from_slice(&[0; 8]);
        p16(&mut out, n as u16);
        let mut offset = 78 + 8 * n + 2;
        for (i, r) in records.iter().enumerate() {
            p32(&mut out, offset as u32);
            out.extend_from_slice(&[0, 0, 0, i as u8]);
            offset += r.len();
        }
        out.extend_from_slice(&[0, 0]);
        for r in records {
            out.extend_from_slice(r);
        }
        out
    }

    /// Synthetic standalone KF8 (or joint MOBI6+KF8) book with skeleton/fragment split,
    /// a CSS flow, an embedded image and Persian + English text.
    pub(crate) fn synth_azw3(opts: &Kf8Options) -> Vec<u8> {
        let skel = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>KF8</title><link href=\"kindle:flow:0001?mime=text/css\" rel=\"stylesheet\" type=\"text/css\"/></head><body></body></html>";
        let frag = "<h1>Kindle Chapter</h1><p>Hello azw3needle world</p><p dir=\"rtl\">سلام کتابخوان فارسی</p><p><img src=\"kindle:embed:0001?mime=image/png\"/></p>".as_bytes();
        let css = b"h1 { color: #204080; } p { font-size: 12pt; }";
        let insert = skel.windows(7).position(|w| w == b"</body>").unwrap();
        let mut flow0 = Vec::new();
        flow0.extend_from_slice(skel);
        flow0.extend_from_slice(frag);
        let mut raw = flow0.clone();
        let flow0_len = raw.len();
        raw.extend_from_slice(css);

        let text_record = if opts.palmdoc {
            palmdoc_compress_literal(&raw)
        } else {
            raw.clone()
        };
        let compression = if opts.palmdoc { 2 } else { 1 };

        let skel_tags = [(1u8, 1u8, 0x01u8, 0u8), (6, 2, 0x02, 0), (0, 0, 0, 1)];
        let skel_idx = index_records(
            &skel_tags,
            &[(
                "SKEL0000000000".to_string(),
                0x03,
                vec![1, 0, skel.len() as u32],
            )],
            &[],
        );
        let frag_tags = [
            (2u8, 1u8, 0x01u8, 0u8),
            (3, 1, 0x02, 0),
            (4, 1, 0x04, 0),
            (6, 2, 0x08, 0),
            (0, 0, 0, 1),
        ];
        let frag_idx = index_records(
            &frag_tags,
            &[(insert.to_string(), 0x0E, vec![0, 0, 0, frag.len() as u32])],
            &[],
        );
        let mut fdst = Vec::new();
        fdst.extend_from_slice(b"FDST");
        p32(&mut fdst, 12);
        p32(&mut fdst, 2);
        p32(&mut fdst, 0);
        p32(&mut fdst, flow0_len as u32);
        p32(&mut fdst, flow0_len as u32);
        p32(&mut fdst, raw.len() as u32);

        // record order: 0 header, 1 text, 2.. skel index, frag index, image, fdst
        let skel_at = 2u32;
        let frag_at = skel_at + skel_idx.len() as u32;
        let image_at = frag_at + frag_idx.len() as u32;
        let fdst_at = image_at + 1;
        let header = kf8_header(
            raw.len(),
            1,
            compression,
            opts.encryption,
            8,
            &[skel_at, frag_at, NONE, fdst_at, image_at],
            "Synthetic KF8 Book",
            &[(100, "Test Author".as_bytes().to_vec())],
        );
        let mut recs = vec![header, text_record];
        recs.extend(skel_idx);
        recs.extend(frag_idx);
        recs.push(PNG.to_vec());
        recs.push(fdst);
        recs.push(vec![0xE9, 0x8E, 0x0D, 0x0A]);

        if !opts.joint {
            return pdb(&recs);
        }
        // Joint file: minimal MOBI6 record 0 + MOBI6 text + BOUNDARY + KF8 records.
        let mobi6_text = b"<html><body><p>Old MOBI6 part</p></body></html>".to_vec();
        let mut h = Vec::new();
        p16(&mut h, 1);
        p16(&mut h, 0);
        p32(&mut h, mobi6_text.len() as u32);
        p16(&mut h, 1);
        p16(&mut h, 4096);
        p16(&mut h, 0);
        p16(&mut h, 0);
        h.extend_from_slice(b"MOBI");
        p32(&mut h, 232);
        p32(&mut h, 2);
        p32(&mut h, 65001);
        p32(&mut h, 1);
        p32(&mut h, 6);
        while h.len() < 16 + 232 {
            h.push(0);
        }
        let kf8_base = 3u32; // 0 header, 1 text, 2 boundary
        let mut body = Vec::new();
        p32(&mut body, 121);
        p32(&mut body, 12);
        p32(&mut body, kf8_base);
        h[16 + 0x70..16 + 0x74].copy_from_slice(&0x40u32.to_be_bytes());
        h.extend_from_slice(b"EXTH");
        p32(&mut h, (body.len() + 12) as u32);
        p32(&mut h, 1);
        h.extend_from_slice(&body);
        let mut joint = vec![h, mobi6_text, b"BOUNDARY".to_vec()];
        joint.extend(recs);
        pdb(&joint)
    }

    fn temp(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sumatrust-azw3-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    fn staged_entries(path: &Path) -> Vec<(String, Vec<u8>)> {
        let (dir, epub) = stage_azw3(path).expect("stage azw3");
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&epub).unwrap()).unwrap();
        let mut out = Vec::new();
        for i in 0..archive.len() {
            let mut f = archive.by_index(i).unwrap();
            let name = f.name().to_string();
            let mut data = Vec::new();
            use std::io::Read;
            f.read_to_end(&mut data).unwrap();
            out.push((name, data));
        }
        drop(archive);
        drop(dir);
        out
    }

    #[test]
    fn rebuilds_kf8_skeleton_and_fragment_with_css_and_images() {
        let data = synth_azw3(&Kf8Options {
            encryption: 0,
            palmdoc: false,
            joint: false,
        });
        let p = temp("book.azw3", &data);
        let entries = staged_entries(&p);
        let part = entries
            .iter()
            .find(|(n, _)| n == "OEBPS/part0000.xhtml")
            .expect("part");
        let html = String::from_utf8_lossy(&part.1);
        assert!(html.contains("Hello azw3needle world"), "{html}");
        assert!(html.contains("سلام کتابخوان فارسی"), "{html}");
        assert!(html.contains("flows/flow0001.css"), "{html}");
        assert!(html.contains("images/res0001.png"), "{html}");
        assert!(!html.contains("kindle:"), "{html}");
        assert!(entries.iter().any(|(n, _)| n == "OEBPS/flows/flow0001.css"));
        assert!(entries.iter().any(|(n, _)| n == "OEBPS/images/res0001.png"));
        let opf = entries
            .iter()
            .find(|(n, _)| n == "OEBPS/content.opf")
            .unwrap();
        let opf = String::from_utf8_lossy(&opf.1);
        assert!(opf.contains("Synthetic KF8 Book"), "{opf}");
        assert!(opf.contains("Test Author"), "{opf}");
    }

    #[test]
    fn palmdoc_compressed_kf8_is_decompressed() {
        let data = synth_azw3(&Kf8Options {
            encryption: 0,
            palmdoc: true,
            joint: false,
        });
        let p = temp("palmdoc.azw3", &data);
        let entries = staged_entries(&p);
        let part = entries
            .iter()
            .find(|(n, _)| n == "OEBPS/part0000.xhtml")
            .expect("part");
        assert!(String::from_utf8_lossy(&part.1).contains("Hello azw3needle world"));
    }

    #[test]
    fn joint_mobi6_kf8_reads_the_kf8_part() {
        let data = synth_azw3(&Kf8Options {
            encryption: 0,
            palmdoc: false,
            joint: true,
        });
        let p = temp("joint.azw3", &data);
        let entries = staged_entries(&p);
        let part = entries
            .iter()
            .find(|(n, _)| n == "OEBPS/part0000.xhtml")
            .expect("part");
        let html = String::from_utf8_lossy(&part.1);
        assert!(html.contains("Hello azw3needle world"), "{html}");
        assert!(!html.contains("Old MOBI6 part"), "{html}");
    }

    #[test]
    fn drm_protected_azw3_reports_friendly_error() {
        let data = synth_azw3(&Kf8Options {
            encryption: 2,
            palmdoc: false,
            joint: false,
        });
        let p = temp("drm.azw3", &data);
        let err = stage_azw3(&p).unwrap_err();
        assert_eq!(err, DRM_MESSAGE);
        assert!(err.contains("DRM"));
    }
}
