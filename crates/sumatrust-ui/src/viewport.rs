use crate::app::SumatRustApp;
use crate::tabs::PageRenderKey;
use gpui::{
    div, img, prelude::*, px, rgb, AnyElement, Context, FontWeight, ImageSource, MouseButton,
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

        // Minimal vertical scrollbar indicator when surface overflows viewport
        if layout.surface_height > vh + 2.0 {
            let track_h = (vh - 16.0).max(40.0);
            let thumb_h = ((vh / layout.surface_height) * track_h).clamp(28.0, track_h);
            let ratio = (scroll_y / (layout.surface_height - vh).max(1.0)).clamp(0.0, 1.0);
            let thumb_top = 8.0 + ratio * (track_h - thumb_h);

            desk = desk.child(
                div()
                    .absolute()
                    .right(px(4.0))
                    .top(px(thumb_top as f32))
                    .w(px(6.0))
                    .h(px(thumb_h as f32))
                    .rounded(px(3.0))
                    .bg(t.muted_fg.opacity(0.45)),
            );
        }

        desk.into_any_element()
    }

    fn render_empty_state(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let recents: Vec<String> = self.recent_files.iter().take(8).cloned().collect();

        let mut card = div()
            .w(px(480.0))
            .p(px(28.0))
            .rounded(px(10.0))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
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
                            .child("Open a PDF, EPUB, XPS/OXPS, CBZ, FB2, HTML, MHTML, CHM, or TXT document to begin reading."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("empty-open-btn")
                            .h(px(34.0))
                            .px(px(16.0))
                            .rounded(px(6.0))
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
                            .h(px(34.0))
                            .px(px(14.0))
                            .rounded(px(6.0))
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
                .gap(px(4.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(t.hairline)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted_fg)
                        .pb(px(4.0))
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
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(5.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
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
            .p(px(24.0))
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
}
