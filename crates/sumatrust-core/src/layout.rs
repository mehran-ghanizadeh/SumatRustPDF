use crate::model::{PageSize, Rotation, ViewMode, ViewState, ZoomMode};

/// Positioned rectangle of a single page in viewport surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageRect {
    pub page_index: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Result of laying out all pages for the current viewport and view state.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutResult {
    pub scale: f64,
    pub surface_width: f64,
    pub surface_height: f64,
    pub pages: Vec<PageRect>,
}

/// Pure page layout engine ported faithfully from SumatraloniaPDF.Core.
#[derive(Debug, Clone, Copy, Default)]
pub struct PageLayoutEngine;

impl PageLayoutEngine {
    pub const PAGE_GAP: f64 = 16.0;

    pub fn compute(
        pages: &[PageSize],
        state: &ViewState,
        viewport_width: f64,
        viewport_height: f64,
    ) -> LayoutResult {
        if pages.is_empty() {
            return LayoutResult {
                scale: 1.0,
                surface_width: viewport_width.max(0.0),
                surface_height: 0.0,
                pages: Vec::new(),
            };
        }

        let scale = Self::resolve_scale(pages, state, viewport_width, viewport_height);
        match state.view_mode {
            ViewMode::SinglePage => Self::layout_single(pages, state, scale, viewport_width),
            ViewMode::Continuous => Self::layout_continuous(pages, state, scale, viewport_width),
        }
    }

    pub fn effective_size(size: PageSize, rotation: Rotation) -> (f64, f64) {
        match rotation {
            Rotation::Deg90 | Rotation::Deg270 => (size.height, size.width),
            Rotation::Deg0 | Rotation::Deg180 => (size.width, size.height),
        }
    }

    pub fn resolve_scale(
        pages: &[PageSize],
        state: &ViewState,
        viewport_width: f64,
        viewport_height: f64,
    ) -> f64 {
        if pages.is_empty() {
            return 1.0;
        }
        let idx = state.current_page.min(pages.len() - 1);
        let (w, h) = Self::effective_size(pages[idx], state.rotation);
        let w = w.max(1.0);
        let h = h.max(1.0);
        let vw = viewport_width.max(1.0);
        let vh = viewport_height.max(1.0);

        match state.zoom_mode {
            ZoomMode::ActualSize => 1.0,
            ZoomMode::Custom => state.custom_zoom.clamp(0.1, 10.0),
            ZoomMode::FitWidth => vw / w,
            ZoomMode::FitPage => (vw / w).min(vh / h),
        }
    }

    fn layout_single(
        pages: &[PageSize],
        state: &ViewState,
        scale: f64,
        viewport_width: f64,
    ) -> LayoutResult {
        let idx = state.current_page.min(pages.len() - 1);
        let (w, h) = Self::effective_size(pages[idx], state.rotation);
        let pw = w * scale;
        let ph = h * scale;
        let surface_width = pw.max(viewport_width);
        let x = (surface_width - pw) / 2.0;

        LayoutResult {
            scale,
            surface_width,
            surface_height: ph,
            pages: vec![PageRect {
                page_index: idx,
                x,
                y: 0.0,
                width: pw,
                height: ph,
            }],
        }
    }

    fn layout_continuous(
        pages: &[PageSize],
        state: &ViewState,
        scale: f64,
        viewport_width: f64,
    ) -> LayoutResult {
        let mut rects = Vec::with_capacity(pages.len());
        let mut y = 0.0;
        let mut surface_width = viewport_width;

        for (i, &sz) in pages.iter().enumerate() {
            let (w, h) = Self::effective_size(sz, state.rotation);
            let pw = w * scale;
            let ph = h * scale;
            surface_width = surface_width.max(pw);
            rects.push(PageRect {
                page_index: i,
                x: 0.0,
                y,
                width: pw,
                height: ph,
            });
            y += ph + Self::PAGE_GAP;
        }

        let surface_height = if pages.is_empty() {
            0.0
        } else {
            y - Self::PAGE_GAP
        };

        for r in &mut rects {
            r.x = (surface_width - r.width) / 2.0;
        }

        LayoutResult {
            scale,
            surface_width,
            surface_height,
            pages: rects,
        }
    }

    /// Indices of pages intersecting [scroll_offset, scroll_offset + viewport_height],
    /// padded by `margin_pages` on each side.
    pub fn visible_pages(
        layout: &LayoutResult,
        scroll_offset: f64,
        viewport_height: f64,
        margin_pages: usize,
    ) -> Vec<usize> {
        let top = scroll_offset;
        let bottom = scroll_offset + viewport_height;
        let mut first_hit: Option<usize> = None;
        let mut last_hit: Option<usize> = None;

        for (pos, r) in layout.pages.iter().enumerate() {
            let r_top = r.y;
            let r_bottom = r.y + r.height;
            if r_bottom >= top && r_top <= bottom {
                if first_hit.is_none() {
                    first_hit = Some(pos);
                }
                last_hit = Some(pos);
            }
        }

        let (Some(first_pos), Some(last_pos)) = (first_hit, last_hit) else {
            return Vec::new();
        };

        let start = first_pos.saturating_sub(margin_pages);
        let end = (last_pos + margin_pages).min(layout.pages.len() - 1);
        layout.pages[start..=end]
            .iter()
            .map(|r| r.page_index)
            .collect()
    }

    /// Returns the page index whose vertical band contains `y` (or nearest page).
    pub fn page_at_y(layout: &LayoutResult, y: f64) -> Option<usize> {
        if layout.pages.is_empty() {
            return None;
        }
        for r in &layout.pages {
            if y >= r.y && y <= r.y + r.height {
                return Some(r.page_index);
            }
        }
        // Fallback: closest page center.
        layout
            .pages
            .iter()
            .min_by(|a, b| {
                let da = ((a.y + a.height * 0.5) - y).abs();
                let db = ((b.y + b.height * 0.5) - y).abs();
                da.total_cmp(&db)
            })
            .map(|r| r.page_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pages() -> Vec<PageSize> {
        vec![
            PageSize::new(600.0, 800.0),
            PageSize::new(600.0, 800.0),
            PageSize::new(800.0, 600.0), // landscape
        ]
    }

    #[test]
    fn continuous_fit_width_centers_and_stacks() {
        let pages = sample_pages();
        let state = ViewState {
            view_mode: ViewMode::Continuous,
            zoom_mode: ZoomMode::FitWidth,
            ..Default::default()
        };
        let res = PageLayoutEngine::compute(&pages, &state, 1200.0, 900.0);
        assert!((res.scale - 2.0).abs() < 1e-6);
        assert_eq!(res.pages.len(), 3);
        // Page 2 is landscape 800*2 = 1600, so surface_width expands to 1600.
        assert!((res.surface_width - 1600.0).abs() < 1e-6);
        // Page 0 (width 1200) is centered in 1600 -> x = 200.
        assert!((res.pages[0].x - 200.0).abs() < 1e-6);
        assert!((res.pages[0].y - 0.0).abs() < 1e-6);
        // Page 1 starts at 1600 + 16.
        assert!((res.pages[1].y - (1600.0 + PageLayoutEngine::PAGE_GAP)).abs() < 1e-6);
    }

    #[test]
    fn single_page_fit_page_with_rotation() {
        let pages = vec![PageSize::new(600.0, 800.0)];
        let state = ViewState {
            view_mode: ViewMode::SinglePage,
            zoom_mode: ZoomMode::FitPage,
            rotation: Rotation::Deg90,
            ..Default::default()
        };
        // Rotated 90: effective is 800x600. Viewport 800x600 -> scale 1.0.
        let res = PageLayoutEngine::compute(&pages, &state, 800.0, 600.0);
        assert!((res.scale - 1.0).abs() < 1e-6);
        assert_eq!(res.pages.len(), 1);
        assert!((res.pages[0].width - 800.0).abs() < 1e-6);
        assert!((res.pages[0].height - 600.0).abs() < 1e-6);
    }

    #[test]
    fn visible_pages_and_hit_test() {
        let pages = vec![PageSize::new(500.0, 500.0); 5];
        let state = ViewState {
            view_mode: ViewMode::Continuous,
            zoom_mode: ZoomMode::ActualSize,
            ..Default::default()
        };
        let res = PageLayoutEngine::compute(&pages, &state, 800.0, 600.0);
        // Scroll at 520..1120 hits page 1 (516..1016) and page 2 (1032..1532).
        // With margin 1: pages 0, 1, 2, 3.
        let vis = PageLayoutEngine::visible_pages(&res, 520.0, 600.0, 1);
        assert_eq!(vis, vec![0, 1, 2, 3]);
        assert_eq!(PageLayoutEngine::page_at_y(&res, 600.0), Some(1));
        assert_eq!(PageLayoutEngine::page_at_y(&res, 1100.0), Some(2));
    }
}
