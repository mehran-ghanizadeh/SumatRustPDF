//! CBR comic archives: extract images with the pure-Rust rars crate, sort them naturally,
//! and package them as a stored-ZIP CBZ that MuPDF can open.

use crate::formats::staging::StagingDir;
use crate::formats::zipstore::StoredZipWriter;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

const IMAGE_EXTS: [&str; 8] = ["jpg", "jpeg", "png", "webp", "gif", "bmp", "jfif", "avif"];

fn is_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let file = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
    if lower.contains("__macosx/") || file.starts_with('.') {
        return false;
    }
    file.rsplit_once('.')
        .map(|(_, ext)| IMAGE_EXTS.contains(&ext))
        .unwrap_or(false)
}

/// Natural (human) comparison: digit runs compare numerically, others case-insensitively.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let si = i;
            let sj = j;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let na: String = a[si..i].iter().collect::<String>().trim_start_matches('0').to_string();
            let nb: String = b[sj..j].iter().collect::<String>().trim_start_matches('0').to_string();
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(&nb));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let ord = a[i].cmp(&b[j]);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(&b))
}

/// Stages a CBR as a CBZ. Returns the staging dir and the CBZ path.
pub fn stage_cbr(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let archive = rars::ArchiveReader::read_path(path).map_err(|e| format!("cannot read CBR archive: {e}"))?;
    if archive.has_encrypted_headers() {
        return Err("This CBR archive is password-protected and cannot be opened.".into());
    }
    let encoding = archive.detect_legacy_name_encoding();
    let members = archive.index();
    let mut images: Vec<(String, Vec<u8>)> = Vec::new();
    for idx in 0..members.len() {
        let Some(m) = members.get(idx) else {
            continue;
        };
        if m.is_directory() || !m.has_payload() {
            continue;
        }
        let name = m
            .decoded_name(encoding)
            .map(|c| String::from_utf8_lossy(c.as_ref()).into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(m.name_bytes()).into_owned());
        if !is_image(&name) {
            continue;
        }
        match archive.read_member_at(idx, None) {
            Ok(Some(data)) => images.push((name.replace('\\', "/"), data)),
            Ok(None) => {}
            Err(e) => return Err(format!("cannot extract '{name}' from CBR: {e}")),
        }
    }
    if images.is_empty() {
        return Err("CBR archive contains no images.".into());
    }
    images.sort_by(|a, b| natural_cmp(&a.0, &b.0));

    let mut zip = StoredZipWriter::new();
    for (i, (name, data)) in images.iter().enumerate() {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_else(|| "jpg".into());
        zip.add(&format!("page{:05}.{ext}", i + 1), data);
    }
    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
    let cbz = dir
        .write("comic.cbz", &zip.finish())
        .map_err(|e| format!("cannot write staged CBZ: {e}"))?;
    Ok((dir, cbz))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_sort_orders_numbers_numerically() {
        let mut v = vec!["page10.jpg", "page2.jpg", "Page1.jpg", "page02a.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["Page1.jpg", "page2.jpg", "page02a.jpg", "page10.jpg"]);
        let mut d = vec!["ch2/1.png", "ch10/1.png", "ch1/2.png"];
        d.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(d, vec!["ch1/2.png", "ch2/1.png", "ch10/1.png"]);
    }

    #[test]
    fn image_filter_skips_metadata_and_non_images() {
        assert!(is_image("a/page1.JPG"));
        assert!(!is_image("ComicInfo.xml"));
        assert!(!is_image("__MACOSX/._page1.jpg"));
    }
}
