use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

/// Per-document temporary directory under %TEMP%\SumatRustPDF\staging\<unique>.
/// Removed automatically when dropped (i.e. when the owning document is closed).
#[derive(Debug)]
pub struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    pub fn create() -> std::io::Result<Self> {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir()
            .join("SumatRustPDF")
            .join("staging")
            .join(format!("{}-{}-{}", std::process::id(), nanos, n));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, relative: &str, data: &[u8]) -> std::io::Result<PathBuf> {
        let target = self.path.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, data)?;
        Ok(target)
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Makes an archive-internal path safe to write under a staging directory:
/// strips leading slashes/drive letters, drops "." and rejects ".." components.
pub fn safe_relative_path(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    for comp in normalized.split('/') {
        let comp = comp.trim();
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." || comp.contains(':') && parts.is_empty() && comp.len() == 2 {
            if comp == ".." {
                return None;
            }
            continue;
        }
        let cleaned: String = comp
            .chars()
            .map(|c| if "<>\"|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c })
            .collect();
        parts.push(cleaned);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_dir_is_removed_on_drop() {
        let path;
        {
            let dir = StagingDir::create().unwrap();
            dir.write("a/b.txt", b"x").unwrap();
            path = dir.path().to_path_buf();
            assert!(path.join("a/b.txt").exists());
        }
        assert!(!path.exists());
    }

    #[test]
    fn safe_relative_path_blocks_traversal() {
        assert_eq!(safe_relative_path("/dir/page.htm").as_deref(), Some("dir/page.htm"));
        assert_eq!(safe_relative_path("\\dir\\page.htm").as_deref(), Some("dir/page.htm"));
        assert_eq!(safe_relative_path("../../evil.txt"), None);
        assert_eq!(safe_relative_path("a/../../evil.txt"), None);
    }
}
