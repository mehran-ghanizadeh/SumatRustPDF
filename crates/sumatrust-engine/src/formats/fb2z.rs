//! Compressed FictionBook (.fb2z, .fb2.zip): extract the .fb2 entry from the ZIP
//! archive into a per-document staging directory and open it with MuPDF's FB2 handler.

use crate::formats::staging::StagingDir;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Upper bound on the uncompressed size of the FB2 entry (zip-bomb guard).
pub const MAX_FB2_BYTES: u64 = 256 * 1024 * 1024;

/// Whether the file name ends with the compound extension .fb2.zip (any case).
pub fn is_fb2_zip_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".fb2.zip"))
}

fn looks_like_fb2(data: &[u8]) -> bool {
    let probe = &data[..data.len().min(4096)];
    let text = if probe.starts_with(&[0xFF, 0xFE]) || probe.starts_with(&[0xFE, 0xFF]) {
        let le = probe[0] == 0xFF;
        let units: Vec<u16> = probe[2..]
            .chunks_exact(2)
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(probe).into_owned()
    };
    let t = text.trim_start_matches('\u{feff}').trim_start();
    let lower = t.to_ascii_lowercase();
    lower.starts_with("<?xml") || lower.starts_with("<fictionbook")
}

/// Extracts the FB2 document from a .fb2z / .fb2.zip archive into a staging directory.
pub fn stage_fb2z(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read FB2 archive: {e}"))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("cannot open FB2 archive (not a valid ZIP file): {e}"))?;

    let mut names: Vec<(usize, String, bool)> = Vec::new();
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        names.push((i, entry.name().to_string(), entry.encrypted()));
    }

    let mut chosen = names
        .iter()
        .find(|(_, n, _)| n.to_ascii_lowercase().ends_with(".fb2"))
        .cloned();

    if chosen.is_none() && names.len() == 1 {
        let (i, _, _) = names[0];
        if let Ok(mut entry) = archive.by_index(i) {
            let mut head = vec![0u8; 4096];
            let mut n = 0;
            while n < head.len() {
                match entry.read(&mut head[n..]) {
                    Ok(0) => break,
                    Ok(k) => n += k,
                    Err(_) => break,
                }
            }
            head.truncate(n);
            if looks_like_fb2(&head) {
                chosen = Some(names[0].clone());
            }
        }
    }

    let Some((index, name, encrypted)) = chosen else {
        return Err("No FictionBook (.fb2) file was found inside this archive.".into());
    };
    if encrypted {
        return Err("The FB2 archive is password-protected and cannot be opened.".into());
    }

    let mut entry = archive
        .by_index(index)
        .map_err(|e| format!("cannot read '{name}' from the FB2 archive: {e}"))?;
    if entry.size() > MAX_FB2_BYTES {
        return Err("The FB2 file inside this archive is too large (over 256 MB).".into());
    }
    let mut data = Vec::with_capacity(entry.size().min(16 * 1024 * 1024) as usize);
    entry
        .by_ref()
        .take(MAX_FB2_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("cannot decompress '{name}' from the FB2 archive: {e}"))?;
    if data.len() as u64 > MAX_FB2_BYTES {
        return Err("The FB2 file inside this archive is too large (over 256 MB).".into());
    }
    if data.is_empty() {
        return Err("The FB2 file inside this archive is empty.".into());
    }

    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
    let staged = dir
        .write("book.fb2", &data)
        .map_err(|e| format!("cannot write staged FB2 file: {e}"))?;
    Ok((dir, staged))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) const SAMPLE_FB2: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info><genre>sf</genre><book-title>Zipped Book</book-title><lang>en</lang></title-info></description>
<body><section><title><p>Zipped Chapter</p></title><p>Hello fb2zneedle world.</p><p>سلام دنیای فشرده</p></section></body>
</FictionBook>
"#;

    pub(crate) fn zip_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn temp(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sumatrust-fb2z-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn compound_fb2_zip_name_is_detected_case_insensitively() {
        assert!(is_fb2_zip_name(Path::new("book.fb2.zip")));
        assert!(is_fb2_zip_name(Path::new("C:\\x\\BOOK.FB2.ZIP")));
        assert!(!is_fb2_zip_name(Path::new("book.zip")));
        assert!(!is_fb2_zip_name(Path::new("book.fb2")));
    }

    #[test]
    fn extracts_fb2_entry_case_insensitively() {
        let z = zip_entries(&[
            ("readme.txt", b"hi"),
            ("inner/Book.FB2", SAMPLE_FB2.as_bytes()),
        ]);
        let p = temp("a.fb2z", &z);
        let (dir, staged) = stage_fb2z(&p).expect("stage fb2z");
        assert!(staged.ends_with("book.fb2"));
        assert_eq!(std::fs::read(&staged).unwrap(), SAMPLE_FB2.as_bytes());
        drop(dir);
    }

    #[test]
    fn single_unnamed_entry_that_looks_like_fb2_is_used() {
        let z = zip_entries(&[("book.xml", SAMPLE_FB2.as_bytes())]);
        let p = temp("b.fb2.zip", &z);
        let (dir, staged) = stage_fb2z(&p).expect("stage single entry");
        assert_eq!(std::fs::read(&staged).unwrap(), SAMPLE_FB2.as_bytes());
        drop(dir);
    }

    #[test]
    fn archive_without_fb2_reports_clear_error() {
        let z = zip_entries(&[("a.txt", b"hello"), ("b.txt", b"world")]);
        let p = temp("c.fb2z", &z);
        let err = stage_fb2z(&p).unwrap_err();
        assert!(err.contains(".fb2"), "{err}");
        let p2 = temp("d.fb2z", b"not a zip at all");
        assert!(stage_fb2z(&p2).unwrap_err().contains("ZIP"));
    }
}
