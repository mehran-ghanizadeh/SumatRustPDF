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
        let width = self.sidebar_width;
        let mode = self.sidebar_mode;
        let render_mode = self.settings.page_theme;
        let sidebar_h = (f32::from(window.viewport_size().height) as f64 - 110.0).max(200.0);

        let header_title = match mode {
            SidebarMode::Contents => "Contents",
            SidebarMode::Thumbnails => "Thumbnails",
            SidebarMode::Hidden => "",
        };

        // Ensure thumbnails for visible sidebar range are scheduled
        if mode == SidebarMode::Thumbnails {
            if let Some(tab) = self.active_tab() {
                let first = (tab.sidebar_scroll_y / THUMB_ITEM_HEIGHT).floor().max(0.0) as usize;
                let count = (sidebar_h / THUMB_ITEM_HEIGHT).ceil() as usize + 2;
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
                        .p(px(16.0))
                        .text_xs()
                        .text_color(t.muted_fg)
                        .child("No table of contents")
                        .into_any_element()
                } else {
                    let first = (scroll_y / OUTLINE_ROW_HEIGHT).floor().max(0.0) as usize;
                    let visible_count = (sidebar_h / OUTLINE_ROW_HEIGHT).ceil() as usize + 2;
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
                                let total_h = tab.flattened_outline().len() as f64 * OUTLINE_ROW_HEIGHT;
                                let max_scroll = (total_h - sidebar_h).max(0.0);
                                tab.sidebar_scroll_y = (tab.sidebar_scroll_y - dy).clamp(0.0, max_scroll);
                                cx.notify();
                            }
                        }));

                    for (idx, row) in rows.iter().enumerate().take(end).skip(first) {
                        let top = idx as f64 * OUTLINE_ROW_HEIGHT - scroll_y;
                        let indent = (row.depth as f32 * 14.0).min(84.0) + 8.0;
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
                                .h(px(OUTLINE_ROW_HEIGHT as f32))
                                .when(rtl, |el| el.flex_row_reverse().pr(px(indent)).pl(px(8.0)))
                                .when(!rtl, |el| el.pl(px(indent)).pr(px(8.0)))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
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
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(t.chrome_fg)
                                        .rounded(px(3.0))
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
                                        .child(icons::icon(caret, px(14.0), t.chrome_fg))
                                        .into_any_element()
                                } else {
                                    div().w(px(18.0)).into_any_element()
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
                    let first = (tab.sidebar_scroll_y / THUMB_ITEM_HEIGHT).floor().max(0.0) as usize;
                    let visible_count = (sidebar_h / THUMB_ITEM_HEIGHT).ceil() as usize + 2;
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
                let thumb_h = 148.0f32;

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
                            let total_h = page_count as f64 * THUMB_ITEM_HEIGHT + 16.0;
                            let max_scroll = (total_h - sidebar_h).max(0.0);
                            tab.sidebar_scroll_y = (tab.sidebar_scroll_y - dy).clamp(0.0, max_scroll);
                            cx.notify();
                        }
                    }));

                for (page_idx, thumb_img) in thumbs {
                    let top = page_idx as f64 * THUMB_ITEM_HEIGHT + 10.0 - scroll_y;
                    let is_active = page_idx == current_page;
                    let page_num = SharedString::from(format!("{}", page_idx + 1));

                    list = list.child(
                        div()
                            .id(("thumb-item", page_idx))
                            .absolute()
                            .top(px(top as f32))
                            .left(px(0.0))
                            .w_full()
                            .h(px(THUMB_ITEM_HEIGHT as f32))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(5.0))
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
                                    .rounded(px(3.0))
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
                    .h(px(32.0))
                    .w_full()
                    .px(px(10.0))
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
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(3.0))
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
            .w(px(4.0))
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
