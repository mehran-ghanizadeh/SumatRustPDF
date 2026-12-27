use super::{wrap_plain_text_as_html, StagingDir};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use sumatrust_core::formats::{is_compressed_txt_name, CompressedTxtKind};

/// Upper bound on the decompressed size of a compressed text file (decompression-bomb guard).
pub const MAX_DECOMPRESSED_TXT_BYTES: usize = 128 * 1024 * 1024;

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

fn kind_label(kind: CompressedTxtKind) -> &'static str {
    match kind {
        CompressedTxtKind::Gzip => "gzip (.txt.gz)",
        CompressedTxtKind::Bzip2 => "bzip2 (.txt.bz2)",
        CompressedTxtKind::Xz => "xz (.txt.xz)",
        CompressedTxtKind::Zstd => "zstd (.txt.zst)",
    }
}

/// Reads decompressed bytes from `reader`, failing once more than `limit` bytes are produced.
fn read_bounded<R: Read>(reader: R, limit: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > limit {
        return Err(too_large(limit));
    }
    Ok(out)
}

fn too_large(limit: usize) -> String {
    format!(
        "decompressed text is larger than the {} MB limit",
        limit / (1024 * 1024)
    )
}

/// A `Write` sink that refuses to grow beyond `limit + 1` bytes.
struct BoundedWriter {
    buf: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for BoundedWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let room = (self.limit + 1).saturating_sub(self.buf.len());
        if data.len() > room {
            self.buf.extend_from_slice(&data[..room]);
            self.exceeded = true;
            return Err(std::io::Error::other("decompressed text exceeds size limit"));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Decompresses a compressed text file's bytes with a pure-Rust decoder, bounded by `limit`.
pub fn decompress_txt_with_limit(
    kind: CompressedTxtKind,
    compressed: &[u8],
    limit: usize,
) -> Result<Vec<u8>, String> {
    let label = kind_label(kind);
    let result = match kind {
        CompressedTxtKind::Gzip => {
            read_bounded(flate2::read::MultiGzDecoder::new(compressed), limit)
        }
        CompressedTxtKind::Bzip2 => read_bounded(bzip2_rs::DecoderReader::new(compressed), limit),
        CompressedTxtKind::Zstd => match ruzstd::decoding::StreamingDecoder::new(compressed) {
            Ok(dec) => read_bounded(dec, limit),
            Err(e) => Err(e.to_string()),
        },
        CompressedTxtKind::Xz => {
            let mut input = std::io::BufReader::new(compressed);
            let mut sink = BoundedWriter {
                buf: Vec::new(),
                limit,
                exceeded: false,
            };
            let res = lzma_rs::xz_decompress(&mut input, &mut sink);
            if sink.exceeded || sink.buf.len() > limit {
                Err(too_large(limit))
            } else {
                if let Err(e) = res {
                    Err(e.to_string())
                } else {
                    Ok(sink.buf)
                }
            }
        }
    };
    result.map_err(|e| format!("cannot decompress {label} text file: {e}"))
}

/// Reads and decompresses a `.txt.gz` / `.txt.bz2` / `.txt.xz` / `.txt.zst` file, then stages it
/// through the same pipeline as a plain `.txt` file.
pub fn stage_compressed_txt(path: &Path) -> Result<(StagingDir, PathBuf), String> {
    let kind = is_compressed_txt_name(path)
        .ok_or_else(|| format!("not a compressed text file: {}", path.display()))?;
    let compressed = std::fs::read(path)
        .map_err(|e| format!("cannot read compressed text file: {e}"))?;
    let bytes = decompress_txt_with_limit(kind, &compressed, MAX_DECOMPRESSED_TXT_BYTES)?;
    stage_txt(&bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const SAMPLE: &str = "Plain text line\r\nSecond line with <tags> & \"quotes\" and a<b.\r\nمتن فارسی برای جستجو\r\nneedle cztxtneedle\r\n";

    /// bzip2 stream of `SAMPLE` (produced with Python's bz2 module; bzip2-rs is decode-only).
    pub(crate) const SAMPLE_BZ2: &[u8] = &[
        0x42, 0x5A, 0x68, 0x39, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0x98, 0x1B, 0x71, 0x58, 0x00,
        0x00, 0x0E, 0x5B, 0xDA, 0x00, 0x12, 0x51, 0x01, 0x00, 0x05, 0x48, 0x00, 0x3E, 0xE5, 0xAE,
        0xD0, 0x23, 0x44, 0x00, 0xD4, 0x28, 0x00, 0x00, 0x68, 0x20, 0x00, 0x75, 0x0D, 0x44, 0x68,
        0x64, 0x64, 0x00, 0x34, 0x62, 0x00, 0x64, 0x1A, 0xA6, 0xD1, 0x32, 0x34, 0x00, 0xC8, 0xD0,
        0x00, 0x0D, 0x06, 0x02, 0x71, 0xAA, 0x95, 0x1D, 0x54, 0xAD, 0x4E, 0x3B, 0x4F, 0xB0, 0xDB,
        0x0A, 0x03, 0x18, 0x47, 0xA8, 0x12, 0xDC, 0x56, 0x2C, 0xA4, 0x04, 0x10, 0x46, 0x33, 0x4E,
        0x08, 0x24, 0x20, 0xA5, 0x90, 0x33, 0x1A, 0x82, 0x02, 0xE5, 0xD2, 0x20, 0x75, 0x2D, 0x97,
        0xD3, 0xAB, 0x6D, 0x9D, 0x34, 0x19, 0xCE, 0x31, 0xD4, 0x97, 0x81, 0x01, 0x02, 0x10, 0x72,
        0xF3, 0xC3, 0xC2, 0x7B, 0xDF, 0xF2, 0xA1, 0x72, 0x51, 0x12, 0x7F, 0x17, 0x72, 0x45, 0x38,
        0x50, 0x90, 0x98, 0x1B, 0x71, 0x58,
    ];

    pub(crate) fn compress_sample(kind: CompressedTxtKind) -> Vec<u8> {
        let data = SAMPLE.as_bytes();
        match kind {
            CompressedTxtKind::Gzip => {
                let mut e =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            }
            CompressedTxtKind::Bzip2 => SAMPLE_BZ2.to_vec(),
            CompressedTxtKind::Xz => {
                let mut out = Vec::new();
                lzma_rs::xz_compress(&mut std::io::BufReader::new(data), &mut out).unwrap();
                out
            }
            CompressedTxtKind::Zstd => ruzstd::encoding::compress_to_vec(
                data,
                ruzstd::encoding::CompressionLevel::Fastest,
            ),
        }
    }

    const KINDS: [CompressedTxtKind; 4] = [
        CompressedTxtKind::Gzip,
        CompressedTxtKind::Bzip2,
        CompressedTxtKind::Xz,
        CompressedTxtKind::Zstd,
    ];

    #[test]
    fn decompresses_all_four_formats() {
        for kind in KINDS {
            let c = compress_sample(kind);
            let out = decompress_txt_with_limit(kind, &c, MAX_DECOMPRESSED_TXT_BYTES)
                .unwrap_or_else(|e| panic!("{kind:?}: {e}"));
            assert_eq!(out, SAMPLE.as_bytes(), "{kind:?}");
        }
    }

    #[test]
    fn corrupt_data_returns_error_without_panicking() {
        for kind in KINDS {
            let good = compress_sample(kind);
            for bad in [
                b"this is definitely not compressed text data".to_vec(),
                Vec::new(),
                good[..good.len() / 2].to_vec(),
            ] {
                let res = std::panic::catch_unwind(|| {
                    decompress_txt_with_limit(kind, &bad, MAX_DECOMPRESSED_TXT_BYTES)
                });
                let res = res.unwrap_or_else(|_| panic!("{kind:?}: decoder panicked"));
                assert!(res.is_err(), "{kind:?}: corrupt input must fail");
            }
        }
    }

    #[test]
    fn decompression_bomb_is_rejected_by_limit() {
        let big = vec![b'a'; 4 * 1024 * 1024];
        for kind in KINDS {
            let c = match kind {
                CompressedTxtKind::Bzip2 => continue, // no pure-Rust encoder; same guard path as gzip
                CompressedTxtKind::Gzip => {
                    let mut e =
                        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
                    e.write_all(&big).unwrap();
                    e.finish().unwrap()
                }
                CompressedTxtKind::Xz => {
                    let mut out = Vec::new();
                    lzma_rs::xz_compress(&mut std::io::BufReader::new(&big[..]), &mut out).unwrap();
                    out
                }
                CompressedTxtKind::Zstd => ruzstd::encoding::compress_to_vec(
                    &big[..],
                    ruzstd::encoding::CompressionLevel::Fastest,
                ),
            };
            let err = decompress_txt_with_limit(kind, &c, 1024 * 1024).unwrap_err();
            assert!(err.contains("limit"), "{kind:?}: {err}");
            let ok = decompress_txt_with_limit(kind, &c, big.len()).unwrap();
            assert_eq!(ok.len(), big.len(), "{kind:?}: exactly at limit is allowed");
        }
    }
}
