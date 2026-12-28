use crate::spx;
use crate::app::SumatRustApp;
use crate::icons;
use gpui::{div, prelude::*, AnyElement, Context, MouseButton, SharedString, Window};

impl SumatRustApp {
    pub(crate) fn render_find_bar(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let z = self.ui_zoom();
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
            .h(spx(38.0, z))
            .w_full()
            .bg(t.panel_bg)
            .border_b_1()
            .border_color(t.hairline)
            .px(spx(12.0, z))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(8.0, z))
                    .child(div().text_xs().text_color(t.muted_fg).child("Find:"))
                    .child(
                        div()
                            .w(spx(280.0, z))
                            .h(spx(26.0, z))
                            .px(spx(8.0, z))
                            .rounded(spx(4.0, z))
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
                                        .w(spx(1.5, z))
                                        .h(spx(13.0, z))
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
                                    .child(div().w(spx(1.5, z)).h(spx(13.0, z)).bg(t.accent))
                                    .child(after)
                            }),
                    )
                    .child(
                        div()
                            .min_w(spx(58.0, z))
                            .text_xs()
                            .text_color(t.muted_fg)
                            .child(SharedString::from(status)),
                    )
                    .child(
                        div()
                            .id("find-prev")
                            .h(spx(24.0, z))
                            .px(spx(8.0, z))
                            .rounded(spx(4.0, z))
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
                            .gap(spx(4.0, z))
                            .child(icons::icon(icons::CHEVRON_UP, spx(14.0, z), t.chrome_fg))
                            .child("Prev"),
                    )
                    .child(
                        div()
                            .id("find-next")
                            .h(spx(24.0, z))
                            .px(spx(8.0, z))
                            .rounded(spx(4.0, z))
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
                            .gap(spx(4.0, z))
                            .child(icons::icon(icons::CHEVRON_DOWN, spx(14.0, z), t.chrome_fg))
                            .child("Next"),
                    ),
            )
            .child(
                div()
                    .id("find-close")
                    .w(spx(24.0, z))
                    .h(spx(24.0, z))
                    .rounded(spx(4.0, z))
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
