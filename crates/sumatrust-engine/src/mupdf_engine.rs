use crate::cache::{CacheKey, PageCache};
use crate::{DocEngine, DocHandle, EngineError, RenderRequest};
use mupdf::text_page::{TextBlockType, TextPageFlags};
use mupdf::{Colorspace, Device, Document, Matrix, Outline, Pixmap, Quad, Rect};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use sumatrust_core::color::apply_render_mode_bgra;
use sumatrust_core::model::{
    DocumentMeta, LinkInfo, LinkTarget, OutlineItem, PageBox, PageSize, RenderMode, RenderedPage,
    SearchMatch,
};

const MAX_RENDER_SIDE: u32 = 8192;
/// Default layout for reflowable documents (A4 at 12 pt).
const REFLOW_WIDTH: f32 = 595.0;
const REFLOW_HEIGHT: f32 = 842.0;
const REFLOW_EM: f32 = 12.0;

const DEFAULT_CACHE_BYTES: usize = 128 * 1024 * 1024; // 128 MiB

struct OpenDoc {
    /// None for native metafile (WMF/EMF) documents rendered through GDI+.
    doc: Option<Document>,
    #[cfg(windows)]
    metafile: Option<crate::formats::metafile::MetafileDoc>,
    meta: DocumentMeta,
    /// Temporary files for converted formats (TXT, MHTML, CHM); removed on drop/close.
    _staging: Option<crate::formats::StagingDir>,
    /// Preprocessed HTML copy stored next to the original; removed on close.
    _sidecar: Option<crate::formats::html_fix::SidecarFile>,
    /// Markdown sidecar or staging directory; removed on close.
    _markdown: Option<crate::formats::markdown::MarkdownStaging>,
}

enum WorkerCmd {
    Open {
        path: PathBuf,
        password: Option<String>,
        reply: mpsc::Sender<Result<(DocHandle, DocumentMeta), EngineError>>,
    },
    Close {
        handle: DocHandle,
    },
    PageCount {
        handle: DocHandle,
        reply: mpsc::Sender<Result<usize, EngineError>>,
    },
    PageSize {
        handle: DocHandle,
        page: usize,
        reply: mpsc::Sender<Result<PageSize, EngineError>>,
    },
    Render {
        handle: DocHandle,
        req: RenderRequest,
        reply: mpsc::Sender<Result<RenderedPage, EngineError>>,
    },
    Outline {
        handle: DocHandle,
        reply: mpsc::Sender<Result<Vec<OutlineItem>, EngineError>>,
    },
    Links {
        handle: DocHandle,
        page: usize,
        reply: mpsc::Sender<Result<Vec<LinkInfo>, EngineError>>,
    },
    SearchPage {
        handle: DocHandle,
        page: usize,
        query: String,
        reply: mpsc::Sender<Result<Vec<SearchMatch>, EngineError>>,
    },
    ImageRegions {
        handle: DocHandle,
        page: usize,
        reply: mpsc::Sender<Result<Vec<PageBox>, EngineError>>,
    },
}

/// MuPDF-backed document engine serialized onto a dedicated worker thread.
/// Supports PDF, EPUB, XPS, CBZ, FB2 with generation-based cancellation and an LRU bitmap cache.
pub struct MuPdfEngine {
    tx: mpsc::Sender<WorkerCmd>,
    generations: Arc<Mutex<HashMap<DocHandle, u64>>>,
    cache: Arc<Mutex<PageCache>>,
}

impl Default for MuPdfEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MuPdfEngine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        let generations = Arc::new(Mutex::new(HashMap::<DocHandle, u64>::new()));
        let cache = Arc::new(Mutex::new(PageCache::new(DEFAULT_CACHE_BYTES)));
        let gen_worker = Arc::clone(&generations);
        let cache_worker = Arc::clone(&cache);

        thread::Builder::new()
            .name("sumatrust-mupdf-worker".into())
            .spawn(move || worker_loop(rx, gen_worker, cache_worker))
            .expect("failed to spawn MuPDF worker thread");

        Self {
            tx,
            generations,
            cache,
        }
    }
}

impl DocEngine for MuPdfEngine {
    fn open(
        &self,
        path: &Path,
        password: Option<&str>,
    ) -> Result<(DocHandle, DocumentMeta), EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::Open {
                path: path.to_path_buf(),
                password: password.map(|s| s.to_string()),
                reply: reply_tx,
            })
            .map_err(|_| EngineError::OpenFailed("worker thread stopped".into()))?;
        reply_rx
            .recv()
            .map_err(|_| EngineError::OpenFailed("worker thread disconnected".into()))?
    }

    fn close(&self, handle: DocHandle) {
        if let Ok(mut g) = self.generations.lock() {
            g.remove(&handle);
        }
        if let Ok(mut c) = self.cache.lock() {
            c.remove_doc(handle);
        }
        let _ = self.tx.send(WorkerCmd::Close { handle });
    }

    fn page_count(&self, handle: DocHandle) -> Result<usize, EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::PageCount {
                handle,
                reply: reply_tx,
            })
            .map_err(|_| EngineError::InvalidHandle)?;
        reply_rx.recv().map_err(|_| EngineError::InvalidHandle)?
    }

    fn page_size(&self, handle: DocHandle, page: usize) -> Result<PageSize, EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::PageSize {
                handle,
                page,
                reply: reply_tx,
            })
            .map_err(|_| EngineError::InvalidHandle)?;
        reply_rx.recv().map_err(|_| EngineError::InvalidHandle)?
    }

    fn set_generation(&self, handle: DocHandle, generation: u64) {
        if let Ok(mut g) = self.generations.lock() {
            g.insert(handle, generation);
        }
    }

    fn render_page(
        &self,
        handle: DocHandle,
        req: RenderRequest,
    ) -> Result<RenderedPage, EngineError> {
        let key = CacheKey::new(handle, req.page, req.scale, req.rotation, req.mode);
        if let Ok(mut c) = self.cache.lock() {
            if let Some(hit) = c.get(&key) {
                return Ok((*hit).clone());
            }
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::Render {
                handle,
                req,
                reply: reply_tx,
            })
            .map_err(|_| EngineError::RenderFailed("worker stopped".into()))?;
        reply_rx
            .recv()
            .map_err(|_| EngineError::RenderFailed("worker disconnected".into()))?
    }

    fn outline(&self, handle: DocHandle) -> Result<Vec<OutlineItem>, EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::Outline {
                handle,
                reply: reply_tx,
            })
            .map_err(|_| EngineError::InvalidHandle)?;
        reply_rx.recv().map_err(|_| EngineError::InvalidHandle)?
    }

    fn links(&self, handle: DocHandle, page: usize) -> Result<Vec<LinkInfo>, EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::Links {
                handle,
                page,
                reply: reply_tx,
            })
            .map_err(|_| EngineError::InvalidHandle)?;
        reply_rx.recv().map_err(|_| EngineError::InvalidHandle)?
    }

    fn search_page(
        &self,
        handle: DocHandle,
        page: usize,
        query: &str,
    ) -> Result<Vec<SearchMatch>, EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::SearchPage {
                handle,
                page,
                query: query.to_string(),
                reply: reply_tx,
            })
            .map_err(|_| EngineError::InvalidHandle)?;
        reply_rx.recv().map_err(|_| EngineError::InvalidHandle)?
    }

    fn image_regions(&self, handle: DocHandle, page: usize) -> Result<Vec<PageBox>, EngineError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(WorkerCmd::ImageRegions {
                handle,
                page,
                reply: reply_tx,
            })
            .map_err(|_| EngineError::InvalidHandle)?;
        reply_rx.recv().map_err(|_| EngineError::InvalidHandle)?
    }
    fn set_reflow_fonts(&self, settings: sumatrust_core::fonts::ReflowFontSettings) {
        crate::reflow_fonts::set_reflow_fonts(settings);
    }
}

fn worker_loop(
    rx: mpsc::Receiver<WorkerCmd>,
    generations: Arc<Mutex<HashMap<DocHandle, u64>>>,
    cache: Arc<Mutex<PageCache>>,
) {
    let next_id = AtomicU64::new(1);
    let mut docs: HashMap<DocHandle, OpenDoc> = HashMap::new();

    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCmd::Open {
                path,
                password,
                reply,
            } => {
                let res = open_mupdf(&path, password.as_deref()).map(|open_doc| {
                    let handle = DocHandle(next_id.fetch_add(1, Ordering::Relaxed));
                    let meta = open_doc.meta.clone();
                    docs.insert(handle, open_doc);
                    (handle, meta)
                });
                let _ = reply.send(res);
            }
            WorkerCmd::Close { handle } => {
                docs.remove(&handle);
            }
            WorkerCmd::PageCount { handle, reply } => {
                let res = docs
                    .get(&handle)
                    .map(|d| d.meta.page_count)
                    .ok_or(EngineError::InvalidHandle);
                let _ = reply.send(res);
            }
            WorkerCmd::PageSize {
                handle,
                page,
                reply,
            } => {
                let res = docs
                    .get(&handle)
                    .ok_or(EngineError::InvalidHandle)
                    .and_then(|d| {
                        d.meta
                            .page_sizes
                            .get(page)
                            .copied()
                            .ok_or(EngineError::PageOutOfBounds(page))
                    });
                let _ = reply.send(res);
            }
            WorkerCmd::Render { handle, req, reply } => {
                let is_stale = generations
                    .lock()
                    .ok()
                    .and_then(|g| g.get(&handle).copied())
                    .is_some_and(|current| req.generation < current);
                if is_stale {
                    let _ = reply.send(Err(EngineError::Cancelled));
                    continue;
                }
                let res = match docs.get(&handle) {
                    #[cfg(windows)]
                    Some(open) if open.metafile.is_some() => {
                        open.metafile.as_ref().expect("metafile").render(req)
                    }
                    Some(open) => render_mupdf(open, req),
                    None => Err(EngineError::InvalidHandle),
                };
                if let Ok(ref rendered) = res {
                    let key = CacheKey::new(handle, req.page, req.scale, req.rotation, req.mode);
                    if let Ok(mut c) = cache.lock() {
                        c.insert(key, Arc::new(rendered.clone()));
                    }
                }
                let _ = reply.send(res);
            }
            WorkerCmd::Outline { handle, reply } => {
                let res = match docs.get(&handle) {
                    Some(open) => match open.doc.as_ref() {
                        Some(doc) => Ok(extract_outline(doc, open.meta.page_count)),
                        None => Ok(Vec::new()),
                    },
                    None => Err(EngineError::InvalidHandle),
                };
                let _ = reply.send(res);
            }
            WorkerCmd::Links {
                handle,
                page,
                reply,
            } => {
                let res = match docs.get(&handle) {
                    Some(open) => extract_links(open, page),
                    None => Err(EngineError::InvalidHandle),
                };
                let _ = reply.send(res);
            }
            WorkerCmd::SearchPage {
                handle,
                page,
                query,
                reply,
            } => {
                let res = match docs.get(&handle) {
                    Some(open) => search_mupdf_page(open, page, &query),
                    None => Err(EngineError::InvalidHandle),
                };
                let _ = reply.send(res);
            }
            WorkerCmd::ImageRegions {
                handle,
                page,
                reply,
            } => {
                let res = match docs.get(&handle) {
                    Some(open) => extract_image_regions(open, page),
                    None => Err(EngineError::InvalidHandle),
                };
                let _ = reply.send(res);
            }
        }
    }
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn open_mupdf(path: &Path, password: Option<&str>) -> Result<OpenDoc, EngineError> {
    crate::reflow_fonts::apply_user_css();
    if !path.exists() {
        return Err(EngineError::OpenFailed(format!("file not found: {}", path.display())));
    }
    let mut ext = extension_of(path);
    if ext == "zip" && sumatrust_core::formats::is_fb2_zip_name(path) {
        ext = "fb2z".to_string();
    }
    // Compound suffixes .txt.gz / .txt.bz2 / .txt.xz / .txt.zst (plain archives are not documents).
    if sumatrust_core::formats::is_compressed_txt_name(path).is_some() {
        ext = "compressed-txt".to_string();
    }
    #[cfg(windows)]
    if matches!(ext.as_str(), "wmf" | "emf") {
        let bytes = std::fs::read(path).map_err(|e| EngineError::OpenFailed(format!("cannot read metafile: {e}")))?;
        let mf = crate::formats::metafile::MetafileDoc::open(bytes).map_err(EngineError::OpenFailed)?;
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Document")
            .to_string();
        let size = mf.size;
        return Ok(OpenDoc {
            doc: None,
            metafile: Some(mf),
            _staging: None,
            _sidecar: None,
            _markdown: None,
            meta: DocumentMeta {
                path: path.to_path_buf(),
                title,
                page_count: 1,
                page_sizes: vec![size],
                is_reflowable: false,
            },
        });
    }
    let mut sidecar: Option<crate::formats::html_fix::SidecarFile> = None;
    let mut markdown_staging: Option<crate::formats::markdown::MarkdownStaging> = None;
    let fail = |e: String| EngineError::OpenFailed(e);

    let (mut doc, staging, layout_em): (Document, Option<crate::formats::StagingDir>, f32) = match ext.as_str() {
        "txt" => {
            let bytes = std::fs::read(path).map_err(|e| fail(format!("cannot read text file: {e}")))?;
            let (dir, html) = crate::formats::txt::stage_txt(&bytes).map_err(fail)?;
            crate::formats::html_fix::preprocess_file_in_place(&html);
            let doc = open_staged_path(&html)?;
            (doc, Some(dir), 10.5)
        }
        "compressed-txt" => {
            let (dir, html) = crate::formats::txt::stage_compressed_txt(path).map_err(fail)?;
            crate::formats::html_fix::preprocess_file_in_place(&html);
            let doc = open_staged_path(&html)?;
            (doc, Some(dir), 10.5)
        }
        "md" | "markdown" | "mkd" => {
            let (staged_md, html) = crate::formats::markdown::stage_markdown(path).map_err(fail)?;
            markdown_staging = Some(staged_md);
            let doc = open_staged_path(&html)?;
            (doc, None, REFLOW_EM)
        }
        "mht" | "mhtm" | "mhtml" => {
            let bytes = std::fs::read(path).map_err(|e| fail(format!("cannot read MHTML file: {e}")))?;
            let (dir, html) = crate::formats::mhtml::stage_mhtml(&bytes).map_err(fail)?;
            crate::formats::html_fix::preprocess_file_in_place(&html);
            let doc = open_staged_path(&html)?;
            (doc, Some(dir), REFLOW_EM)
        }
        "chm" => {
            let (dir, epub, fallback) = crate::formats::chm::stage_chm(path).map_err(fail)?;
            let doc = match open_staged(&epub, "epub") {
                Ok(d) if d.page_count().map(|c| c > 0).unwrap_or(false) => d,
                _ => open_staged_path(&fallback)?,
            };
            (doc, Some(dir), REFLOW_EM)
        }
        "mobi" | "prc" | "azw" => {
            let (dir, epub) = crate::formats::mobi::stage_mobi(path).map_err(fail)?;
            let doc = open_staged(&epub, "epub")?;
            (doc, Some(dir), REFLOW_EM)
        }
        "fb2z" => {
            let (dir, fb2) = crate::formats::fb2z::stage_fb2z(path).map_err(fail)?;
            let doc = open_staged_path(&fb2)?;
            (doc, Some(dir), REFLOW_EM)
        }
        "azw3" => {
            let (dir, epub) = crate::formats::azw3::stage_azw3(path).map_err(fail)?;
            let doc = open_staged(&epub, "epub")?;
            (doc, Some(dir), REFLOW_EM)
        }
        "cbr" => {
            let (dir, cbz) = crate::formats::cbr::stage_cbr(path).map_err(fail)?;
            let doc = open_staged(&cbz, "cbz")?;
            (doc, Some(dir), REFLOW_EM)
        }
        "svg" | "svgz" => {
            let (dir, staged) = crate::formats::svg::stage_svg(path).map_err(fail)?;
            let doc = open_staged_path(&staged)?;
            (doc, Some(dir), REFLOW_EM)
        }
        "oxps" => {
            let path_str = path.to_str().ok_or_else(|| fail("non-UTF-8 path".into()))?;
            let doc = match Document::open(path_str) {
                Ok(d) => d,
                Err(_) => {
                    let bytes = std::fs::read(path).map_err(|e| fail(e.to_string()))?;
                    Document::from_bytes(&bytes, "xps").map_err(|e| fail(e.to_string()))?
                }
            };
            (doc, None, REFLOW_EM)
        }
        "html" | "htm" | "xhtml" => {
            let bytes = std::fs::read(path).map_err(|e| fail(format!("cannot read HTML file: {e}")))?;
            let text = crate::formats::decode_text(&bytes);
            match crate::formats::html_fix::preprocess_html_with_base(&text, path.parent()) {
                Some(fixed) => {
                    match crate::formats::html_fix::SidecarFile::create_next_to(path, fixed.as_bytes()) {
                        Ok(side) => {
                            let doc = open_staged_path(side.path())?;
                            sidecar = Some(side);
                            (doc, None, REFLOW_EM)
                        }
                        Err(_) => {
                            // Original folder is not writable: stage elsewhere and point relative URLs at it.
                            let dir = crate::formats::StagingDir::create().map_err(|e| fail(e.to_string()))?;
                            let fixed = crate::formats::html_fix::absolutize_relative_urls(&fixed, path.parent());
                            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("document.html");
                            let staged = dir.write(name, fixed.as_bytes()).map_err(|e| fail(e.to_string()))?;
                            let doc = open_staged_path(&staged)?;
                            (doc, Some(dir), REFLOW_EM)
                        }
                    }
                }
                None => {
                    let path_str = path.to_str().ok_or_else(|| fail("non-UTF-8 path".into()))?;
                    let doc = Document::open(path_str).map_err(|e| fail(e.to_string()))?;
                    (doc, None, REFLOW_EM)
                }
            }
        }
        "epub" => {
            if let Some((dir, staged)) = crate::formats::html_fix::stage_epub_if_needed(path) {
                let doc = open_staged(&staged, "epub")?;
                (doc, Some(dir), REFLOW_EM)
            } else {
                let path_str = path.to_str().ok_or_else(|| fail("non-UTF-8 path".into()))?;
                let doc = Document::open(path_str).map_err(|e| fail(e.to_string()))?;
                (doc, None, REFLOW_EM)
            }
        }
        _ => {
            let path_str = path.to_str().ok_or_else(|| fail("non-UTF-8 path".into()))?;
            let doc = Document::open(path_str).map_err(|e| fail(e.to_string()))?;
            (doc, None, REFLOW_EM)
        }
    };

    if doc
        .needs_password()
        .map_err(|e| EngineError::OpenFailed(e.to_string()))?
    {
        match password {
            None => return Err(EngineError::NeedsPassword),
            Some(pw) => {
                let ok = doc
                    .authenticate(pw)
                    .map_err(|e| EngineError::OpenFailed(e.to_string()))?;
                if !ok {
                    return Err(EngineError::WrongPassword);
                }
            }
        }
    }

    let is_reflowable = doc.is_reflowable().unwrap_or(false);
    if is_reflowable {
        let _ = doc.layout(REFLOW_WIDTH, REFLOW_HEIGHT, layout_em);
    }

    let raw_count = doc
        .page_count()
        .map_err(|e| EngineError::OpenFailed(e.to_string()))?;
    let page_count = usize::try_from(raw_count)
        .map_err(|_| EngineError::OpenFailed("negative page count".into()))?;

    let mut page_sizes = Vec::with_capacity(page_count);
    for i in 0..page_count {
        let sz = doc
            .load_page(i as i32)
            .and_then(|p| p.bounds())
            .map(|r| PageSize::new((r.x1 - r.x0).max(1.0) as f64, (r.y1 - r.y0).max(1.0) as f64))
            .unwrap_or(PageSize::new(612.0, 792.0));
        page_sizes.push(sz);
    }

    let title = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Document")
        .to_string();

    Ok(OpenDoc {
        doc: Some(doc),
        #[cfg(windows)]
        metafile: None,
        _staging: staging,
        _sidecar: sidecar,
        _markdown: markdown_staging,
        meta: DocumentMeta {
            path: path.to_path_buf(),
            title,
            page_count,
            page_sizes,
            is_reflowable,
        },
    })
}

fn open_staged(path: &Path, magic: &str) -> Result<Document, EngineError> {
    let bytes = std::fs::read(path)
        .map_err(|e| EngineError::OpenFailed(format!("cannot read staged document: {e}")))?;
    Document::from_bytes(&bytes, magic).map_err(|e| EngineError::OpenFailed(e.to_string()))
}

/// Opens a staged HTML file by path so MuPDF resolves relative image/CSS references.
fn open_staged_path(path: &Path) -> Result<Document, EngineError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| EngineError::OpenFailed("non-UTF-8 staging path".into()))?;
    Document::open(path_str).map_err(|e| EngineError::OpenFailed(e.to_string()))
}

fn render_mupdf(open: &OpenDoc, req: RenderRequest) -> Result<RenderedPage, EngineError> {
    if req.page >= open.meta.page_count {
        return Err(EngineError::PageOutOfBounds(req.page));
    }
    let page = open
        .doc
        .as_ref()
        .ok_or(EngineError::InvalidHandle)?
        .load_page(req.page as i32)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    let bounds = page
        .bounds()
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;

    let scale = req.scale.clamp(0.1, 8.0) as f32;
    let mut ctm = Matrix::new_scale(scale, scale);
    ctm.concat(Matrix::new_rotate(f32::from(req.rotation.degrees())));
    let placed = bounds.transform(&ctm);
    ctm.concat(Matrix::new_translate(-placed.x0, -placed.y0));
    let area = Rect::new(0.0, 0.0, placed.x1 - placed.x0, placed.y1 - placed.y0).round();

    let (w, h) = (area.width(), area.height());
    if w <= 0 || h <= 0 {
        return Err(EngineError::RenderFailed("empty page area".into()));
    }
    let (wu, hu) = (w as u32, h as u32);
    if wu > MAX_RENDER_SIDE || hu > MAX_RENDER_SIDE {
        return Err(EngineError::RenderFailed(format!(
            "render size {wu}x{hu} exceeds limit {MAX_RENDER_SIDE}"
        )));
    }

    let mut pixmap = Pixmap::new(&Colorspace::device_rgb(), area.x0, area.y0, w, h, false)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    pixmap
        .clear_with(255)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    {
        let device =
            Device::from_pixmap(&pixmap).map_err(|e| EngineError::RenderFailed(e.to_string()))?;
        page.run(&device, &ctm)
            .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    }

    let stride_in = pixmap.stride() as usize;
    let row_bytes = wu as usize * 3;
    let samples = pixmap.samples();
    let mut bgra = Vec::with_capacity(wu as usize * hu as usize * 4);
    for row in 0..hu as usize {
        let line = &samples[row * stride_in..row * stride_in + row_bytes];
        for rgb in line.chunks_exact(3) {
            bgra.extend_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
        }
    }

    let image_boxes = if req.mode == RenderMode::Dark {
        extract_image_regions(open, req.page).unwrap_or_default()
    } else {
        Vec::new()
    };

    let stride_out = wu as usize * 4;
    let final_bgra = if req.mode == RenderMode::Original {
        bgra
    } else {
        let page_size = open
            .meta
            .page_sizes
            .get(req.page)
            .copied()
            .unwrap_or(PageSize::new(612.0, 792.0));
        apply_render_mode_bgra(
            &bgra,
            wu,
            hu,
            stride_out,
            req.mode,
            &image_boxes,
            page_size,
            req.scale,
            req.rotation,
        )
    };

    Ok(RenderedPage {
        width: wu,
        height: hu,
        stride: stride_out,
        bgra: final_bgra,
        image_boxes,
    })
}

fn extract_outline(doc: &Document, page_count: usize) -> Vec<OutlineItem> {
    let Ok(items) = doc.outlines() else {
        return Vec::new();
    };
    convert_outlines(items, page_count)
}

fn convert_outlines(items: Vec<Outline>, page_count: usize) -> Vec<OutlineItem> {
    items
        .into_iter()
        .map(|item| {
            let page = item
                .dest
                .map(|d| d.loc.page_number as usize)
                .filter(|&p| p < page_count);
            OutlineItem {
                title: item.title,
                page,
                children: convert_outlines(item.down, page_count),
            }
        })
        .collect()
}

fn extract_links(open: &OpenDoc, page_idx: usize) -> Result<Vec<LinkInfo>, EngineError> {
    if page_idx >= open.meta.page_count {
        return Err(EngineError::PageOutOfBounds(page_idx));
    }
    if open.doc.is_none() {
        return Ok(Vec::new());
    }
    let page = open
        .doc
        .as_ref()
        .ok_or(EngineError::InvalidHandle)?
        .load_page(page_idx as i32)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    let links = page
        .links()
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    let mut out = Vec::new();
    for lk in links {
        let target = match lk.dest {
            Some(d) if (d.loc.page_number as usize) < open.meta.page_count => {
                LinkTarget::InternalPage(d.loc.page_number as usize)
            }
            Some(_) => continue,
            None if !lk.uri.is_empty() && !lk.uri.starts_with('#') => {
                LinkTarget::ExternalUri(lk.uri)
            }
            None => continue,
        };
        let r = lk.bounds;
        out.push(LinkInfo {
            bounds: PageBox::new(r.x0 as f64, r.y0 as f64, r.x1 as f64, r.y1 as f64),
            target,
        });
    }
    Ok(out)
}

fn search_mupdf_page(
    open: &OpenDoc,
    page_idx: usize,
    query: &str,
) -> Result<Vec<SearchMatch>, EngineError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    if page_idx >= open.meta.page_count {
        return Err(EngineError::PageOutOfBounds(page_idx));
    }
    if open.doc.is_none() {
        return Ok(Vec::new());
    }
    let page = open
        .doc
        .as_ref()
        .ok_or(EngineError::InvalidHandle)?
        .load_page(page_idx as i32)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    let quads = page
        .search(query, 512)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    Ok(quads
        .iter()
        .map(|q| SearchMatch {
            page: page_idx,
            bounds: quad_to_box(q),
        })
        .collect())
}

fn quad_to_box(q: &Quad) -> PageBox {
    let xs = [q.ul.x, q.ur.x, q.ll.x, q.lr.x];
    let ys = [q.ul.y, q.ur.y, q.ll.y, q.lr.y];
    let x0 = xs.into_iter().fold(f32::INFINITY, f32::min) as f64;
    let x1 = xs.into_iter().fold(f32::NEG_INFINITY, f32::max) as f64;
    let y0 = ys.into_iter().fold(f32::INFINITY, f32::min) as f64;
    let y1 = ys.into_iter().fold(f32::NEG_INFINITY, f32::max) as f64;
    PageBox::new(x0, y0, x1, y1)
}

fn extract_image_regions(open: &OpenDoc, page_idx: usize) -> Result<Vec<PageBox>, EngineError> {
    if page_idx >= open.meta.page_count {
        return Err(EngineError::PageOutOfBounds(page_idx));
    }
    if open.doc.is_none() {
        return Ok(Vec::new());
    }
    let page = open
        .doc
        .as_ref()
        .ok_or(EngineError::InvalidHandle)?
        .load_page(page_idx as i32)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    let stext = page
        .to_text_page(TextPageFlags::PRESERVE_IMAGES)
        .map_err(|e| EngineError::RenderFailed(e.to_string()))?;
    let mut boxes = Vec::new();
    for block in stext.blocks() {
        if block.r#type() == TextBlockType::Image {
            let r = block.bounds();
            boxes.push(PageBox::new(
                r.x0 as f64,
                r.y0 as f64,
                r.x1 as f64,
                r.y1 as f64,
            ));
        }
    }
    Ok(boxes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumatrust_core::model::Rotation;

    #[test]
    fn opens_renders_and_searches_sample_pdf_if_present() {
        let sample = Path::new(
            r"tests/assets/sample.pdf",
        );
        if !sample.exists() {
            return;
        }
        let engine = MuPdfEngine::new();
        let (handle, meta) = engine.open(sample, None).expect("open sample.pdf");
        assert!(meta.page_count >= 1);
        let page = engine
            .render_page(
                handle,
                RenderRequest {
                    page: 0,
                    scale: 1.0,
                    rotation: Rotation::Deg0,
                    mode: RenderMode::Original,
                    generation: 1,
                },
            )
            .expect("render page 0");
        assert!(page.width > 0 && page.height > 0);
        assert_eq!(page.bgra.len(), page.width as usize * page.height as usize * 4);
        engine.close(handle);
    }

    #[test]
    fn detects_encrypted_pdf_password() {
        let enc = Path::new(
            r"tests/assets/encrypted.pdf",
        );
        if !enc.exists() {
            return;
        }
        let engine = MuPdfEngine::new();
        assert!(matches!(engine.open(enc, None), Err(EngineError::NeedsPassword)));
        assert!(matches!(
            engine.open(enc, Some("wrong")),
            Err(EngineError::WrongPassword)
        ));
        let (handle, meta) = engine.open(enc, Some("test")).expect("unlock with 'test'");
        assert!(meta.page_count >= 1);
        engine.close(handle);
    }

    // ---- New formats: HTML, TXT, MHTML, CHM, OXPS ----
    static STAGING_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn temp_file(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sumatrust-fmt-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    fn render_ok(engine: &MuPdfEngine, handle: DocHandle, page: usize) -> RenderedPage {
        let p = engine
            .render_page(
                handle,
                RenderRequest {
                    page,
                    scale: 1.5,
                    rotation: Rotation::Deg0,
                    mode: RenderMode::Original,
                    generation: 1,
                },
            )
            .expect("render page");
        assert!(p.width > 0 && p.height > 0);
        assert_eq!(p.bgra.len(), p.width as usize * p.height as usize * 4);
        p
    }

    fn search_all(engine: &MuPdfEngine, handle: DocHandle, pages: usize, query: &str) -> usize {
        (0..pages)
            .map(|i| engine.search_page(handle, i, query).map(|m| m.len()).unwrap_or(0))
            .sum()
    }

    fn staging_root() -> PathBuf {
        std::env::temp_dir().join("SumatRustPDF").join("staging")
    }

    #[test]
    fn opens_renders_and_searches_html_documents() {
        let html = r#"<!DOCTYPE html><html><head><meta charset="utf-8"><title>T</title>
<style>body { margin: 1em; } h1 { color: #204080; }</style></head>
<body><h1>SumatRust HTML Heading</h1><p>A paragraph with <b>bold</b> text and a unique token htmlneedle.</p>
<p dir="rtl">سلام دنیا</p></body></html>"#;
        let engine = MuPdfEngine::new();
        for name in ["page.html", "page.htm", "page.xhtml"] {
            let path = temp_file(name, html.as_bytes());
            let (handle, meta) = engine.open(&path, None).unwrap_or_else(|e| panic!("open {name}: {e}"));
            assert!(meta.page_count >= 1);
            assert!(meta.is_reflowable, "{name} should be reflowable");
            let size = engine.page_size(handle, 0).unwrap();
            assert!((size.width - 595.0).abs() < 1.0, "A4 width, got {}", size.width);
            render_ok(&engine, handle, 0);
            assert!(search_all(&engine, handle, meta.page_count, "htmlneedle") >= 1, "{name}");
            assert_eq!(meta.path, path);
            engine.close(handle);
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn opens_renders_and_searches_text_with_unicode_and_entities() {
        let _guard = super::tests::STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let text = "Plain text line\r\nSecond line with <tags> & \"quotes\" and a<b.\r\nمتن فارسی برای جستجو\r\nneedle txtneedle\r\n";
        let path = temp_file("notes.txt", text.as_bytes());
        let engine = MuPdfEngine::new();
        let (handle, meta) = engine.open(&path, None).expect("open txt");
        assert!(meta.page_count >= 1);
        render_ok(&engine, handle, 0);
        assert!(search_all(&engine, handle, meta.page_count, "txtneedle") >= 1);
        assert!(search_all(&engine, handle, meta.page_count, "فارسی") >= 1, "Persian text searchable");
        assert!(search_all(&engine, handle, meta.page_count, "<tags>") >= 1, "escaped angle brackets rendered literally");
        assert!(search_all(&engine, handle, meta.page_count, "a<b") >= 1);
        assert_eq!(meta.title, "notes.txt");
        engine.close(handle);

        // UTF-16 LE with BOM.
        let mut utf16 = vec![0xFF, 0xFE];
        for u in "UTF16 content utf16needle".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        let path16 = temp_file("utf16.txt", &utf16);
        let (handle, meta) = engine.open(&path16, None).expect("open utf-16 txt");
        assert!(search_all(&engine, handle, meta.page_count, "utf16needle") >= 1);
        engine.close(handle);
    }

    #[test]
    fn staging_directory_is_cleaned_up_when_text_document_is_closed() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_file("cleanup.txt", b"cleanup test");
        let engine = MuPdfEngine::new();
        let before = count_staging();
        let (handle, _) = engine.open(&path, None).expect("open txt");
        // Allow the worker to finish opening.
        let _ = engine.page_count(handle);
        assert!(count_staging() > before, "staging dir created");
        engine.close(handle);
        let mut ok = false;
        for _ in 0..50 {
            if count_staging() <= before {
                ok = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(ok, "staging dir removed after close");
    }

    fn count_staging() -> usize {
        std::fs::read_dir(staging_root())
            .map(|d| d.filter_map(|e| e.ok()).count())
            .unwrap_or(0)
    }

    // 1x1 red PNG
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
        0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
        0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
        0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn base64(data: &[u8]) -> String {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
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

    fn sample_mhtml() -> Vec<u8> {
        let html = r#"<html><head><meta charset="utf-8"><link rel="stylesheet" href="http://example.com/site/style.css"></head><body><h1>Saved Web Page</h1><p>MHTML body text mhtmlneedle.</p><img src="cid:logo123@sumatrust"><img src="http://example.com/site/pic.png"></body></html>"#;
        let mut s = String::new();
        s.push_str("From: <Saved by Blink>\r\n");
        s.push_str("Snapshot-Content-Location: http://example.com/site/index.html\r\n");
        s.push_str("Subject: Saved page\r\nMIME-Version: 1.0\r\n");
        s.push_str("Content-Type: multipart/related;\r\n\ttype=\"text/html\";\r\n\tboundary=\"----MultipartBoundary--abc----\"\r\n\r\n");
        s.push_str("------MultipartBoundary--abc----\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: quoted-printable\r\nContent-Location: http://example.com/site/index.html\r\n\r\n");
        s.push_str(html);
        s.push_str("\r\n\r\n------MultipartBoundary--abc----\r\nContent-Type: text/css\r\nContent-Transfer-Encoding: quoted-printable\r\nContent-Location: http://example.com/site/style.css\r\n\r\nbody { font-family: serif; } h1 { color: green; }\r\n");
        s.push_str("\r\n------MultipartBoundary--abc----\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\nContent-Location: http://example.com/site/pic.png\r\nContent-ID: <logo123@sumatrust>\r\n\r\n");
        s.push_str(&base64(PNG_1X1));
        s.push_str("\r\n\r\n------MultipartBoundary--abc------\r\n");
        s.into_bytes()
    }

    #[test]
    fn mhtml_converter_extracts_and_rewrites_resources() {
        let _guard = super::tests::STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (dir, index) = crate::formats::mhtml::stage_mhtml(&sample_mhtml()).expect("stage mhtml");
        let html = std::fs::read_to_string(&index).unwrap();
        assert!(html.contains("mhtmlneedle"));
        assert!(html.contains("<style>"), "stylesheet inlined: {html}");
        assert!(html.contains("src=\"data:image/png;base64,"), "{html}");
        assert!(!html.contains("cid:logo123"), "{html}");
        assert_eq!(std::fs::read(dir.path().join("res/pic.png")).unwrap(), PNG_1X1);
        assert!(dir.path().join("res/style.css").exists());
    }

    #[test]
    fn opens_renders_and_searches_mhtml_archives() {
        let _guard = super::tests::STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let engine = MuPdfEngine::new();
        for name in ["saved.mhtml", "saved.mhtm", "saved.mht"] {
            let path = temp_file(name, &sample_mhtml());
            let (handle, meta) = engine.open(&path, None).unwrap_or_else(|e| panic!("open {name}: {e}"));
            assert!(meta.page_count >= 1);
            render_ok(&engine, handle, 0);
            assert!(search_all(&engine, handle, meta.page_count, "mhtmlneedle") >= 1, "{name}");
            let mut reddish = 0usize;
            for i in 0..meta.page_count {
                let p = render_ok(&engine, handle, i);
                reddish += p
                    .bgra
                    .chunks_exact(4)
                    .filter(|px| px[2] > 200 && px[1] < 60 && px[0] < 60)
                    .count();
            }
            assert!(reddish >= 1, "{name}: embedded red image rendered ({reddish} red pixels)");
            engine.close(handle);
        }
    }

    fn encint(mut v: u64) -> Vec<u8> {
        let mut tmp = vec![(v & 0x7f) as u8];
        v >>= 7;
        while v > 0 {
            tmp.push(((v & 0x7f) as u8) | 0x80);
            v >>= 7;
        }
        tmp.reverse();
        tmp
    }

    /// Builds a minimal uncompressed CHM (ITSF v3 + ITSP + one PMGL block).
    fn build_chm(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let block_len = 4096usize;
        let itsf_len = 0x60usize;
        let header_section_len = 8usize;
        let dir_offset = itsf_len + header_section_len;
        let dir_len = 0x54 + block_len;
        let data_offset = dir_offset + dir_len;

        let mut content = Vec::new();
        let mut entries: Vec<(String, u64, u64)> = Vec::new();
        for (name, data) in files {
            entries.push((name.to_string(), content.len() as u64, data.len() as u64));
            content.extend_from_slice(data);
        }

        let mut pmgl = vec![0u8; block_len];
        pmgl[..4].copy_from_slice(b"PMGL");
        let mut pos = 0x14;
        for (name, start, len) in &entries {
            let mut e = encint(name.len() as u64);
            e.extend_from_slice(name.as_bytes());
            e.extend(encint(0));
            e.extend(encint(*start));
            e.extend(encint(*len));
            pmgl[pos..pos + e.len()].copy_from_slice(&e);
            pos += e.len();
        }
        let free = (block_len - pos) as u32;
        pmgl[4..8].copy_from_slice(&free.to_le_bytes());
        pmgl[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        pmgl[12..16].copy_from_slice(&(-1i32).to_le_bytes());
        pmgl[16..20].copy_from_slice(&(-1i32).to_le_bytes());

        let mut itsp = vec![0u8; 0x54];
        itsp[..4].copy_from_slice(b"ITSP");
        itsp[4..8].copy_from_slice(&1u32.to_le_bytes());
        itsp[8..12].copy_from_slice(&0x54u32.to_le_bytes());
        itsp[0x10..0x14].copy_from_slice(&(block_len as u32).to_le_bytes());
        itsp[0x18..0x1c].copy_from_slice(&1u32.to_le_bytes());
        itsp[0x1c..0x20].copy_from_slice(&(-1i32).to_le_bytes());
        itsp[0x20..0x24].copy_from_slice(&0i32.to_le_bytes());
        itsp[0x24..0x28].copy_from_slice(&(-1i32).to_le_bytes());
        itsp[0x28..0x2c].copy_from_slice(&1u32.to_le_bytes());

        let mut itsf = vec![0u8; itsf_len];
        itsf[..4].copy_from_slice(b"ITSF");
        itsf[4..8].copy_from_slice(&3u32.to_le_bytes());
        itsf[8..12].copy_from_slice(&(itsf_len as u32).to_le_bytes());
        itsf[12..16].copy_from_slice(&1u32.to_le_bytes());
        itsf[0x18..0x28].copy_from_slice(&[
            0x10, 0xFD, 0x01, 0x7C, 0xAA, 0x7B, 0xD0, 0x11, 0x9E, 0x0C, 0x00, 0xA0, 0xC9, 0x22, 0xE6,
            0xEC,
        ]);
        itsf[0x28..0x38].copy_from_slice(&[
            0x11, 0xFD, 0x01, 0x7C, 0xAA, 0x7B, 0xD0, 0x11, 0x9E, 0x0C, 0x00, 0xA0, 0xC9, 0x22, 0xE6,
            0xEC,
        ]);
        itsf[0x38..0x40].copy_from_slice(&(header_section_len as u64).to_le_bytes());
        itsf[0x40..0x48].copy_from_slice(&0u64.to_le_bytes());
        itsf[0x48..0x50].copy_from_slice(&(dir_offset as u64).to_le_bytes());
        itsf[0x50..0x58].copy_from_slice(&(dir_len as u64).to_le_bytes());
        itsf[0x58..0x60].copy_from_slice(&(data_offset as u64).to_le_bytes());

        let mut out = itsf;
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(&itsp);
        out.extend_from_slice(&pmgl);
        out.extend_from_slice(&content);
        out
    }

    fn sample_chm() -> Vec<u8> {
        let hhc = r#"<!DOCTYPE HTML PUBLIC "-//IETF//DTD HTML//EN"><HTML><BODY><UL>
<LI> <OBJECT type="text/sitemap"><param name="Name" value="Welcome"><param name="Local" value="intro.htm"></OBJECT>
<UL><LI> <OBJECT type="text/sitemap"><param name="Name" value="Chapter One"><param name="Local" value="ch1.htm"></OBJECT>
<LI> <OBJECT type="text/sitemap"><param name="Name" value="Chapter Two"><param name="Local" value="sub/ch2.htm"></OBJECT></UL>
<LI> <OBJECT type="text/sitemap"><param name="Name" value="Appendix"><param name="Local" value="appendix.htm"></OBJECT>
</UL></BODY></HTML>"#;
        let page = |title: &str, body: &str, link: &str| {
            format!("<html><head><title>{title}</title></head><body><h1>{title}</h1><p>{body}</p><p><a href=\"{link}\">next</a></p><p><img src=\"pic.png\"></p></body></html>").into_bytes()
        };
        let mut system = vec![0u8; 4];
        system[0..4].copy_from_slice(&3u32.to_le_bytes());
        system.extend_from_slice(&2u16.to_le_bytes());
        system.extend_from_slice(&10u16.to_le_bytes());
        system.extend_from_slice(b"intro.htm\0");

        build_chm(&[
            ("/#SYSTEM", system),
            ("/help.hhc", hhc.as_bytes().to_vec()),
            ("/intro.htm", page("Welcome", "Welcome to the help file chmwelcomeneedle.", "ch1.htm")),
            ("/ch1.htm", page("Chapter One", "First chapter chmoneneedle.", "sub/ch2.htm")),
            ("/sub/ch2.htm", {
                let mut v = b"<html><head><title>Two</title><meta http-equiv=\"Content-Type\" content=\"text/html; charset=windows-1256\"></head><body><h1>Chapter Two</h1><p>chmtwoneedle ".to_vec();
                v.extend_from_slice(&[0xD3, 0xE1, 0xC7, 0xE3]); // سلام in Windows-1256
                v.extend_from_slice(b"</p></body></html>");
                v
            }),
            ("/appendix.htm", page("Appendix", "Appendix text chmappendixneedle.", "intro.htm")),
            ("/pic.png", PNG_1X1.to_vec()),
            ("/../../escape.txt", b"nope".to_vec()),
        ])
    }

    #[test]
    fn generated_chm_is_readable_by_libchm() {
        let path = temp_file("probe.chm", &sample_chm());
        let mut f = libchm::ChmFile::open(&path).expect("libchm opens generated CHM");
        let entries = f.entries(libchm::EntrySel::NORMAL | libchm::EntrySel::FILES).unwrap();
        assert!(entries.iter().any(|e| e.path.eq_ignore_ascii_case("/intro.htm")));
        assert!(f.read_path("/help.hhc").unwrap().starts_with(b"<!DOCTYPE"));
    }

    #[test]
    fn chm_is_packaged_as_epub_with_hhc_spine_and_toc() {
        let _guard = super::tests::STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_file("packaged.chm", &sample_chm());
        let (dir, epub, _fallback) = crate::formats::chm::stage_chm(&path).expect("stage chm");
        let file = std::fs::File::open(&epub).unwrap();
        let mut zip = zip::ZipArchive::new(file).expect("valid zip");
        let names: Vec<String> = (0..zip.len()).map(|i| zip.by_index(i).unwrap().name().to_string()).collect();
        assert_eq!(names[0], "mimetype");
        assert_eq!(zip.by_index(0).unwrap().compression(), zip::CompressionMethod::Stored);
        for n in ["META-INF/container.xml", "OEBPS/content.opf", "OEBPS/toc.ncx", "OEBPS/intro.htm", "OEBPS/sub/ch2.htm", "OEBPS/pic.png"] {
            assert!(names.iter().any(|x| x == n), "missing {n} in {names:?}");
        }
        assert!(!names.iter().any(|n| n.contains("escape")), "path traversal entry skipped");
        let mut opf = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("OEBPS/content.opf").unwrap(), &mut opf).unwrap();
        let spine = &opf[opf.find("<spine").unwrap()..];
        let id_of = |href: &str| {
            let p = opf.find(&format!("href=\"{href}\"")).unwrap();
            let s = opf[..p].rfind("id=\"").unwrap() + 4;
            opf[s..opf[s..].find('"').unwrap() + s].to_string()
        };
        let order: Vec<usize> = ["intro.htm", "ch1.htm", "sub/ch2.htm", "appendix.htm"]
            .iter()
            .map(|h| spine.find(&format!("idref=\"{}\"", id_of(h))).unwrap())
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "spine follows .hhc order: {order:?}");
        let mut ncx = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("OEBPS/toc.ncx").unwrap(), &mut ncx).unwrap();
        assert!(ncx.contains("<text>Chapter One</text>"));
        let welcome_open = ncx.find("<text>Welcome</text>").unwrap();
        let ch1 = ncx.find("<text>Chapter One</text>").unwrap();
        assert!(welcome_open < ch1);
        let mut ch2 = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("OEBPS/sub/ch2.htm").unwrap(), &mut ch2).unwrap();
        assert!(ch2.contains("سلام"), "Windows-1256 content converted to UTF-8");
        assert!(ch2.contains("charset=utf-8"));
        drop(dir);
        assert!(!epub.exists(), "staging removed on drop");
    }

    #[test]
    fn opens_renders_searches_chm_with_toc() {
        let _guard = super::tests::STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_file("help.chm", &sample_chm());
        let engine = MuPdfEngine::new();
        let (handle, meta) = engine.open(&path, None).expect("open chm");
        assert!(meta.page_count >= 1);
        assert_eq!(meta.title, "help.chm");
        render_ok(&engine, handle, 0);
        for needle in ["chmwelcomeneedle", "chmoneneedle", "chmtwoneedle", "chmappendixneedle"] {
            assert!(search_all(&engine, handle, meta.page_count, needle) >= 1, "{needle}");
        }
        let outline = engine.outline(handle).expect("outline");
        let mut titles = Vec::new();
        fn walk(items: &[OutlineItem], out: &mut Vec<String>) {
            for i in items {
                out.push(i.title.clone());
                walk(&i.children, out);
            }
        }
        walk(&outline, &mut titles);
        assert!(titles.iter().any(|t| t.contains("Chapter Two")), "TOC from .hhc: {titles:?}");
        let welcome = outline.iter().find(|i| i.title.contains("Welcome"));
        if let Some(w) = welcome {
            assert!(w.children.iter().any(|c| c.title.contains("Chapter One")), "hierarchical TOC");
        }
        engine.close(handle);
    }

    #[test]
    fn engine_supports_every_registered_extension() {
        use sumatrust_core::formats::SUPPORTED_EXTENSIONS;
        assert_eq!(SUPPORTED_EXTENSIONS.len(), 27);
        for ext in ["html", "htm", "xhtml", "mht", "mhtm", "mhtml", "chm", "txt", "oxps", "xps", "pdf", "epub", "cbz", "fb2", "mobi", "prc", "azw", "cbr", "svg", "svgz", "wmf", "emf", "md", "markdown", "mkd", "fb2z", "azw3"] {
            assert!(SUPPORTED_EXTENSIONS.contains(&ext), "{ext}");
        }
    }

    #[test]
    fn opens_renders_and_searches_compressed_txt_files() {
        use crate::formats::txt::tests::compress_sample;
        use sumatrust_core::formats::CompressedTxtKind;
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let engine = MuPdfEngine::new();
        for (kind, names) in [
            (CompressedTxtKind::Gzip, ["notes.txt.gz", "NOTES.TXT.GZ"]),
            (CompressedTxtKind::Bzip2, ["log.txt.bz2", "LOG.TXT.BZ2"]),
            (CompressedTxtKind::Xz, ["readme.txt.xz", "Readme.TXT.Xz"]),
            (CompressedTxtKind::Zstd, ["data.txt.zst", "DATA.TXT.ZST"]),
        ] {
            let data = compress_sample(kind);
            for name in names {
                let path = temp_file(name, &data);
                let (handle, meta) = engine
                    .open(&path, None)
                    .unwrap_or_else(|e| panic!("open {name}: {e:?}"));
                assert!(meta.page_count >= 1, "{name}: page count >= 1");
                assert_eq!(meta.title, name);
                let page = render_ok(&engine, handle, 0);
                let ink = page
                    .bgra
                    .chunks_exact(4)
                    .filter(|px| px[0] < 200 || px[1] < 200 || px[2] < 200)
                    .count();
                assert!(ink > 50, "{name}: render is not blank ({ink})");
                assert!(
                    search_all(&engine, handle, meta.page_count, "cztxtneedle") >= 1,
                    "{name}: English text searchable"
                );
                assert!(
                    search_all(&engine, handle, meta.page_count, "فارسی") >= 1,
                    "{name}: Persian text searchable"
                );
                assert!(
                    search_all(&engine, handle, meta.page_count, "<tags>") >= 1,
                    "{name}: escaped angle brackets rendered literally"
                );
                engine.close(handle);
                let _ = std::fs::remove_file(path);
            }
        }
    }

    #[test]
    fn corrupt_compressed_txt_returns_clean_error() {
        use crate::formats::txt::tests::compress_sample;
        use sumatrust_core::formats::CompressedTxtKind;
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let engine = MuPdfEngine::new();
        for (kind, name) in [
            (CompressedTxtKind::Gzip, "bad.txt.gz"),
            (CompressedTxtKind::Bzip2, "bad.txt.bz2"),
            (CompressedTxtKind::Xz, "bad.txt.xz"),
            (CompressedTxtKind::Zstd, "bad.txt.zst"),
        ] {
            let good = compress_sample(kind);
            for (i, bad) in [
                b"garbage, not compressed".to_vec(),
                good[..good.len() / 2].to_vec(),
            ]
            .into_iter()
            .enumerate()
            {
                let path = temp_file(&format!("{i}-{name}"), &bad);
                match engine.open(&path, None) {
                    Err(sumatrust_engine_err) => {
                        let msg = format!("{sumatrust_engine_err:?}");
                        assert!(msg.contains("decompress"), "{name}: {msg}");
                    }
                    Ok((handle, _)) => {
                        engine.close(handle);
                        panic!("{name}: corrupt data #{i} unexpectedly opened");
                    }
                }
                let _ = std::fs::remove_file(path);
            }
        }
    }

    #[test]
    fn opens_renders_and_searches_fb2z_and_fb2_zip() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let z = crate::formats::fb2z::tests::zip_entries(&[(
            "book.fb2",
            crate::formats::fb2z::tests::SAMPLE_FB2.as_bytes(),
        )]);
        for name in ["novel.fb2z", "novel.fb2.zip", "NOVEL.FB2.ZIP"] {
            let path = temp_file(name, &z);
            let engine = MuPdfEngine::new();
            let (handle, meta) = engine
                .open(&path, None)
                .unwrap_or_else(|e| panic!("open {name}: {e:?}"));
            assert!(meta.page_count >= 1, "{name}: page count >= 1");
            let page = render_ok(&engine, handle, 0);
            let ink = page
                .bgra
                .chunks_exact(4)
                .filter(|px| px[0] < 200 || px[1] < 200 || px[2] < 200)
                .count();
            assert!(ink > 50, "{name}: render is not blank ({ink})");
            assert!(
                search_all(&engine, handle, meta.page_count, "fb2zneedle") >= 1,
                "{name}: text searchable"
            );
            engine.close(handle);
            let _ = std::fs::remove_file(path);
        }
        let plain = temp_file("archive.zip", &z);
        assert!(!sumatrust_core::formats::is_supported_document(&plain));
    }

    #[test]
    fn opens_renders_and_searches_drm_free_azw3() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use crate::formats::azw3::tests::{Kf8Options, synth_azw3};
        for (name, opts) in [
            (
                "kindle.azw3",
                Kf8Options {
                    encryption: 0,
                    palmdoc: false,
                    joint: false,
                },
            ),
            (
                "kindle-palmdoc.azw3",
                Kf8Options {
                    encryption: 0,
                    palmdoc: true,
                    joint: false,
                },
            ),
            (
                "kindle-joint.azw3",
                Kf8Options {
                    encryption: 0,
                    palmdoc: false,
                    joint: true,
                },
            ),
        ] {
            let path = temp_file(name, &synth_azw3(&opts));
            let engine = MuPdfEngine::new();
            let (handle, meta) = engine
                .open(&path, None)
                .unwrap_or_else(|e| panic!("open {name}: {e:?}"));
            assert!(meta.page_count >= 1, "{name}: page count >= 1");
            let page = render_ok(&engine, handle, 0);
            let ink = page
                .bgra
                .chunks_exact(4)
                .filter(|px| px[0] < 200 || px[1] < 200 || px[2] < 200)
                .count();
            assert!(ink > 50, "{name}: render is not blank ({ink})");
            assert!(
                search_all(&engine, handle, meta.page_count, "azw3needle") >= 1,
                "{name}: English text searchable"
            );
            assert!(
                search_all(&engine, handle, meta.page_count, "فارسی") >= 1,
                "{name}: Persian text searchable"
            );
            engine.close(handle);
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn drm_protected_azw3_fails_with_friendly_message() {
        let data =
            crate::formats::azw3::tests::synth_azw3(&crate::formats::azw3::tests::Kf8Options {
                encryption: 2,
                palmdoc: false,
                joint: false,
            });
        let path = temp_file("drm.azw3", &data);
        let engine = MuPdfEngine::new();
        match engine.open(&path, None) {
            Err(EngineError::OpenFailed(msg)) => {
                assert_eq!(msg, crate::formats::azw3::DRM_MESSAGE);
                assert!(msg.contains("DRM"), "{msg}");
            }
            Err(e) => panic!("unexpected error {e:?}"),
            Ok(_) => panic!("DRM azw3 must not open"),
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn opens_renders_and_searches_synthetic_mobi() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let html = "<html><body><h1>Chapter One</h1><p>Hello mobineedle world</p><p><img recindex=\"00001\"/></p><h2>Section Two</h2><p>More text</p></body></html>";
        let data = crate::formats::mobi::tests::synth_mobi(
            html,
            &[solid_png(8, 8, [220, 20, 20]).as_slice()],
            0,
        );
        let path = temp_file("book.mobi", &data);
        let engine = MuPdfEngine::new();
        let (handle, meta) = engine.open(&path, None).expect("open mobi");
        assert!(meta.page_count >= 1, "page count >= 1");
        render_ok(&engine, handle, 0);
        assert!(search_all(&engine, handle, meta.page_count, "mobineedle") >= 1, "text searchable");
        let outline = engine.outline(handle).expect("outline");
        assert!(
            outline.iter().any(|i| i.title.contains("Chapter One")),
            "TOC from headings: {outline:?}"
        );
        engine.close(handle);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn drm_mobi_fails_with_friendly_message() {
        let data = crate::formats::mobi::tests::synth_mobi(
            "<html><body><p>secret</p></body></html>",
            &[],
            2,
        );
        let path = temp_file("drm.azw", &data);
        let engine = MuPdfEngine::new();
        match engine.open(&path, None) {
            Err(EngineError::OpenFailed(msg)) => {
                assert_eq!(msg, crate::formats::mobi::DRM_MESSAGE)
            }
            Err(e) => panic!("unexpected error {e:?}"),
            Ok(_) => panic!("DRM mobi must not open"),
        }
        let _ = std::fs::remove_file(path);
    }

    fn solid_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut img = image::RgbImage::new(w, h);
        for p in img.pixels_mut() {
            *p = image::Rgb(rgb);
        }
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn opens_and_renders_synthetic_cbr_in_natural_order() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut b = rars::builder::Builder::new(rars::version::ArchiveVersion::Rar29);
        // Insertion order deliberately differs from natural page order.
        b.add_bytes(b"page10.png".to_vec(), solid_png(40, 60, [0, 0, 255]), None, None).unwrap();
        b.add_bytes(b"page2.png".to_vec(), solid_png(40, 60, [255, 0, 0]), None, None).unwrap();
        b.add_bytes(b"page1.png".to_vec(), solid_png(40, 60, [0, 200, 0]), None, None).unwrap();
        b.add_bytes(b"ComicInfo.xml".to_vec(), b"<ComicInfo/>".to_vec(), None, None).unwrap();
        let data = b.to_bytes().expect("build rar");
        let path = temp_file("comic.cbr", &data);

        let (dir, cbz) = crate::formats::cbr::stage_cbr(&path).expect("stage cbr");
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&cbz).unwrap()).unwrap();
        let names: Vec<String> = (0..zip.len()).map(|i| zip.by_index(i).unwrap().name().to_string()).collect();
        assert_eq!(names, vec!["page00001.png", "page00002.png", "page00003.png"]);
        drop(zip);
        drop(dir);

        let engine = MuPdfEngine::new();
        let (handle, meta) = engine.open(&path, None).expect("open cbr");
        assert_eq!(meta.page_count, 3);
        let dominant = |page: usize| {
            let r = engine
                .render_page(handle, RenderRequest { page, scale: 1.0, rotation: Rotation::Deg0, mode: RenderMode::Original, generation: 0 })
                .expect("render");
            let (mut rr, mut gg, mut bb) = (0usize, 0usize, 0usize);
            for px in r.bgra.chunks_exact(4) {
                bb += px[0] as usize;
                gg += px[1] as usize;
                rr += px[2] as usize;
            }
            if rr > gg && rr > bb { 'r' } else if gg > rr && gg > bb { 'g' } else { 'b' }
        };
        assert_eq!(dominant(0), 'g', "page1 first");
        assert_eq!(dominant(1), 'r', "page2 second");
        assert_eq!(dominant(2), 'b', "page10 last");
        engine.close(handle);
        let _ = std::fs::remove_file(path);
    }

    fn dark_pixels(page: &RenderedPage) -> usize {
        page.bgra
            .chunks_exact(4)
            .filter(|px| px[0] < 80 && px[1] < 80 && px[2] < 80)
            .count()
    }

    fn render_first(engine: &MuPdfEngine, path: &Path) -> RenderedPage {
        let (handle, meta) = engine.open(path, None).expect("open");
        assert!(meta.page_count >= 1);
        let page = engine
            .render_page(
                handle,
                RenderRequest {
                    page: 0,
                    scale: 1.5,
                    rotation: Rotation::Deg0,
                    mode: RenderMode::Original,
                    generation: 1,
                },
            )
            .expect("render");
        engine.close(handle);
        page
    }

    #[test]
    fn persian_html_renders_visible_glyphs() {
        let _font_guard = FONT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let html = "<!DOCTYPE html><html lang=\"fa\" dir=\"rtl\"><head><meta charset=\"utf-8\"><style>body{font-family:\"Vazirmatn\",\"IRANSans\",\"Segoe UI\",Tahoma,sans-serif;font-size:28px;color:#000;background:#fff}</style></head><body><p>سلام دنیا فارسی</p></body></html>";
        let path = temp_file("persian-glyphs.html", html.as_bytes());
        let engine = MuPdfEngine::new();
        crate::reflow_fonts::set_reflow_fonts(sumatrust_core::fonts::ReflowFontSettings::default());
        let page = render_first(&engine, &path);
        let dark = dark_pixels(&page);
        assert!(dark > 400, "Persian glyphs should paint dark pixels, got {dark}");
        let _ = std::fs::remove_file(&path);
    }

    fn save_png(page: &RenderedPage, name: &str) {
        let mut rgba = Vec::with_capacity(page.bgra.len());
        for px in page.bgra.chunks_exact(4) {
            rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        if let Some(img) = image::RgbaImage::from_raw(page.width, page.height, rgba) {
            let out = std::env::temp_dir().join(name);
            let _ = img.save(&out);
            
        }
    }

    #[test]
    fn both_font_overrides_render() {
        let _font_guard = FONT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let html = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>body{font-size:32px;background:#fff;color:#000}</style></head><body><p>Latin Sample WWW iii</p><p dir=\"rtl\">سلام دنیا فارسی</p></body></html>";
        let path = temp_file("both-fonts.html", html.as_bytes());
        let engine = MuPdfEngine::new();
        crate::reflow_fonts::set_reflow_fonts(sumatrust_core::fonts::ReflowFontSettings {
            override_persian_font: true,
            persian_font: sumatrust_core::fonts::PersianFont::Sahel,
            override_english_font: true,
            english_font: sumatrust_core::fonts::EnglishFont::Consolas,
        });
        let page = render_first(&engine, &path);
        save_png(&page, "sumatrust-both-fonts.png");
        assert!(dark_pixels(&page) > 200);
        crate::reflow_fonts::set_reflow_fonts(sumatrust_core::fonts::ReflowFontSettings::default());
        let _ = std::fs::remove_file(path);

    }


    fn pixel_hash(pages: &[RenderedPage]) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for p in pages {
            p.width.hash(&mut h);
            p.height.hash(&mut h);
            p.bgra.hash(&mut h);
        }
        h.finish()
    }

    fn render_guide_hash(engine: &MuPdfEngine, path: &Path, settings: sumatrust_core::fonts::ReflowFontSettings) -> (u64, usize) {
        engine.set_reflow_fonts(settings);
        let (handle, meta) = engine.open(path, None).expect("open guide");
        let mut pages = Vec::new();
        for page in 0..meta.page_count {
            pages.push(engine.render_page(handle, RenderRequest { page, scale: 1.0, rotation: Rotation::Deg0, mode: RenderMode::Original, generation: 1 }).expect("render"));
        }
        engine.close(handle);
        (pixel_hash(&pages), meta.page_count)
    }

    #[test]
    fn font_overrides_change_rendered_html_and_disabling_reverts() {
        let _font_guard = FONT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let guide = std::env::var_os("SUMATRUST_GUIDE_HTML").map(PathBuf::from).unwrap_or_default();
        let owned;
        let path: &Path = if guide.exists() {
            &guide
        } else {
            owned = temp_file(
                "font-override.html",
                "<html lang=\"fa\" dir=\"rtl\"><head><meta charset=\"utf-8\"><style>body{font-family:serif}</style></head><body><p>سلام دنیا فارسی و English text sample</p></body></html>".as_bytes(),
            );
            &owned
        };
        use sumatrust_core::fonts::*;
        let engine = MuPdfEngine::new();
        let base = ReflowFontSettings::default();
        let (h_default, _) = render_guide_hash(&engine, path, base);
        let (h_vazir, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_persian_font: true, persian_font: PersianFont::Vazirmatn, ..base });
        let (h_sahel, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_persian_font: true, persian_font: PersianFont::Sahel, ..base });
        let (h_gandom, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_persian_font: true, persian_font: PersianFont::Gandom, ..base });
        let (h_estedad, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_persian_font: true, persian_font: PersianFont::Estedad, ..base });
        let (h_segoe, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_english_font: true, english_font: EnglishFont::SegoeUI, ..base });
        let (h_consolas, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_english_font: true, english_font: EnglishFont::Consolas, ..base });
        let (h_georgia, _) = render_guide_hash(&engine, path, ReflowFontSettings { override_english_font: true, english_font: EnglishFont::Georgia, ..base });
        let (h_back, _) = render_guide_hash(&engine, path, base);
        engine.set_reflow_fonts(base);
        assert_ne!(h_vazir, h_sahel, "Sahel should differ from Vazirmatn");
        assert_ne!(h_vazir, h_gandom, "Gandom should differ from Vazirmatn");
        assert_ne!(h_sahel, h_gandom, "Gandom should differ from Sahel");
        assert_ne!(h_estedad, h_gandom, "Estedad should differ from Gandom");
        assert_ne!(h_segoe, h_consolas, "Consolas should differ from Segoe UI");
        assert_ne!(h_segoe, h_georgia, "Georgia should differ from Segoe UI");
        assert_ne!(h_default, h_gandom, "Persian override should change the default rendering");
        assert_eq!(h_default, h_back, "disabling overrides should restore the default rendering");
    }

    /// Serializes tests that change the process-wide reflow font settings.
    static FONT_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn render_with(engine: &MuPdfEngine, path: &Path, settings: sumatrust_core::fonts::ReflowFontSettings) -> RenderedPage {
        engine.set_reflow_fonts(settings);
        render_first(engine, path)
    }

    #[test]
    fn both_overrides_keep_persian_and_english_fonts_independent() {
        use sumatrust_core::fonts::*;
        let _guard = FONT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let head = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>body{font-size:32px;background:#fff;color:#000}</style></head><body>";
        let fa = temp_file("indep-fa.html", format!("{head}<p dir=\"rtl\">می‌شود شرط‌ها صفحه‌ی سلام دنیا فارسی کتاب</p></body></html>").as_bytes());
        let en = temp_file("indep-en.html", format!("{head}<p>Latin Sample WWW iii minimum</p></body></html>").as_bytes());
        let txt = temp_file("indep-fa.txt", "می‌شود شرط‌ها صفحه‌ی سلام دنیا فارسی کتاب".as_bytes());
        let engine = MuPdfEngine::new();
        let both = |pf: PersianFont, ef: EnglishFont| ReflowFontSettings {
            override_persian_font: true,
            persian_font: pf,
            override_english_font: true,
            english_font: ef,
        };
        let hash = |p: &RenderedPage| pixel_hash(std::slice::from_ref(p));

        // Persian-only document: Persian font matters, English font does not.
        let fa_vazir_segoe = hash(&render_with(&engine, &fa, both(PersianFont::Vazirmatn, EnglishFont::SegoeUI)));
        let fa_gandom_segoe = hash(&render_with(&engine, &fa, both(PersianFont::Gandom, EnglishFont::SegoeUI)));
        let fa_gandom_consolas = hash(&render_with(&engine, &fa, both(PersianFont::Gandom, EnglishFont::Consolas)));
        let fa_sahel_georgia = hash(&render_with(&engine, &fa, both(PersianFont::Sahel, EnglishFont::Georgia)));
        let fa_sahel_consolas = hash(&render_with(&engine, &fa, both(PersianFont::Sahel, EnglishFont::Consolas)));
        assert_ne!(fa_vazir_segoe, fa_gandom_segoe, "changing the Persian font must change Persian text");
        assert_eq!(fa_gandom_segoe, fa_gandom_consolas, "changing the English font must not change Persian text");
        assert_eq!(fa_sahel_georgia, fa_sahel_consolas, "changing the English font must not change Persian text");

        // Same for a plain-text document.
        let txt_gandom_segoe = hash(&render_with(&engine, &txt, both(PersianFont::Gandom, EnglishFont::SegoeUI)));
        let txt_vazir_segoe = hash(&render_with(&engine, &txt, both(PersianFont::Vazirmatn, EnglishFont::SegoeUI)));
        let txt_gandom_consolas = hash(&render_with(&engine, &txt, both(PersianFont::Gandom, EnglishFont::Consolas)));
        assert_ne!(txt_gandom_segoe, txt_vazir_segoe, "TXT: Persian font must apply");
        assert_eq!(txt_gandom_segoe, txt_gandom_consolas, "TXT: English font must not affect Persian text");

        // English-only document: English font matters, Persian font does not.
        let en_gandom_segoe = hash(&render_with(&engine, &en, both(PersianFont::Gandom, EnglishFont::SegoeUI)));
        let en_gandom_consolas = hash(&render_with(&engine, &en, both(PersianFont::Gandom, EnglishFont::Consolas)));
        let en_sahel_consolas = hash(&render_with(&engine, &en, both(PersianFont::Sahel, EnglishFont::Consolas)));
        assert_ne!(en_gandom_segoe, en_gandom_consolas, "changing the English font must change English text");
        assert_eq!(en_gandom_consolas, en_sahel_consolas, "changing the Persian font must not change English text");

        // Only the Persian override: English text keeps the default rendering.
        let base = ReflowFontSettings::default();
        let en_default = hash(&render_with(&engine, &en, base));
        let en_persian_only = hash(&render_with(&engine, &en, ReflowFontSettings { override_persian_font: true, persian_font: PersianFont::Gandom, ..base }));
        assert_eq!(en_default, en_persian_only, "Persian-only override must leave English text unchanged");
        let fa_default = hash(&render_with(&engine, &fa, base));
        let fa_persian_only = hash(&render_with(&engine, &fa, ReflowFontSettings { override_persian_font: true, persian_font: PersianFont::Gandom, ..base }));
        assert_ne!(fa_default, fa_persian_only, "Persian-only override must change Persian text");

        // Only the English override: Persian text uses Vazirmatn, not the English font.
        let fa_english_segoe = hash(&render_with(&engine, &fa, ReflowFontSettings { override_english_font: true, english_font: EnglishFont::SegoeUI, ..base }));
        let fa_english_consolas = hash(&render_with(&engine, &fa, ReflowFontSettings { override_english_font: true, english_font: EnglishFont::Consolas, ..base }));
        assert_eq!(fa_english_segoe, fa_english_consolas, "English-only override must not change Persian text");
        let en_english_consolas = hash(&render_with(&engine, &en, ReflowFontSettings { override_english_font: true, english_font: EnglishFont::Consolas, ..base }));
        assert_ne!(en_default, en_english_consolas, "English-only override must change English text");

        engine.set_reflow_fonts(base);
        for p in [fa, en, txt] {
            let _ = std::fs::remove_file(p);
        }
    }

    // ---- Markdown (.md, .markdown, .mkd) ----
    const MD_ENGLISH: &str = "# Markdown Guide\n\nIntro paragraph with **bold**, *italic*, ~~struck~~ text and a [link](https://example.com). mdneedleen\n\n## Features\n\n| Feature | Status |\n| --- | :---: |\n| Tables | yes |\n| Task lists | yes |\n\n### Tasks\n\n- [x] Parse CommonMark\n- [ ] Ship it\n\n> A blockquote with some quoted text.\n\n```rust\nfn main() {\n    println!(\"hello\");\n}\n```\n\n#### Details\n\n1. First\n2. Second\n";

    const MD_PERSIAN: &str = "# راهنمای Markdown فارسی\n\nاین یک سند فارسی است که با موتور Rust و رابط GPUI نمایش داده می‌شود. mdneedlefa\n\n## فهرست کارها\n\n- مورد اول\n- مورد دوم با واژه Rust\n- مورد سوم\n\n## مراحل\n\n1. گام نخست\n2. گام دوم\n\n| ستون | توضیح |\n| --- | --- |\n| نام | شرح فارسی |\n| زبان | Rust |\n\n> نقل قول فارسی\n\n```rust\nfn main() {}\n```\n";

    fn md_outline_titles(engine: &MuPdfEngine, handle: DocHandle) -> Vec<String> {
        fn walk(items: &[OutlineItem], out: &mut Vec<String>) {
            for i in items {
                out.push(i.title.clone());
                walk(&i.children, out);
            }
        }
        let outline = engine.outline(handle).expect("outline");
        let mut titles = Vec::new();
        walk(&outline, &mut titles);
        titles
    }

    fn wait_sidecars_gone(dir: &Path, stem: &str) -> Vec<String> {
        // close() is asynchronous: the worker drops the document (and its sidecar) shortly after.
        for _ in 0..100 {
            if sidecar_files(dir, stem).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        sidecar_files(dir, stem)
    }

    fn sidecar_files(dir: &Path, stem: &str) -> Vec<String> {
        let prefix = format!(".{stem}.sumatrust-");
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter(|n| n.starts_with(&prefix))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn opens_renders_english_gfm_markdown_with_heading_outline() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let engine = MuPdfEngine::new();
        for name in ["guide.md", "guide.markdown", "guide.mkd"] {
            let path = temp_file(name, MD_ENGLISH.as_bytes());
            let dir = path.parent().unwrap().to_path_buf();
            let (handle, meta) = engine.open(&path, None).unwrap_or_else(|e| panic!("open {name}: {e}"));
            assert!(meta.page_count >= 1, "{name}");
            assert!(meta.is_reflowable, "{name} should be reflowable");
            let page = render_ok(&engine, handle, 0);
            assert!(dark_pixels(&page) > 300, "{name} render should not be blank");
            assert!(search_all(&engine, handle, meta.page_count, "mdneedleen") >= 1, "{name} searchable");
            assert!(search_all(&engine, handle, meta.page_count, "Tables") >= 1, "{name} table text");
            assert_eq!(search_all(&engine, handle, meta.page_count, "**bold**"), 0, "{name} markup consumed");
            let titles = md_outline_titles(&engine, handle);
            for h in ["Markdown Guide", "Features", "Tasks", "Details"] {
                assert!(titles.iter().any(|t| t.contains(h)), "{name} outline missing {h}: {titles:?}");
            }
            assert!(!sidecar_files(&dir, "guide").is_empty(), "{name} sidecar staged next to the source");
            engine.close(handle);
            assert!(wait_sidecars_gone(&dir, "guide").is_empty(), "{name} sidecar removed on close: {:?}", sidecar_files(&dir, "guide"));
            let leftovers: Vec<String> = sidecar_files(&dir, "guide");
            assert!(leftovers.iter().all(|n| !n.ends_with(".md") && !n.ends_with(".markdown") && !n.ends_with(".mkd")), "sidecar must be .html");
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn markdown_relative_images_load_from_the_source_folder() {
        let _guard = STAGING_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("sumatrust-md-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pic.png"), solid_png(120, 60, [220, 20, 20])).unwrap();
        let path = dir.join("with-image.md");
        std::fs::write(&path, b"# Image\n\n![red](pic.png)\n").unwrap();
        let engine = MuPdfEngine::new();
        let (handle, meta) = engine.open(&path, None).expect("open md with image");
        assert!(meta.page_count >= 1);
        let page = render_ok(&engine, handle, 0);
        let red = page
            .bgra
            .chunks_exact(4)
            .filter(|px| px[2] > 180 && px[1] < 60 && px[0] < 60)
            .count();
        assert!(red > 1000, "relative image should be painted, red pixels = {red}");
        let regions = engine.image_regions(handle, 0).unwrap_or_default();
        assert!(!regions.is_empty(), "image region detected");
        engine.close(handle);
        assert!(wait_sidecars_gone(&dir, "with-image").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn opens_persian_rtl_markdown_and_font_overrides_stay_independent() {
        use sumatrust_core::fonts::*;
        let _guard = FONT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (html, rtl) = crate::formats::markdown::markdown_to_html(MD_PERSIAN);
        assert!(rtl, "Persian Markdown should be detected as RTL");
        assert!(html.contains("<html lang=\"fa\" dir=\"rtl\">"));
        let fixed = crate::formats::html_fix::preprocess_html(&html).unwrap_or(html);
        assert!(fixed.contains("sr-fa"), "Persian runs marked for the Persian font");

        let engine = MuPdfEngine::new();
        let base = ReflowFontSettings::default();
        engine.set_reflow_fonts(base);
        for name in ["fa.md", "fa.markdown", "fa.mkd"] {
            let path = temp_file(name, MD_PERSIAN.as_bytes());
            let (handle, meta) = engine.open(&path, None).unwrap_or_else(|e| panic!("open {name}: {e}"));
            assert!(meta.page_count >= 1);
            let page = render_ok(&engine, handle, 0);
            assert!(dark_pixels(&page) > 300, "{name} render should not be blank");
            assert!(search_all(&engine, handle, meta.page_count, "mdneedlefa") >= 1, "{name}");
            let titles = md_outline_titles(&engine, handle);
            assert!(titles.iter().any(|t| t.contains("راهنمای")), "{name} Persian outline: {titles:?}");
            engine.close(handle);
            let _ = std::fs::remove_file(&path);
        }

        // Persian-only sample and English-only sample from the same Markdown source style.
        let fa = temp_file("md-indep-fa.md", "# فارسی\n\nمی‌شود شرط‌ها صفحه‌ی سلام دنیا فارسی کتاب\n".as_bytes());
        let en = temp_file("md-indep-en.md", "# English\n\nLatin Sample WWW iii minimum\n".as_bytes());
        let both = |pf: PersianFont, ef: EnglishFont| ReflowFontSettings {
            override_persian_font: true,
            persian_font: pf,
            override_english_font: true,
            english_font: ef,
        };
        let hash = |p: &RenderedPage| pixel_hash(std::slice::from_ref(p));
        let fa_vazir_segoe = hash(&render_with(&engine, &fa, both(PersianFont::Vazirmatn, EnglishFont::SegoeUI)));
        let fa_gandom_segoe = hash(&render_with(&engine, &fa, both(PersianFont::Gandom, EnglishFont::SegoeUI)));
        let fa_gandom_consolas = hash(&render_with(&engine, &fa, both(PersianFont::Gandom, EnglishFont::Consolas)));
        assert_ne!(fa_vazir_segoe, fa_gandom_segoe, "Markdown: changing the Persian font must change Persian text");
        assert_eq!(fa_gandom_segoe, fa_gandom_consolas, "Markdown: changing the English font must not change Persian text");
        let en_gandom_segoe = hash(&render_with(&engine, &en, both(PersianFont::Gandom, EnglishFont::SegoeUI)));
        let en_gandom_consolas = hash(&render_with(&engine, &en, both(PersianFont::Gandom, EnglishFont::Consolas)));
        let en_sahel_consolas = hash(&render_with(&engine, &en, both(PersianFont::Sahel, EnglishFont::Consolas)));
        assert_ne!(en_gandom_segoe, en_gandom_consolas, "Markdown: changing the English font must change English text");
        assert_eq!(en_gandom_consolas, en_sahel_consolas, "Markdown: changing the Persian font must not change English text");

        // Mixed document: both overrides change the rendering.
        let mixed = temp_file("md-indep-mixed.md", MD_PERSIAN.as_bytes());
        let m_default = hash(&render_with(&engine, &mixed, base));
        let m_both = hash(&render_with(&engine, &mixed, both(PersianFont::Gandom, EnglishFont::Consolas)));
        let m_both2 = hash(&render_with(&engine, &mixed, both(PersianFont::Sahel, EnglishFont::Georgia)));
        assert_ne!(m_default, m_both, "Markdown: overrides must change the mixed rendering");
        assert_ne!(m_both, m_both2, "Markdown: different override fonts must render differently");

        engine.set_reflow_fonts(base);
        for p in [fa, en, mixed] {
            let _ = std::fs::remove_file(p);
        }
    }
}


#[cfg(test)]
mod vector_tests {
    use super::*;
    use crate::mupdf_engine::MuPdfEngine;
    use crate::{DocEngine, RenderRequest};
    use std::path::PathBuf;
    use sumatrust_core::model::{RenderMode, Rotation};

    const PERSIAN_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200" viewBox="0 0 400 200">
  <defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#1e5bb8"/><stop offset="1" stop-color="#0b2a5b"/></linearGradient></defs>
  <rect x="5" y="5" width="390" height="190" rx="12" fill="url(#g)"/>
  <circle cx="60" cy="100" r="40" fill="#f5b400" stroke="#ffffff" stroke-width="3"/>
  <g transform="translate(120,0)"><use href="#dot"/></g>
  <rect id="dot" x="0" y="150" width="30" height="30" fill="#ffffff"/>
  <text x="250" y="80" text-anchor="middle" font-size="28" font-weight="bold" fill="#ffffff">سلام دنیا</text>
  <text x="250" y="125" text-anchor="middle" font-size="20" fill="#ffffff">می‌شود و شرط‌ها</text>
  <text x="250" y="165" text-anchor="middle" font-size="18" fill="#ffe08a">Vector SVG 123</text>
</svg>"##;

    fn temp_file(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sumatrust-vector-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    fn render(engine: &MuPdfEngine, h: crate::DocHandle, scale: f64, rotation: Rotation, mode: RenderMode) -> RenderedPage {
        engine
            .render_page(h, RenderRequest { page: 0, scale, rotation, mode, generation: 0 })
            .expect("render")
    }

    fn non_white(p: &RenderedPage) -> usize {
        p.bgra.chunks_exact(4).filter(|px| px[0] < 240 || px[1] < 240 || px[2] < 240).count()
    }

    fn colored(p: &RenderedPage) -> usize {
        p.bgra
            .chunks_exact(4)
            .filter(|px| {
                let (b, g, r) = (px[0] as i32, px[1] as i32, px[2] as i32);
                (r - b).abs() > 40 || (r - g).abs() > 40
            })
            .count()
    }

    fn check_svg(name: &str, data: &[u8]) -> (RenderedPage, RenderedPage) {
        let path = temp_file(name, data);
        let engine = MuPdfEngine::new();
        let (h, meta) = engine.open(&path, None).expect("open svg");
        assert_eq!(meta.page_count, 1, "{name}: one page");
        let size = engine.page_size(h, 0).unwrap();
        let ratio = size.width / size.height;
        assert!((ratio - 2.0).abs() < 0.02, "{name}: aspect ratio {ratio} size {size:?}");
        let one = render(&engine, h, 1.0, Rotation::Deg0, RenderMode::Original);
        let two = render(&engine, h, 2.0, Rotation::Deg0, RenderMode::Original);
        let half = render(&engine, h, 0.5, Rotation::Deg0, RenderMode::Original);
        let three = render(&engine, h, 3.0, Rotation::Deg0, RenderMode::Original);
        assert!((one.width as f64 - size.width).abs() <= 1.5, "{name}: 1x width {} vs {}", one.width, size.width);
        assert!((two.width as f64 - 2.0 * one.width as f64).abs() <= 2.0, "{name}: 2x width");
        assert!((three.width as f64 - 3.0 * one.width as f64).abs() <= 3.0, "{name}: 3x width");
        assert!((half.width as f64 * 2.0 - one.width as f64).abs() <= 2.0, "{name}: 0.5x width");
        assert!(non_white(&one) > (one.width * one.height) as usize / 4, "{name}: blank render");
        assert!(non_white(&two) > (two.width * two.height) as usize / 4, "{name}: blank 2x render");
        // Persian text was converted to paths: white glyph pixels inside the blue area.
        let white_inside = one
            .bgra
            .chunks_exact(4)
            .filter(|px| px[0] > 245 && px[1] > 245 && px[2] > 245)
            .count();
        assert!(white_inside > 50, "{name}: expected white text/shape pixels, got {white_inside}");
        let rot = render(&engine, h, 1.0, Rotation::Deg90, RenderMode::Original);
        assert_eq!((rot.width, rot.height), (one.height, one.width), "{name}: rotation swaps size");
        let dark = render(&engine, h, 1.0, Rotation::Deg0, RenderMode::Dark);
        let sepia = render(&engine, h, 1.0, Rotation::Deg0, RenderMode::Sepia);
        assert_ne!(dark.bgra, one.bgra, "{name}: dark mode changes pixels");
        assert_ne!(sepia.bgra, one.bgra, "{name}: sepia mode changes pixels");
        // Dark mode inverts the blue background to a dark tone? Inverted blue is yellowish; just
        // check the corner pixel differs from original.
        engine.close(h);
        let _ = std::fs::remove_file(&path);
        (one, two)
    }

    #[test]
    fn standalone_svg_opens_and_renders_crisply() {
        check_svg("persian.svg", PERSIAN_SVG.as_bytes());
    }

    #[test]
    fn standalone_svg_utf16_opens() {
        let mut data = vec![0xFF, 0xFE];
        for u in PERSIAN_SVG.encode_utf16() {
            data.extend_from_slice(&u.to_le_bytes());
        }
        check_svg("persian-utf16.svg", &data);
    }

    #[test]
    fn svgz_opens_identically_to_svg() {
        use std::io::Write;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(PERSIAN_SVG.as_bytes()).unwrap();
        let data = gz.finish().unwrap();
        let (svgz_one, _) = check_svg("persian.svgz", &data);
        let (svg_one, _) = check_svg("persian-ref.svg", PERSIAN_SVG.as_bytes());
        assert_eq!((svgz_one.width, svgz_one.height), (svg_one.width, svg_one.height));
        // Pixel-exact equality is not asserted: other tests change the global font override settings concurrently.
    }

    #[test]
    fn invalid_svg_fails_cleanly() {
        let path = temp_file("broken.svg", b"this is not svg");
        let engine = MuPdfEngine::new();
        assert!(engine.open(&path, None).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(windows)]
    mod metafiles {
        use super::*;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::*;
        use windows::core::{HSTRING, PCWSTR};

        fn draw_shapes(hdc: HDC) {
            unsafe {
                let blue = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00B85B1E));
                let old = SelectObject(hdc, blue.into());
                let _ = Rectangle(hdc, 20, 20, 380, 180);
                SelectObject(hdc, old);
                let yellow = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x0000B4F5));
                let old = SelectObject(hdc, yellow.into());
                let _ = Ellipse(hdc, 40, 50, 140, 150);
                SelectObject(hdc, old);
                let _ = MoveToEx(hdc, 160, 160, None);
                let _ = LineTo(hdc, 370, 40);
                let font = CreateFontW(-36, 0, 0, 0, 700, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY, 0, &HSTRING::from("Segoe UI"));
                let old = SelectObject(hdc, font.into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, windows::Win32::Foundation::COLORREF(0x00FFFFFF));
                let text: Vec<u16> = "Metafile".encode_utf16().collect();
                let _ = TextOutW(hdc, 160, 80, &text);
                SelectObject(hdc, old);
                let _ = DeleteObject(font.into());
                let _ = DeleteObject(blue.into());
                let _ = DeleteObject(yellow.into());
            }
        }

        pub fn make_emf() -> Vec<u8> {
            unsafe {
                // Frame in 0.01 mm: 400 x 200 units of the reference DC mapped by the frame.
                let frame = RECT { left: 0, top: 0, right: 10600, bottom: 5300 };
                let hdc = CreateEnhMetaFileW(None, PCWSTR::null(), Some(&frame), PCWSTR::null());
                assert!(!hdc.is_invalid());
                draw_shapes(hdc);
                let hemf = CloseEnhMetaFile(hdc);
                let n = GetEnhMetaFileBits(hemf, None);
                let mut buf = vec![0u8; n as usize];
                GetEnhMetaFileBits(hemf, Some(&mut buf));
                let _ = DeleteEnhMetaFile(Some(hemf));
                buf
            }
        }

        pub fn make_wmf(placeable: bool) -> Vec<u8> {
            unsafe {
                let hdc = CreateMetaFileW(PCWSTR::null());
                assert!(!hdc.is_invalid());
                SetMapMode(hdc, MM_ANISOTROPIC);
                let _ = SetWindowOrgEx(hdc, 0, 0, None);
                let _ = SetWindowExtEx(hdc, 400, 200, None);
                draw_shapes(hdc);
                let hwmf = CloseMetaFile(hdc);
                let n = GetMetaFileBitsEx(hwmf, 0, None);
                let mut buf = vec![0u8; n as usize];
                GetMetaFileBitsEx(hwmf, n, Some(buf.as_mut_ptr() as *mut _));
                let _ = DeleteMetaFile(hwmf);
                if !placeable {
                    return buf;
                }
                let mut out = Vec::new();
                out.extend_from_slice(&0x9AC6CDD7u32.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                for v in [0i16, 0, 400, 200] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.extend_from_slice(&96u16.to_le_bytes()); // units per inch
                out.extend_from_slice(&0u32.to_le_bytes());
                let mut checksum = 0u16;
                for w in out.chunks_exact(2) {
                    checksum ^= u16::from_le_bytes([w[0], w[1]]);
                }
                out.extend_from_slice(&checksum.to_le_bytes());
                out.extend_from_slice(&buf);
                out
            }
        }

        fn check_metafile(name: &str, data: &[u8]) -> RenderedPage {
            let path = temp_file(name, data);
            let engine = MuPdfEngine::new();
            let (h, meta) = engine.open(&path, None).unwrap_or_else(|e| panic!("{name}: open failed {e:?}"));
            assert_eq!(meta.page_count, 1);
            let size = engine.page_size(h, 0).unwrap();
            assert!(size.width > 0.0 && size.height > 0.0, "{name}: size {size:?}");
            let ratio = size.width / size.height;
            assert!((ratio - 2.0).abs() < 0.1, "{name}: aspect ratio {ratio} size {size:?}");
            let one = render(&engine, h, 1.0, Rotation::Deg0, RenderMode::Original);
            let two = render(&engine, h, 2.0, Rotation::Deg0, RenderMode::Original);
            assert!((two.width as f64 - 2.0 * one.width as f64).abs() <= 2.0, "{name}: 2x scales");
            assert!((two.height as f64 - 2.0 * one.height as f64).abs() <= 2.0, "{name}: 2x scales");
            let nw = non_white(&one);
            assert!(nw > (one.width * one.height) as usize / 5, "{name}: blank render ({nw})");
            assert!(colored(&one) > 100, "{name}: expected colored shapes");
            assert!(colored(&two) > 400, "{name}: expected colored shapes at 2x");
            let rot = render(&engine, h, 1.0, Rotation::Deg90, RenderMode::Original);
            assert_eq!((rot.width, rot.height), (one.height, one.width), "{name}: rotation swaps size");
            assert!(colored(&rot) > 100, "{name}: rotated render blank");
            let dark = render(&engine, h, 1.0, Rotation::Deg0, RenderMode::Dark);
            assert_ne!(dark.bgra, one.bgra, "{name}: dark mode");
            // Background (corner) is white in Original and dark in Dark mode.
            let corner = &one.bgra[0..3];
            assert!(corner.iter().all(|&c| c > 240), "{name}: white background, got {corner:?}");
            let dcorner = &dark.bgra[0..3];
            assert!(dcorner.iter().all(|&c| c < 80), "{name}: dark background, got {dcorner:?}");
            assert!(engine.outline(h).unwrap().is_empty());
            assert!(engine.search_page(h, 0, "x").unwrap().is_empty());
            engine.close(h);
            let _ = std::fs::remove_file(&path);
            one
        }

        #[test]
        fn emf_opens_and_renders_as_vector() {
            check_metafile("shapes.emf", &make_emf());
        }

        #[test]
        fn placeable_wmf_opens_and_renders_as_vector() {
            check_metafile("shapes-placeable.wmf", &make_wmf(true));
        }

        #[test]
        fn standard_wmf_opens_and_renders_as_vector() {
            check_metafile("shapes-standard.wmf", &make_wmf(false));
        }

        #[test]
        fn invalid_metafile_fails_cleanly() {
            let path = temp_file("broken.emf", b"not a metafile at all");
            let engine = MuPdfEngine::new();
            assert!(engine.open(&path, None).is_err());
            let _ = std::fs::remove_file(&path);
        }
    }
}
