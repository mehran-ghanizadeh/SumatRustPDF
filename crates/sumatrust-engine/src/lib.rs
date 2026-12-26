pub mod cache;
pub mod formats;
pub mod mupdf_engine;
pub mod reflow_fonts;

use std::path::Path;
use sumatrust_core::model::{
    DocumentMeta, LinkInfo, OutlineItem, PageBox, PageSize, RenderMode, RenderedPage, Rotation,
    SearchMatch,
};
use thiserror::Error;

/// Opaque handle to an open document inside a `DocEngine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocHandle(pub u64);

/// Request to render a single page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderRequest {
    pub page: usize,
    pub scale: f64,
    pub rotation: Rotation,
    pub mode: RenderMode,
    /// Generation counter; if superseded by a newer generation, the worker skips rendering.
    pub generation: u64,
}

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("document is password-protected")]
    NeedsPassword,
    #[error("incorrect password")]
    WrongPassword,
    #[error("failed to open document: {0}")]
    OpenFailed(String),
    #[error("invalid document handle")]
    InvalidHandle,
    #[error("page index {0} out of bounds")]
    PageOutOfBounds(usize),
    #[error("render failed: {0}")]
    RenderFailed(String),
    #[error("render cancelled (stale generation)")]
    Cancelled,
}

/// Engine seam decoupling GPUI views from the underlying PDF/book renderer.
/// Inspired by kitab's `DocEngine`.
pub trait DocEngine: Send + Sync + 'static {
    fn open(&self, path: &Path, password: Option<&str>) -> Result<(DocHandle, DocumentMeta), EngineError>;
    fn close(&self, handle: DocHandle);
    fn page_count(&self, handle: DocHandle) -> Result<usize, EngineError>;
    fn page_size(&self, handle: DocHandle, page: usize) -> Result<PageSize, EngineError>;
    fn set_generation(&self, handle: DocHandle, generation: u64);
    fn render_page(&self, handle: DocHandle, req: RenderRequest) -> Result<RenderedPage, EngineError>;
    fn outline(&self, handle: DocHandle) -> Result<Vec<OutlineItem>, EngineError>;
    fn links(&self, handle: DocHandle, page: usize) -> Result<Vec<LinkInfo>, EngineError>;
    fn search_page(&self, handle: DocHandle, page: usize, query: &str) -> Result<Vec<SearchMatch>, EngineError>;
    fn image_regions(&self, handle: DocHandle, page: usize) -> Result<Vec<PageBox>, EngineError>;
    fn set_reflow_fonts(&self, _settings: sumatrust_core::fonts::ReflowFontSettings) {}
}

pub use mupdf_engine::MuPdfEngine;
