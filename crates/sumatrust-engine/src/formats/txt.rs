use super::{wrap_plain_text_as_html, StagingDir};
use std::path::PathBuf;

/// Converts a text file into a staged UTF-8 HTML document. Returns the staging dir and HTML path.
pub fn stage_txt(bytes: &[u8]) -> Result<(StagingDir, PathBuf), String> {
    let text = super::decode_text(bytes);
    let html = wrap_plain_text_as_html(&text);
    let dir = StagingDir::create().map_err(|e| format!("cannot create staging directory: {e}"))?;
    let path = dir
        .write("document.html", html.as_bytes())
        .map_err(|e| format!("cannot write staged text document: {e}"))?;
    Ok((dir, path))
}
