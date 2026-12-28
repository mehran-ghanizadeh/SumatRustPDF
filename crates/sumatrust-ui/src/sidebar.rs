use crate::spx;
use crate::app::SumatRustApp;
use crate::icons;
use crate::tabs::{SidebarMode, is_outline_rtl};
use gpui::{
    div, img, prelude::*, px, rgb, AnyElement, Context, FontWeight, ImageSource, MouseButton,
    ObjectFit, ScrollDelta, SharedString, Window,
};
use sumatrust_core::color::background_rgb;

const THUMB_ITEM_HEIGHT: f64 = 186.0;
const OUTLINE_ROW_HEIGHT: f64 = 28.0;

impl SumatRustApp {
    pub(crate) fn render_sidebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.sidebar_mode == SidebarMode::Hidden || self.active_tab().is_none() {
            return None;
        }

        let t = self.theme;
        let z = self.ui_zoom();
        let width = self.sidebar_width;
        let mode = self.sidebar_mode;
        let render_mode = self.settings.page_theme;
        // Titlebar + accent line + toolbar (+ find bar) plus the sidebar header, all scaled by UI zoom.
        let accent = if self.tabs.is_empty() { 1.0 } else { 2.0 };
        let chrome_h = (36.0 + accent + self.toolbar_height_px(z as f64) + if self.find_open { 38.0 } else { 0.0 } + 32.0) * z as f64;
        let sidebar_h = (f32::from(window.viewport_size().height) as f64 - chrome_h).max(120.0);
        let outline_row_h = OUTLINE_ROW_HEIGHT * z as f64;
        let thumb_item_h = THUMB_ITEM_HEIGHT * z as f64;

        let header_title = match mode {
            SidebarMode::Contents => "Contents",
            SidebarMode::Thumbnails => "Thumbnails",
            SidebarMode::Hidden => "",
        };

        // Ensure thumbnails for visible sidebar range are scheduled
        if mode == SidebarMode::Thumbnails {
            if let Some(tab) = self.active_tab() {
                let first = (tab.sidebar_scroll_y / thumb_item_h).floor().max(0.0) as usize;
                let count = (sidebar_h / thumb_item_h).ceil() as usize + 2;
                let last = (first + count).min(tab.page_count.saturating_sub(1));
                if tab.page_count > 0 {
                    let tab_id = tab.id;
                    for p in first..=last {
                        self.ensure_thumbnail_rendered(tab_id, p, cx);
                    }
                }
            }
        }

        let body: AnyElement = match mode {
            SidebarMode::Contents => {
                let (rows, scroll_y, current_page, rtl) = if let Some(tab) = self.active_tab() {
                    (
                        tab.flattened_outline(),
                        tab.sidebar_scroll_y,
                        tab.view_state.current_page,
                        is_outline_rtl(&tab.outline),
                    )
                } else {
                    (Vec::new(), 0.0, 0, false)
                };

                if rows.is_empty() {
                    div()
                        .flex_1()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(spx(16.0, z))
                        .text_xs()
                        .text_color(t.muted_fg)
                        .child("No table of contents")
                        .into_any_element()
                } else {
                    let first = (scroll_y / outline_row_h).floor().max(0.0) as usize;
                    let visible_count = (sidebar_h / outline_row_h).ceil() as usize + 2;
                    let end = (first + visible_count).min(rows.len());

                    let mut list = div()
                        .relative()
                        .flex_1()
                        .w_full()
                        .overflow_hidden()
                        .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _window, cx| {
                if this.has_open_overlay() {
                    // A menu, dropdown, palette, or modal is open: ignore wheel and Ctrl+wheel.
                    cx.stop_propagation();
                    return;
                }
                            let dy = match ev.delta {
                                ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
                                ScrollDelta::Lines(l) => l.y as f64 * 36.0,
                            };
                            if let Some(tab) = this.active_tab_mut() {
                                let total_h = tab.flattened_outline().len() as f64 * outline_row_h;
                                let max_scroll = (total_h - sidebar_h).max(0.0);
                                tab.sidebar_scroll_y = (tab.sidebar_scroll_y - dy).clamp(0.0, max_scroll);
                                cx.notify();
                            }
                        }));

                    for (idx, row) in rows.iter().enumerate().take(end).skip(first) {
                        let top = idx as f64 * outline_row_h - scroll_y;
                        let indent = ((row.depth as f32 * 14.0).min(84.0) + 8.0) * z;
                        let is_active = row.page == Some(current_page);
                        let key_clone = row.key.clone();
                        let target_page = row.page;
                        let title: SharedString = row.title.clone().into();

                        list = list.child(
                            div()
                                .id(("outline-row", idx))
                                .absolute()
                                .top(px(top as f32))
                                .left(px(0.0))
                                .w_full()
                                .h(px(outline_row_h as f32))
                                .when(rtl, |el| el.flex_row_reverse().pr(px(indent)).pl(spx(8.0, z)))
                                .when(!rtl, |el| el.pl(px(indent)).pr(spx(8.0, z)))
                                .flex()
                                .items_center()
                                .gap(spx(4.0, z))
                                .cursor_pointer()
                                .when(is_active, |el| {
                                    let el = el.bg(t.surface_elevated).border_color(t.accent);
                                    if rtl { el.border_r_2() } else { el.border_l_2() }
                                })
                                .hover(move |s| s.bg(t.hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, window, cx| {
                                        if let Some(p) = target_page {
                                            this.go_to_page(p, window, cx);
                                        }
                                    }),
                                )
                                .child(if row.has_children {
                                    let caret = if row.expanded {
                                        icons::CHEVRON_DOWN
                                    } else if rtl {
                                        icons::CHEVRON_LEFT
                                    } else {
                                        icons::CHEVRON_RIGHT
                                    };
                                    div()
                                        .id(("outline-toggle", idx))
                                        .w(spx(18.0, z))
                                        .h(spx(18.0, z))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(t.chrome_fg)
                                        .rounded(spx(3.0, z))
                                        .hover(move |s| s.bg(t.hover_bg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _ev, _window, cx| {
                                                cx.stop_propagation();
                                                if let Some(tab) = this.active_tab_mut() {
                                                    tab.toggle_outline_node(&key_clone);
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .child(icons::icon(caret, spx(14.0, z), t.chrome_fg))
                                        .into_any_element()
                                } else {
                                    div().w(spx(18.0, z)).into_any_element()
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_xs()
                                        .text_color(if is_active {
                                            t.chrome_fg
                                        } else {
                                            t.muted_fg
                                        })
                                        .when(is_active, |el| el.font_weight(FontWeight::SEMIBOLD))
                                        .when(rtl, |el| el.text_right())
                                        .child(title),
                                ),
                        );
                    }

                    list.into_any_element()
                }
            }
            SidebarMode::Thumbnails => {
                let (page_count, scroll_y, current_page, thumbs) = if let Some(tab) = self.active_tab()
                {
                    let first = (tab.sidebar_scroll_y / thumb_item_h).floor().max(0.0) as usize;
                    let visible_count = (sidebar_h / thumb_item_h).ceil() as usize + 2;
                    let end = (first + visible_count).min(tab.page_count);
                    let mut slice = Vec::new();
                    for p in first..end {
                        let img = tab.thumbnails.get(&(p, render_mode)).cloned();
                        slice.push((p, img));
                    }
                    (tab.page_count, tab.sidebar_scroll_y, tab.view_state.current_page, slice)
                } else {
                    (0, 0.0, 0, Vec::new())
                };

                let page_bg = rgb(background_rgb(render_mode).to_u32());
                let thumb_w = (width - 40.0).clamp(90.0, 220.0);
                let thumb_h = 148.0f32 * z;

                let mut list = div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _window, cx| {
                if this.has_open_overlay() {
                    // A menu, dropdown, palette, or modal is open: ignore wheel and Ctrl+wheel.
                    cx.stop_propagation();
                    return;
                }
                        let dy = match ev.delta {
                            ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
                            ScrollDelta::Lines(l) => l.y as f64 * 48.0,
                        };
                        if let Some(tab) = this.active_tab_mut() {
                            let total_h = page_count as f64 * thumb_item_h + 16.0 * z as f64;
                            let max_scroll = (total_h - sidebar_h).max(0.0);
                            tab.sidebar_scroll_y = (tab.sidebar_scroll_y - dy).clamp(0.0, max_scroll);
                            cx.notify();
                        }
                    }));

                for (page_idx, thumb_img) in thumbs {
                    let top = page_idx as f64 * thumb_item_h + 10.0 * z as f64 - scroll_y;
                    let is_active = page_idx == current_page;
                    let page_num = SharedString::from(format!("{}", page_idx + 1));

                    list = list.child(
                        div()
                            .id(("thumb-item", page_idx))
                            .absolute()
                            .top(px(top as f32))
                            .left(px(0.0))
                            .w_full()
                            .h(px(thumb_item_h as f32))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(spx(5.0, z))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, window, cx| {
                                    this.go_to_page(page_idx, window, cx);
                                }),
                            )
                            .child(
                                div()
                                    .w(px(thumb_w))
                                    .h(px(thumb_h))
                                    .bg(page_bg)
                                    .rounded(spx(3.0, z))
                                    .overflow_hidden()
                                    .border_2()
                                    .border_color(if is_active { t.accent } else { t.hairline })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(if let Some(image) = thumb_img {
                                        img(ImageSource::Render(image))
                                            .object_fit(ObjectFit::Contain)
                                            .size_full()
                                            .into_any_element()
                                    } else {
                                        div()
                                            .text_xs()
                                            .text_color(t.muted_fg)
                                            .child("…")
                                            .into_any_element()
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if is_active { t.chrome_fg } else { t.muted_fg })
                                    .when(is_active, |el| el.font_weight(FontWeight::SEMIBOLD))
                                    .child(page_num),
                            ),
                    );
                }

                list.into_any_element()
            }
            SidebarMode::Hidden => div().into_any_element(),
        };

        let panel = div()
            .w(px(width))
            .h_full()
            .bg(t.sidebar_bg)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(spx(32.0, z))
                    .w_full()
                    .px(spx(10.0, z))
                    .border_b_1()
                    .border_color(t.hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.chrome_fg)
                            .child(header_title),
                    )
                    .child(
                        div()
                            .id("sidebar-close")
                            .w(spx(20.0, z))
                            .h(spx(20.0, z))
                            .rounded(spx(3.0, z))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.muted_fg)
                            .hover(move |s| s.bg(t.hover_bg).text_color(t.chrome_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.set_sidebar_mode(SidebarMode::Hidden, window, cx);
                                }),
                            )
                            .child("×"),
                    ),
            )
            .child(body);

        // 4px resize splitter handle on the right edge
        let splitter = div()
            .id("sidebar-resizer")
            .w(spx(4.0, z))
            .h_full()
            .bg(t.hairline)
            .cursor_col_resize()
            .hover(move |s| s.bg(t.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.resizing_sidebar = true;
                    cx.notify();
                }),
            );

        Some(
            div()
                .h_full()
                .flex()
                .flex_row()
                .child(panel)
                .child(splitter)
                .into_any_element(),
        )
    }
}
