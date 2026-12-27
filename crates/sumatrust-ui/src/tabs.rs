use gpui::RenderImage;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use sumatrust_core::layout::{LayoutResult, PageLayoutEngine};
use sumatrust_core::model::{
    DocumentMeta, LinkInfo, OutlineItem, PageSize, RenderMode, Rotation, SearchMatch, ViewMode,
    ViewState, ZoomMode,
};
use sumatrust_engine::DocHandle;

pub const MAX_CACHED_PAGES: usize = 20;
pub const MAX_CACHED_THUMBNAILS: usize = 64;
pub const DESK_PADDING_Y: f64 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Hidden,
    Contents,
    Thumbnails,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageRenderKey {
    pub page: usize,
    pub scale_milli: u32,
    pub rotation: Rotation,
    pub mode: RenderMode,
}

impl PageRenderKey {
    pub fn new(page: usize, scale: f64, rotation: Rotation, mode: RenderMode) -> Self {
        let scale_milli = (scale.clamp(0.1, 10.0) * 1000.0).round() as u32;
        Self {
            page,
            scale_milli,
            rotation,
            mode,
        }
    }
}

/// Flattened outline row ready for sidebar rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatOutlineRow {
    pub key: String,
    pub depth: usize,
    pub title: String,
    pub page: Option<usize>,
    pub has_children: bool,
    pub expanded: bool,
}

/// State for a single open document tab.
pub struct DocumentTab {
    pub id: u64,
    pub doc_handle: DocHandle,
    pub path: PathBuf,
    pub title: String,
    pub page_count: usize,
    pub page_sizes: Vec<PageSize>,
    pub view_state: ViewState,
    pub scroll_x: f64,
    pub sidebar_scroll_y: f64,
    pub outline: Vec<OutlineItem>,
    pub outline_loaded: bool,
    pub expanded_outline_nodes: HashSet<String>,
    pub links_cache: HashMap<usize, Vec<LinkInfo>>,
    pub links_loading: HashSet<usize>,
    pub rendered_pages: HashMap<PageRenderKey, Arc<RenderImage>>,
    pub page_access_order: Vec<PageRenderKey>,
    pub rendering_pages: HashSet<PageRenderKey>,
    pub thumbnails: HashMap<(usize, RenderMode), Arc<RenderImage>>,
    pub thumbnail_access_order: Vec<(usize, RenderMode)>,
    pub rendering_thumbnails: HashSet<(usize, RenderMode)>,
    pub render_generation: u64,
    pub search_query: String,
    pub search_matches: Vec<SearchMatch>,
    pub active_match_index: Option<usize>,
    pub search_generation: u64,
}

impl DocumentTab {
    pub fn new(id: u64, doc_handle: DocHandle, meta: DocumentMeta, view_state: ViewState) -> Self {
        let mut clamped = view_state;
        if meta.page_count > 0 {
            clamped.current_page = clamped.current_page.min(meta.page_count - 1);
        } else {
            clamped.current_page = 0;
        }
        clamped.custom_zoom = clamped.custom_zoom.clamp(0.1, 10.0);

        Self {
            id,
            doc_handle,
            path: meta.path,
            title: meta.title,
            page_count: meta.page_count,
            page_sizes: meta.page_sizes,
            view_state: clamped,
            scroll_x: 0.0,
            sidebar_scroll_y: 0.0,
            outline: Vec::new(),
            outline_loaded: false,
            expanded_outline_nodes: HashSet::new(),
            links_cache: HashMap::new(),
            links_loading: HashSet::new(),
            rendered_pages: HashMap::new(),
            page_access_order: Vec::new(),
            rendering_pages: HashSet::new(),
            thumbnails: HashMap::new(),
            thumbnail_access_order: Vec::new(),
            rendering_thumbnails: HashSet::new(),
            render_generation: 1,
            search_query: String::new(),
            search_matches: Vec::new(),
            active_match_index: None,
            search_generation: 0,
        }
    }

    /// Computes page rects with calm 22px vertical desk padding & 22px gaps in Continuous mode.
    pub fn compute_layout(&self, viewport_width: f64, viewport_height: f64) -> LayoutResult {
        let usable_w = (viewport_width - 32.0).max(120.0);
        let usable_h = (viewport_height - DESK_PADDING_Y * 2.0).max(120.0);
        let mut layout =
            PageLayoutEngine::compute(&self.page_sizes, &self.view_state, usable_w, usable_h);

        let extra_gap = if self.view_state.view_mode == ViewMode::Continuous {
            6.0 // 16.0 base + 6.0 = 22.0 px calm desk gap
        } else {
            0.0
        };
        let surface_w = layout.surface_width.max(viewport_width);
        let mut max_bottom = DESK_PADDING_Y;
        for (idx, rect) in layout.pages.iter_mut().enumerate() {
            rect.y += DESK_PADDING_Y + (idx as f64) * extra_gap;
            rect.x = ((surface_w - rect.width) / 2.0).max(16.0);
            max_bottom = max_bottom.max(rect.y + rect.height);
        }
        layout.surface_width = surface_w;
        layout.surface_height = (max_bottom + DESK_PADDING_Y).max(viewport_height);
        layout
    }

    /// Returns the inclusive range of page indices visible in the viewport (plus optional prefetch margin).
    pub fn visible_page_range(
        &self,
        layout: &LayoutResult,
        viewport_height: f64,
        prefetch: usize,
    ) -> Option<RangeInclusive<usize>> {
        if layout.pages.is_empty() {
            return None;
        }
        if self.view_state.view_mode == ViewMode::SinglePage {
            let p = self.view_state.current_page.min(self.page_count.saturating_sub(1));
            return Some(p..=p);
        }

        let top = self.view_state.scroll_offset;
        let bottom = top + viewport_height.max(1.0);
        let mut first: Option<usize> = None;
        let mut last: Option<usize> = None;

        for rect in &layout.pages {
            if rect.y + rect.height >= top && rect.y <= bottom {
                if first.is_none() {
                    first = Some(rect.page_index);
                }
                last = Some(rect.page_index);
            }
        }

        let (f, l) = match (first, last) {
            (Some(f), Some(l)) => (f, l),
            _ => {
                let p = self.view_state.current_page.min(self.page_count.saturating_sub(1));
                (p, p)
            }
        };

        let start = f.saturating_sub(prefetch);
        let end = (l + prefetch).min(self.page_count.saturating_sub(1));
        Some(start..=end)
    }

    /// Updates view_state.current_page to the page covering the upper-middle of the viewport.
    pub fn sync_current_page_from_scroll(&mut self, layout: &LayoutResult, viewport_height: f64) {
        if self.view_state.view_mode != ViewMode::Continuous || layout.pages.is_empty() {
            return;
        }
        let mid_y = self.view_state.scroll_offset + viewport_height * 0.35;
        let mut best = layout.pages[0].page_index;
        let mut best_dist = f64::MAX;
        for rect in &layout.pages {
            if mid_y >= rect.y && mid_y <= rect.y + rect.height {
                self.view_state.current_page = rect.page_index;
                return;
            }
            let center = rect.y + rect.height * 0.5;
            let dist = (center - mid_y).abs();
            if dist < best_dist {
                best_dist = dist;
                best = rect.page_index;
            }
        }
        self.view_state.current_page = best;
    }

    pub fn scroll_offset_for_page(&self, layout: &LayoutResult, page: usize) -> f64 {
        layout
            .pages
            .iter()
            .find(|r| r.page_index == page)
            .map(|r| (r.y - DESK_PADDING_Y).max(0.0))
            .unwrap_or(0.0)
    }

    pub fn clamp_scroll(&mut self, layout: &LayoutResult, viewport_width: f64, viewport_height: f64) {
        let max_y = (layout.surface_height - viewport_height).max(0.0);
        let max_x = (layout.surface_width - viewport_width).max(0.0);
        self.view_state.scroll_offset = self.view_state.scroll_offset.clamp(0.0, max_y);
        self.scroll_x = self.scroll_x.clamp(0.0, max_x);
    }

    pub fn current_scale(&self, viewport_width: f64, viewport_height: f64) -> f64 {
        let usable_w = (viewport_width - 32.0).max(120.0);
        let usable_h = (viewport_height - DESK_PADDING_Y * 2.0).max(120.0);
        PageLayoutEngine::resolve_scale(&self.page_sizes, &self.view_state, usable_w, usable_h)
    }

    pub fn zoom_in(&mut self, viewport_width: f64, viewport_height: f64) {
        let cur = self.current_scale(viewport_width, viewport_height);
        self.view_state.zoom_mode = ZoomMode::Custom;
        self.view_state.custom_zoom = (cur * 1.25).clamp(0.1, 10.0);
        self.bump_generation();
    }

    pub fn zoom_out(&mut self, viewport_width: f64, viewport_height: f64) {
        let cur = self.current_scale(viewport_width, viewport_height);
        self.view_state.zoom_mode = ZoomMode::Custom;
        self.view_state.custom_zoom = (cur * 0.8).clamp(0.1, 10.0);
        self.bump_generation();
    }

    pub fn set_custom_zoom(&mut self, zoom: f64) {
        self.view_state.zoom_mode = ZoomMode::Custom;
        self.view_state.custom_zoom = zoom.clamp(0.1, 10.0);
        self.bump_generation();
    }

    pub fn set_zoom_mode(&mut self, mode: ZoomMode) {
        self.view_state.zoom_mode = mode;
        if mode == ZoomMode::ActualSize {
            self.view_state.custom_zoom = 1.0;
        }
        self.bump_generation();
    }

    pub fn bump_generation(&mut self) -> u64 {
        self.render_generation = self.render_generation.wrapping_add(1).max(1);
        self.rendering_pages.clear();
        self.render_generation
    }

    /// Inserts a rendered page image and returns any evicted images for GPU texture cleanup.
    pub fn insert_rendered_page(
        &mut self,
        key: PageRenderKey,
        image: Arc<RenderImage>,
    ) -> Vec<Arc<RenderImage>> {
        self.rendering_pages.remove(&key);
        self.page_access_order.retain(|k| *k != key);
        self.page_access_order.push(key);

        let mut evicted = Vec::new();
        if let Some(old) = self.rendered_pages.insert(key, image) {
            evicted.push(old);
        }
        while self.rendered_pages.len() > MAX_CACHED_PAGES {
            if let Some(oldest) = self.page_access_order.first().copied() {
                self.page_access_order.remove(0);
                if let Some(img) = self.rendered_pages.remove(&oldest) {
                    evicted.push(img);
                }
            } else {
                break;
            }
        }
        evicted
    }

    /// Inserts a rendered thumbnail image and returns any evicted images for GPU texture cleanup.
    pub fn insert_thumbnail(
        &mut self,
        key: (usize, RenderMode),
        image: Arc<RenderImage>,
    ) -> Vec<Arc<RenderImage>> {
        self.rendering_thumbnails.remove(&key);
        self.thumbnail_access_order.retain(|k| *k != key);
        self.thumbnail_access_order.push(key);

        let mut evicted = Vec::new();
        if let Some(old) = self.thumbnails.insert(key, image) {
            evicted.push(old);
        }
        while self.thumbnails.len() > MAX_CACHED_THUMBNAILS {
            if let Some(oldest) = self.thumbnail_access_order.first().copied() {
                self.thumbnail_access_order.remove(0);
                if let Some(img) = self.thumbnails.remove(&oldest) {
                    evicted.push(img);
                }
            } else {
                break;
            }
        }
        evicted
    }

    /// Drains all cached GPU images (e.g. on theme change or tab close).
    pub fn drain_all_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out: Vec<Arc<RenderImage>> = self.rendered_pages.drain().map(|(_, v)| v).collect();
        out.extend(self.thumbnails.drain().map(|(_, v)| v));
        self.page_access_order.clear();
        self.thumbnail_access_order.clear();
        self.rendering_pages.clear();
        self.rendering_thumbnails.clear();
        out
    }

    /// Finds the best available cached image for a page (exact match first, then fallback to
    /// same page + rotation + mode at another scale while a sharper zoom render is in-flight).
    pub fn best_page_image(&self, exact: PageRenderKey) -> (Option<Arc<RenderImage>>, bool) {
        if let Some(img) = self.rendered_pages.get(&exact) {
            return (Some(Arc::clone(img)), true);
        }
        for (k, img) in &self.rendered_pages {
            if k.page == exact.page && k.rotation == exact.rotation && k.mode == exact.mode {
                return (Some(Arc::clone(img)), false);
            }
        }
        (None, false)
    }

    pub fn toggle_outline_node(&mut self, key: &str) {
        if !self.expanded_outline_nodes.remove(key) {
            self.expanded_outline_nodes.insert(key.to_string());
        }
    }

    pub fn flattened_outline(&self) -> Vec<FlatOutlineRow> {
        let mut rows = Vec::new();
        flatten_outline_rec(&self.outline, 0, "", &self.expanded_outline_nodes, &mut rows);
        rows
    }
}

/// Returns true when the character is a letter from the Arabic/Persian script blocks.
fn is_persian_arabic_letter(c: char) -> bool {
    if !c.is_alphabetic() {
        return false;
    }
    matches!(
        c as u32,
        0x0600..=0x06FF      // Arabic
            | 0x0750..=0x077F // Arabic Supplement
            | 0x0870..=0x089F // Arabic Extended-B
            | 0x08A0..=0x08FF // Arabic Extended-A
            | 0xFB50..=0xFDFF // Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
    )
}

fn count_outline_letters(items: &[OutlineItem], persian: &mut usize, total: &mut usize) {
    for item in items {
        for c in item.title.chars() {
            if c.is_alphabetic() {
                *total += 1;
                if is_persian_arabic_letter(c) {
                    *persian += 1;
                }
            }
        }
        count_outline_letters(&item.children, persian, total);
    }
}

/// True when strictly more than half of the alphabetic characters in all
/// outline (Contents) titles, including nested children, are Persian/Arabic
/// letters. Digits, punctuation, spaces and symbols are ignored. An empty
/// outline, or an exact 50/50 tie, returns false.
pub fn is_outline_rtl(items: &[OutlineItem]) -> bool {
    let mut persian = 0usize;
    let mut total = 0usize;
    count_outline_letters(items, &mut persian, &mut total);
    persian * 2 > total
}

fn flatten_outline_rec(
    items: &[OutlineItem],
    depth: usize,
    prefix: &str,
    expanded: &HashSet<String>,
    out: &mut Vec<FlatOutlineRow>,
) {
    for (idx, item) in items.iter().enumerate() {
        let key = if prefix.is_empty() {
            idx.to_string()
        } else {
            format!("{prefix}.{idx}")
        };
        let has_children = !item.children.is_empty();
        let is_expanded = has_children && expanded.contains(&key);
        out.push(FlatOutlineRow {
            key: key.clone(),
            depth,
            title: item.title.clone(),
            page: item.page,
            has_children,
            expanded: is_expanded,
        });
        if is_expanded {
            flatten_outline_rec(&item.children, depth + 1, &key, expanded, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tab(pages: usize) -> DocumentTab {
        let meta = DocumentMeta {
            path: PathBuf::from("sample.pdf"),
            title: "Sample".into(),
            page_count: pages,
            page_sizes: vec![PageSize::new(600.0, 800.0); pages],
            is_reflowable: false,
        };
        DocumentTab::new(1, DocHandle(1), meta, ViewState::default())
    }

    #[test]
    fn zoom_in_and_out_steps() {
        let mut tab = sample_tab(5);
        tab.set_custom_zoom(1.0);
        tab.zoom_in(900.0, 700.0);
        assert!((tab.view_state.custom_zoom - 1.25).abs() < 1e-6);
        tab.zoom_out(900.0, 700.0);
        assert!((tab.view_state.custom_zoom - 1.0).abs() < 1e-6);
    }

    #[test]
    fn visible_page_range_continuous_and_single() {
        let mut tab = sample_tab(10);
        tab.set_custom_zoom(1.0);
        let layout = tab.compute_layout(900.0, 700.0);
        let range = tab.visible_page_range(&layout, 700.0, 1).unwrap();
        assert_eq!(*range.start(), 0);
        assert!(*range.end() >= 1);

        tab.view_state.view_mode = ViewMode::SinglePage;
        tab.view_state.current_page = 4;
        let single_layout = tab.compute_layout(900.0, 700.0);
        let single_range = tab.visible_page_range(&single_layout, 700.0, 1).unwrap();
        assert_eq!(single_range, 4..=4);
    }

    #[test]
    fn outline_flattening_and_toggle() {
        let mut tab = sample_tab(10);
        tab.outline = vec![OutlineItem {
            title: "Chapter 1".into(),
            page: Some(0),
            children: vec![OutlineItem {
                title: "Section 1.1".into(),
                page: Some(2),
                children: vec![],
            }],
        }];
        assert_eq!(tab.flattened_outline().len(), 1);
        tab.toggle_outline_node("0");
        let rows = tab.flattened_outline();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[1].page, Some(2));
    }
    fn item(title: &str, children: Vec<OutlineItem>) -> OutlineItem {
        OutlineItem {
            title: title.into(),
            page: Some(0),
            children,
        }
    }

    #[test]
    fn outline_rtl_empty_is_false() {
        assert!(!is_outline_rtl(&[]));
        assert!(!is_outline_rtl(&[item("", vec![]), item("123 - ...", vec![])]));
    }

    #[test]
    fn outline_rtl_english_is_false() {
        let outline = vec![
            item("Chapter 1: Introduction", vec![item("Section 1.1", vec![])]),
            item("Appendix", vec![]),
        ];
        assert!(!is_outline_rtl(&outline));
    }

    #[test]
    fn outline_rtl_exact_tie_is_false() {
        // 3 Persian letters + 3 Latin letters = exactly 50%.
        assert!(!is_outline_rtl(&[item("abc سلم", vec![])]));
        // Tie spread across siblings and nested children.
        let outline = vec![item("ab", vec![item("سل", vec![])]), item("c م", vec![])];
        assert!(!is_outline_rtl(&outline));
    }

    #[test]
    fn outline_rtl_majority_persian_is_true() {
        // 6 Persian letters + 4 Latin letters = 60% Persian.
        assert!(is_outline_rtl(&[item("abcd سلامم", vec![])]));
        let outline = vec![item("فصل اول", vec![]), item("Intro", vec![])];
        assert!(is_outline_rtl(&outline));
    }

    #[test]
    fn outline_rtl_ignores_digits_punctuation_and_symbols() {
        // Letters: "سلام" (4 Persian) + "ab" (2 Latin) => RTL, even with many
        // digits, punctuation and symbols around them.
        let outline = vec![item("۱۲۳ 456 !!! (ab) ... سلام؟ 😀 99%", vec![])];
        assert!(is_outline_rtl(&outline));
        // Letters: "abc" (3) + "سل" (2) => LTR despite Persian digits/punctuation.
        let outline = vec![item("۱۲۳۴۵۶۷۸۹۰ «سل» abc", vec![])];
        assert!(!is_outline_rtl(&outline));
    }

    #[test]
    fn outline_rtl_counts_nested_children() {
        // Top level is English (7 letters); nested children are Persian.
        let outline = vec![item(
            "Chapter",
            vec![
                item("بخش اول", vec![item("زیربخش", vec![])]),
                item("بخش دوم", vec![]),
            ],
        )];
        // Without children: 0 Persian of 7 => false. With children included => true.
        assert!(!is_outline_rtl(&[item("Chapter", vec![])]));
        assert!(is_outline_rtl(&outline));

        // Nested English children flip a Persian top level back to LTR.
        let outline = vec![item(
            "فصل",
            vec![item("Introduction", vec![item("Overview", vec![])])],
        )];
        assert!(!is_outline_rtl(&outline));
    }
}
