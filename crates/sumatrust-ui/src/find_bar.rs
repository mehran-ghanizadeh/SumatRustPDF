use crate::app::SumatRustApp;
use crate::icons;
use gpui::{div, prelude::*, px, AnyElement, Context, MouseButton, SharedString, Window};

impl SumatRustApp {
    pub(crate) fn render_find_bar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let (before, after) = self.find_input.display_parts(false);
        let is_empty = self.find_input.value.is_empty();

        let status: String = if self.find_searching {
            "Searching…".to_string()
        } else if is_empty {
            "".to_string()
        } else if let Some(tab) = self.active_tab() {
            let total = tab.search_matches.len();
            if total == 0 {
                "0 / 0".to_string()
            } else {
                let idx = tab.active_match_index.unwrap_or(0) + 1;
                format!("{idx} / {total}")
            }
        } else {
            "".to_string()
        };

        div()
            .id("find-bar")
            .h(px(38.0))
            .w_full()
            .bg(t.panel_bg)
            .border_b_1()
            .border_color(t.hairline)
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().text_xs().text_color(t.muted_fg).child("Find:"))
                    .child(
                        div()
                            .w(px(280.0))
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .bg(t.input_bg)
                            .border_1()
                            .border_color(t.accent)
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .when(is_empty, |el| {
                                el.child(
                                    div()
                                        .w(px(1.5))
                                        .h(px(13.0))
                                        .bg(t.accent),
                                )
                                .child(
                                    div()
                                        .text_color(t.muted_fg)
                                        .child("Type to search…"),
                                )
                            })
                            .when(!is_empty, |el| {
                                el.child(before)
                                    .child(div().w(px(1.5)).h(px(13.0)).bg(t.accent))
                                    .child(after)
                            }),
                    )
                    .child(
                        div()
                            .min_w(px(58.0))
                            .text_xs()
                            .text_color(t.muted_fg)
                            .child(SharedString::from(status)),
                    )
                    .child(
                        div()
                            .id("find-prev")
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .bg(t.surface_elevated)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .hover(move |s| s.bg(t.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.prev_search_match(window, cx);
                                }),
                            )
                            .gap(px(4.0))
                            .child(icons::icon(icons::CHEVRON_UP, px(14.0), t.chrome_fg))
                            .child("Prev"),
                    )
                    .child(
                        div()
                            .id("find-next")
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .bg(t.surface_elevated)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .hover(move |s| s.bg(t.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.next_search_match(window, cx);
                                }),
                            )
                            .gap(px(4.0))
                            .child(icons::icon(icons::CHEVRON_DOWN, px(14.0), t.chrome_fg))
                            .child("Next"),
                    ),
            )
            .child(
                div()
                    .id("find-close")
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.muted_fg)
                    .hover(move |s| s.bg(t.hover_bg).text_color(t.chrome_fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.close_find_bar(cx);
                        }),
                    )
                    .child("✕"),
            )
            .into_any_element()
    }
}
