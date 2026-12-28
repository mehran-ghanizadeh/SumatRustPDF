use crate::spx;
use crate::app::SumatRustApp;
use crate::tabs::PageRenderKey;
use gpui::{
    canvas, div, img, prelude::*, px, rgb, AnyElement, Context, FontWeight, ImageSource, MouseButton,
    ObjectFit, ScrollDelta, SharedString, Window,
};
use std::path::Path;
use std::sync::Arc;
use sumatrust_core::color::background_rgb;
use sumatrust_core::model::{LinkTarget, PageBox, PageSize, Rotation, ViewMode};

/// Transforms an unrotated page-point box into rotated, scaled pixel coordinates (x, y, w, h).
pub fn transform_page_box(
    b: PageBox,
    page_size: PageSize,
    rotation: Rotation,
    scale: f64,
) -> (f64, f64, f64, f64) {
    let pw = page_size.width;
    let ph = page_size.height;
    let (x0, y0, x1, y1) = match rotation {
        Rotation::Deg0 => (b.x0, b.y0, b.x1, b.y1),
        Rotation::Deg90 => (ph - b.y1, b.x0, ph - b.y0, b.x1),
        Rotation::Deg180 => (pw - b.x1, ph - b.y1, pw - b.x0, ph - b.y0),
        Rotation::Deg270 => (b.y0, pw - b.x1, b.y1, pw - b.x0),
    };
    let min_x = x0.min(x1).max(0.0) * scale;
    let min_y = y0.min(y1).max(0.0) * scale;
    let w = (x1 - x0).abs().max(2.0) * scale;
    let h = (y1 - y0).abs().max(2.0) * scale;
    (min_x, min_y, w, h)
}

/// Validates and launches an external URI using the OS shell.
pub fn open_external_uri(uri: &str) {
    let trimmed = uri.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:"))
    {
        return;
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(trimmed).spawn();
    }
}


/// Vertical inset between the viewport edge and the scrollbar track.
pub const SCROLLBAR_TRACK_INSET: f64 = 8.0;

/// Thumb geometry of the viewport's vertical scrollbar, in pixels relative to the track top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarGeometry {
    pub track_height: f64,
    pub thumb_height: f64,
    /// Distance from the track top to the thumb top.
    pub thumb_top: f64,
    pub max_scroll: f64,
}

impl ScrollbarGeometry {
    /// Pixels the thumb can travel along the track.
    pub fn travel(&self) -> f64 {
        (self.track_height - self.thumb_height).max(0.0)
    }
}

/// Computes the scrollbar thumb for a viewport, or None when the content fits (nothing to scroll).
pub fn scrollbar_geometry(
    viewport_height: f64,
    surface_height: f64,
    scroll_y: f64,
) -> Option<ScrollbarGeometry> {
    if !(surface_height > viewport_height + 2.0) {
        return None;
    }
    let track_height = (viewport_height - SCROLLBAR_TRACK_INSET * 2.0).max(40.0);
    let thumb_height = ((viewport_height / surface_height) * track_height).clamp(28.0, track_height);
    let max_scroll = (surface_height - viewport_height).max(0.0);
    let ratio = if max_scroll > 0.0 {
        (scroll_y / max_scroll).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let thumb_top = ratio * (track_height - thumb_height).max(0.0);
    Some(ScrollbarGeometry {
        track_height,
        thumb_height,
        thumb_top,
        max_scroll,
    })
}

/// Scroll offset after dragging the thumb by delta_y pixels from where the drag started.
pub fn scroll_y_from_thumb_drag(
    start_scroll_y: f64,
    delta_y: f64,
    track_height: f64,
    thumb_height: f64,
    max_scroll: f64,
) -> f64 {
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let travel = track_height - thumb_height;
    if travel <= 0.0 {
        return start_scroll_y.clamp(0.0, max_scroll);
    }
    (start_scroll_y + (delta_y / travel) * max_scroll).clamp(0.0, max_scroll)
}

/// Scroll offset that centers the thumb on a track click click_in_track pixels below the track top.
pub fn scroll_y_from_track_click(
    click_in_track: f64,
    track_height: f64,
    thumb_height: f64,
    max_scroll: f64,
) -> f64 {
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let travel = (track_height - thumb_height).max(1.0);
    let thumb_top = (click_in_track - thumb_height / 2.0).clamp(0.0, travel);
    ((thumb_top / travel) * max_scroll).clamp(0.0, max_scroll)
}

/// In-progress mouse drag of the viewport scrollbar thumb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarDrag {
    pub start_mouse_y: f32,
    pub start_scroll_y: f64,
    pub track_height: f64,
    pub thumb_height: f64,
    pub max_scroll: f64,
}

impl SumatRustApp {
    pub(crate) fn render_viewport(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        if self.active_tab().is_none() {
            return self.render_empty_state(cx);
        }

        let (vw, vh) = self.viewport_dimensions(window);
        let render_mode = self.settings.page_theme;

        // Compute layout and schedule async renders/links for visible pages + 1-page prefetch
        let layout = {
            let tab = self.active_tab_mut().expect("active tab checked");
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            tab.sync_current_page_from_scroll(&layout, vh);
            layout
        };

        let visible_range = self
            .active_tab()
            .and_then(|tab| tab.visible_page_range(&layout, vh, 1));

        if let (Some(range), Some(tab)) = (visible_range.clone(), self.active_tab()) {
            let tab_id = tab.id;
            let scale = layout.scale;
            let rotation = tab.view_state.rotation;
            for page_idx in range.clone() {
                self.ensure_page_rendered(tab_id, page_idx, scale, rotation, cx);
                self.ensure_links_loaded(tab_id, page_idx, cx);
            }
        }

        let page_bg = rgb(background_rgb(render_mode).to_u32());
        let tab = self.active_tab().expect("active tab checked");
        let scroll_y = tab.view_state.scroll_offset;
        let scroll_x = tab.scroll_x;
        let rotation = tab.view_state.rotation;
        let scale = layout.scale;
        let active_match = tab.active_match_index;

        let mut desk = div()
            .id("reading-desk")
            .relative()
            .flex_1()
            .size_full()
            .bg(t.desk_bg)
            .overflow_hidden()
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, window, cx| {
                if this.has_open_overlay() {
                    // A menu, dropdown, palette, or modal is open: ignore wheel and Ctrl+wheel.
                    cx.stop_propagation();
                    return;
                }
                let (dx, dy) = match ev.delta {
                    ScrollDelta::Pixels(p) => (f32::from(p.x) as f64, f32::from(p.y) as f64),
                    ScrollDelta::Lines(l) => (l.x as f64 * 48.0, l.y as f64 * 48.0),
                };

                if ev.modifiers.control || ev.modifiers.platform {
                    if dy > 0.0 {
                        this.zoom_in(window, cx);
                    } else if dy < 0.0 {
                        this.zoom_out(window, cx);
                    }
                    return;
                }

                let (vw, vh) = this.viewport_dimensions(window);
                let Some(tab) = this.active_tab_mut() else {
                    return;
                };
                let layout = tab.compute_layout(vw, vh);

                if tab.view_state.view_mode == ViewMode::SinglePage && layout.surface_height <= vh + 2.0 {
                    if dy < 0.0 {
                        this.next_page(window, cx);
                    } else if dy > 0.0 {
                        this.prev_page(window, cx);
                    }
                    return;
                }

                if ev.modifiers.shift {
                    tab.scroll_x -= dy;
                } else {
                    tab.view_state.scroll_offset -= dy;
                    tab.scroll_x -= dx;
                }
                tab.clamp_scroll(&layout, vw, vh);
                tab.sync_current_page_from_scroll(&layout, vh);
                cx.notify();
            }));

        if let Some(range) = visible_range {
            for rect in &layout.pages {
                if !range.contains(&rect.page_index) {
                    continue;
                }
                let page_idx = rect.page_index;
                let left = rect.x - scroll_x;
                let top = rect.y - scroll_y;

                // Skip pages completely outside viewport vertical bounds
                if top + rect.height < -60.0 || top > vh + 60.0 {
                    continue;
                }

                let exact_key = PageRenderKey::new(page_idx, scale, rotation, render_mode);
                let (cached_img, _is_exact) = tab.best_page_image(exact_key);
                let page_size = tab
                    .page_sizes
                    .get(page_idx)
                    .copied()
                    .unwrap_or(PageSize::new(612.0, 792.0));

                let mut page_card = div()
                    .id(("page-card", page_idx))
                    .absolute()
                    .left(px(left as f32))
                    .top(px(top as f32))
                    .w(px(rect.width as f32))
                    .h(px(rect.height as f32))
                    .bg(page_bg)
                    .border_1()
                    .border_color(t.page_border)
                    .shadow_md()
                    .overflow_hidden();

                if let Some(image) = cached_img {
                    page_card = page_card.child(
                        img(ImageSource::Render(Arc::clone(&image)))
                            .object_fit(ObjectFit::Fill)
                            .w(px(rect.width as f32))
                            .h(px(rect.height as f32)),
                    );
                } else {
                    page_card = page_card.child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(t.muted_fg)
                            .child(SharedString::from(format!("Rendering page {}…", page_idx + 1))),
                    );
                }

                // Search highlight overlays for this page
                for (m_idx, m) in tab.search_matches.iter().enumerate() {
                    if m.page != page_idx {
                        continue;
                    }
                    let (hx, hy, hw, hh) = transform_page_box(m.bounds, page_size, rotation, scale);
                    let is_active = active_match == Some(m_idx);
                    page_card = page_card.child(
                        div()
                            .absolute()
                            .left(px(hx as f32))
                            .top(px(hy as f32))
                            .w(px(hw as f32))
                            .h(px(hh as f32))
                            .rounded(px(2.0))
                            .bg(if is_active {
                                t.highlight_active_bg
                            } else {
                                t.highlight_bg
                            })
                            .when(is_active, |el| el.border_1().border_color(t.accent)),
                    );
                }

                // Clickable internal & external link overlays
                if let Some(links) = tab.links_cache.get(&page_idx) {
                    for (l_idx, link) in links.iter().enumerate() {
                        let (lx, ly, lw, lh) =
                            transform_page_box(link.bounds, page_size, rotation, scale);
                        let target = link.target.clone();
                        page_card = page_card.child(
                            div()
                                .id(("link", page_idx * 10000 + l_idx))
                                .absolute()
                                .left(px(lx as f32))
                                .top(px(ly as f32))
                                .w(px(lw as f32))
                                .h(px(lh as f32))
                                .cursor_pointer()
                                .hover(|s| s.bg(t.accent.opacity(0.16)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, window, cx| match &target {
                                        LinkTarget::InternalPage(p) => {
                                            this.go_to_page(*p, window, cx);
                                        }
                                        LinkTarget::ExternalUri(uri) => {
                                            open_external_uri(uri);
                                        }
                                    }),
                                ),
                        );
                    }
                }

                desk = desk.child(page_card);
            }
        }

        // Record the desk's window position so scrollbar clicks can be mapped to track coordinates.
        let origin_cell = self.viewport_origin_y.clone();
        desk = desk.child(
            canvas(
                move |bounds, _window, _cx| {
                    origin_cell.set(f32::from(bounds.origin.y));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );

        // Draggable vertical scrollbar when the surface overflows the viewport.
        if let Some(geom) = scrollbar_geometry(vh, layout.surface_height, scroll_y) {
            let dragging = self.scrollbar_drag.is_some();
            let origin_cell = self.viewport_origin_y.clone();
            let thumb_top = SCROLLBAR_TRACK_INSET + geom.thumb_top;
            let normal_bg = t.muted_fg.opacity(0.45);
            let hover_bg = t.muted_fg.opacity(0.68);
            let active_bg = t.accent.opacity(0.9);

            let thumb = div()
                .absolute()
                .top(px(thumb_top as f32))
                .left(px(3.5))
                .w(px(7.0))
                .h(px(geom.thumb_height as f32))
                .rounded(px(3.5))
                .bg(if dragging { active_bg } else { normal_bg })
                .when(!dragging, |el| {
                    el.group_hover("viewport-scrollbar", move |s| s.bg(hover_bg))
                });

            desk = desk.child(
                div()
                    .id("viewport-scrollbar")
                    .group("viewport-scrollbar")
                    .absolute()
                    .right_0()
                    .top_0()
                    .h_full()
                    .w(px(14.0))
                    .cursor_default()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let mouse_y = f32::from(ev.position.y);
                            let (vw, vh) = this.viewport_dimensions(window);
                            let Some(tab) = this.active_tab() else {
                                return;
                            };
                            let layout = tab.compute_layout(vw, vh);
                            let scroll_y = tab.view_state.scroll_offset;
                            let Some(geom) =
                                scrollbar_geometry(vh, layout.surface_height, scroll_y)
                            else {
                                return;
                            };
                            let track_top =
                                origin_cell.get() as f64 + SCROLLBAR_TRACK_INSET;
                            let local_y = mouse_y as f64 - track_top;
                            let on_thumb = local_y >= geom.thumb_top
                                && local_y <= geom.thumb_top + geom.thumb_height;
                            let start_scroll_y = if on_thumb {
                                scroll_y
                            } else {
                                // Track click: jump so the thumb centers on the click, then drag on.
                                let target = scroll_y_from_track_click(
                                    local_y,
                                    geom.track_height,
                                    geom.thumb_height,
                                    geom.max_scroll,
                                );
                                this.set_viewport_scroll_y(target, window, cx);
                                target
                            };
                            this.scrollbar_drag = Some(ScrollbarDrag {
                                start_mouse_y: mouse_y,
                                start_scroll_y,
                                track_height: geom.track_height,
                                thumb_height: geom.thumb_height,
                                max_scroll: geom.max_scroll,
                            });
                            cx.notify();
                        }),
                    )
                    .child(thumb),
            );
        }

        desk.into_any_element()
    }

    fn render_empty_state(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let z = self.ui_zoom();
        let recents: Vec<String> = self.recent_files.iter().take(8).cloned().collect();

        let mut card = div()
            .w(spx(480.0, z))
            .max_w_full()
            .p(spx(28.0, z))
            .rounded(spx(10.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .gap(spx(18.0, z))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(4.0, z))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.chrome_fg)
                            .child("SumatRustPDF"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted_fg)
                            .child("Open a PDF, EPUB, XPS/OXPS, CBZ/CBR, FB2, HTML, MHTML, CHM, TXT, or MOBI document to begin reading."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(spx(10.0, z))
                    .child(
                        div()
                            .id("empty-open-btn")
                            .h(spx(34.0, z))
                            .px(spx(16.0, z))
                            .rounded(spx(6.0, z))
                            .bg(t.accent)
                            .text_color(t.accent_fg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.open_file_dialog(window, cx);
                                }),
                            )
                            .child("Open Document (Ctrl+O)"),
                    )
                    .child(
                        div()
                            .id("empty-palette-btn")
                            .h(spx(34.0, z))
                            .px(spx(14.0, z))
                            .rounded(spx(6.0, z))
                            .bg(t.surface_elevated)
                            .border_1()
                            .border_color(t.hairline)
                            .text_color(t.chrome_fg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .hover(move |s| s.bg(t.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.open_palette(cx);
                                }),
                            )
                            .child("Command Palette (Ctrl+K)"),
                    ),
            );

        if !recents.is_empty() {
            let mut recent_list = div()
                .flex()
                .flex_col()
                .gap(spx(4.0, z))
                .pt(spx(8.0, z))
                .border_t_1()
                .border_color(t.hairline)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted_fg)
                        .pb(spx(4.0, z))
                        .child("Recent Documents"),
                );

            for (idx, path) in recents.into_iter().enumerate() {
                let name = Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&path)
                    .to_string();
                let dir = Path::new(&path)
                    .parent()
                    .and_then(|p| p.to_str())
                    .unwrap_or("")
                    .to_string();
                let open_path = path.clone();

                recent_list = recent_list.child(
                    div()
                        .id(("empty-recent", idx))
                        .px(spx(10.0, z))
                        .py(spx(6.0, z))
                        .rounded(spx(5.0, z))
                        .flex()
                        .flex_col()
                        .gap(spx(1.0, z))
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, window, cx| {
                                this.open_path(Path::new(&open_path), None, window, cx);
                            }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.chrome_fg)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(SharedString::from(name)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.muted_fg)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(SharedString::from(dir)),
                        ),
                );
            }

            card = card.child(recent_list);
        }

        div()
            .flex_1()
            .size_full()
            .bg(t.desk_bg)
            .flex()
            .items_center()
            .justify_center()
            .p(spx(24.0, z))
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_page_box_handles_all_rotations() {
        let size = PageSize::new(100.0, 200.0);
        let b = PageBox::new(10.0, 20.0, 30.0, 50.0);

        let (x, y, w, h) = transform_page_box(b, size, Rotation::Deg0, 2.0);
        assert_eq!((x, y, w, h), (20.0, 40.0, 40.0, 60.0));

        let (x, y, w, h) = transform_page_box(b, size, Rotation::Deg90, 1.0);
        assert_eq!((x, y, w, h), (150.0, 10.0, 30.0, 20.0));

        let (x, y, w, h) = transform_page_box(b, size, Rotation::Deg180, 1.0);
        assert_eq!((x, y, w, h), (70.0, 150.0, 20.0, 30.0));

        let (x, y, w, h) = transform_page_box(b, size, Rotation::Deg270, 1.0);
        assert_eq!((x, y, w, h), (20.0, 70.0, 30.0, 20.0));
    }

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn scrollbar_hidden_when_content_fits() {
        assert!(scrollbar_geometry(800.0, 800.0, 0.0).is_none());
        assert!(scrollbar_geometry(800.0, 801.5, 0.0).is_none());
        assert!(scrollbar_geometry(800.0, 0.0, 0.0).is_none());
        assert!(scrollbar_geometry(800.0, 5000.0, 0.0).is_some());
    }

    #[test]
    fn scrollbar_thumb_tracks_top_middle_and_bottom() {
        let top = scrollbar_geometry(800.0, 4000.0, 0.0).unwrap();
        assert!(approx(top.track_height, 784.0));
        assert!(approx(top.thumb_height, 784.0 * 0.2));
        assert!(approx(top.thumb_top, 0.0));
        assert!(approx(top.max_scroll, 3200.0));

        let mid = scrollbar_geometry(800.0, 4000.0, 1600.0).unwrap();
        assert!(approx(mid.thumb_top, mid.travel() / 2.0));

        let bottom = scrollbar_geometry(800.0, 4000.0, 3200.0).unwrap();
        assert!(approx(bottom.thumb_top + bottom.thumb_height, bottom.track_height));

        // Out-of-range offsets are clamped to the track ends.
        let over = scrollbar_geometry(800.0, 4000.0, 99999.0).unwrap();
        assert!(approx(over.thumb_top, over.travel()));
        let under = scrollbar_geometry(800.0, 4000.0, -50.0).unwrap();
        assert!(approx(under.thumb_top, 0.0));
    }

    #[test]
    fn scrollbar_thumb_has_minimum_size_on_long_documents() {
        let g = scrollbar_geometry(800.0, 1_000_000.0, 0.0).unwrap();
        assert!(approx(g.thumb_height, 28.0));
        // Tiny viewport: track never collapses below 40px and thumb never exceeds the track.
        let tiny = scrollbar_geometry(30.0, 100.0, 0.0).unwrap();
        assert!(approx(tiny.track_height, 40.0));
        assert!(tiny.thumb_height <= tiny.track_height);
    }

    #[test]
    fn thumb_drag_maps_pixels_to_scroll_and_clamps() {
        // travel = 600, max_scroll = 3000 -> 5 scroll px per track px.
        assert!(approx(scroll_y_from_thumb_drag(0.0, 0.0, 800.0, 200.0, 3000.0), 0.0));
        assert!(approx(scroll_y_from_thumb_drag(0.0, 300.0, 800.0, 200.0, 3000.0), 1500.0));
        assert!(approx(scroll_y_from_thumb_drag(0.0, 600.0, 800.0, 200.0, 3000.0), 3000.0));
        assert!(approx(scroll_y_from_thumb_drag(1500.0, -300.0, 800.0, 200.0, 3000.0), 0.0));
        assert!(approx(scroll_y_from_thumb_drag(1500.0, 5000.0, 800.0, 200.0, 3000.0), 3000.0));
        assert!(approx(scroll_y_from_thumb_drag(1500.0, -5000.0, 800.0, 200.0, 3000.0), 0.0));
        // Thumb fills the track: no travel, offset unchanged.
        assert!(approx(scroll_y_from_thumb_drag(10.0, 50.0, 800.0, 800.0, 3000.0), 10.0));
        assert!(approx(scroll_y_from_thumb_drag(10.0, 50.0, 800.0, 200.0, 0.0), 0.0));
    }

    #[test]
    fn track_click_centers_thumb_on_click() {
        // travel = 600, thumb 200 -> center offset 100.
        assert!(approx(scroll_y_from_track_click(100.0, 800.0, 200.0, 3000.0), 0.0));
        assert!(approx(scroll_y_from_track_click(400.0, 800.0, 200.0, 3000.0), 1500.0));
        assert!(approx(scroll_y_from_track_click(700.0, 800.0, 200.0, 3000.0), 3000.0));
        // Clicks in the end caps clamp.
        assert!(approx(scroll_y_from_track_click(-20.0, 800.0, 200.0, 3000.0), 0.0));
        assert!(approx(scroll_y_from_track_click(900.0, 800.0, 200.0, 3000.0), 3000.0));
        assert!(approx(scroll_y_from_track_click(400.0, 800.0, 200.0, 0.0), 0.0));
    }
}
