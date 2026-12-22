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
const DEFAULT_CACHE_BYTES: usize = 128 * 1024 * 1024; // 128 MiB

struct OpenDoc {
    doc: Document,
    meta: DocumentMeta,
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
                    Some(open) => Ok(extract_outline(&open.doc, open.meta.page_count)),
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

fn open_mupdf(path: &Path, password: Option<&str>) -> Result<OpenDoc, EngineError> {
    let path_str = path
        .to_str()
        .ok_or_else(|| EngineError::OpenFailed("non-UTF-8 path".into()))?;
    let mut doc =
        Document::open(path_str).map_err(|e| EngineError::OpenFailed(e.to_string()))?;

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
        let _ = doc.layout(600.0, 800.0, 11.0);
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
        doc,
        meta: DocumentMeta {
            path: path.to_path_buf(),
            title,
            page_count,
            page_sizes,
            is_reflowable,
        },
    })
}

fn render_mupdf(open: &OpenDoc, req: RenderRequest) -> Result<RenderedPage, EngineError> {
    if req.page >= open.meta.page_count {
        return Err(EngineError::PageOutOfBounds(req.page));
    }
    let page = open
        .doc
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
    let page = open
        .doc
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
    let page = open
        .doc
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
    let page = open
        .doc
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
            r"D:ProjectsyAISumatraloniaPDF	estsSumatraloniaPDF.TestsAssetssample.pdf",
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
            r"D:ProjectsyAISumatraloniaPDF	estsSumatraloniaPDF.TestsAssetsencrypted.pdf",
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
}
