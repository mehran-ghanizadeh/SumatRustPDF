use crate::spx;
use crate::app::SumatRustApp;
use crate::icons;
use gpui::{
    div, prelude::*, AnyElement, Context, FontWeight, MouseButton, SharedString, Window,
    WindowControlArea,
};

impl SumatRustApp {
    pub(crate) fn render_titlebar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let active_idx = self.active_tab;
        let is_maximized = window.is_maximized();
        let is_embedded = self.is_embedded();
        let hamburger_open = self.hamburger_open;
        let z = self.ui_zoom();

        let mut tab_strip = div()
            .flex_1()
            .h_full()
            .flex()
            .gap(spx(2.0, z))
            .overflow_hidden()
            // Tabs sit on the bottom edge; with no tabs the brand text is centered instead.
            .when(!self.tabs.is_empty(), |el| {
                el.items_end().pt(spx(4.0, z)).px(spx(4.0, z))
            })
            .when(self.tabs.is_empty(), |el| el.items_center());

        for (idx, tab) in self.tabs.iter().enumerate() {
            let is_active = active_idx == Some(idx);
            let title: SharedString = tab.title.clone().into();
            let tab_bg = if is_active {
                t.accent
            } else {
                t.tab_inactive_bg
            };
            let tab_fg = if is_active { t.accent_fg } else { t.chrome_fg };

            tab_strip = tab_strip.child(
                div()
                    .id(("tab", tab.id))
                    .h(spx(30.0, z))
                    .max_w(spx(220.0, z))
                    .min_w(spx(96.0, z))
                    .px(spx(10.0, z))
                    .rounded_t(spx(4.0, z))
                    .bg(tab_bg)
                    .text_color(tab_fg)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(6.0, z))
                    .cursor_pointer()
                    .when(!is_active, |el| el.hover(move |s| s.bg(t.hover_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, window, cx| {
                            this.select_tab(idx, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _ev, window, cx| {
                            this.close_tab(idx, window, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_xs()
                            .when(is_active, |el| el.font_weight(FontWeight::SEMIBOLD))
                            .child(title),
                    )
                    .child(
                        div()
                            .id(("tab-close", tab.id))
                            .w(spx(18.0, z))
                            .h(spx(18.0, z))
                            .rounded(spx(3.0, z))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .hover(|s| s.bg(gpui::rgba(0x00000033)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(idx, window, cx);
                                }),
                            )
                            .child("×"),
                    ),
            );
        }

        // Remaining draggable area in the titlebar (non-draggable when embedded in Visual Studio)
        tab_strip = tab_strip.child(
            div()
                .flex_1()
                .h_full()
                .min_w(spx(48.0, z))
                .when(!is_embedded, |el| el.window_control_area(WindowControlArea::Drag))
                .flex()
                .items_center()
                .when(!self.tabs.is_empty(), |el| el.px(spx(10.0, z)))
                // Brand text sits snug beside the hamburger button.
                .when(self.tabs.is_empty(), |el| el.pl(spx(6.0, z)).pr(spx(10.0, z)))
                .when(self.tabs.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .text_size(spx(16.0, z))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().text_color(t.chrome_fg).child("Sumat"))
                            .child(div().text_color(t.accent).child("Rust"))
                            .child(div().text_color(t.chrome_fg).child("PDF")),
                    )
                }),
        );

        let bar = div()
            .h(spx(36.0, z))
            .w_full()
            .bg(t.title_bg)
            .flex()
            .items_center()
            .justify_between()
            // Left hamburger button
            .child(
                div()
                    .id("titlebar-hamburger")
                    .w(spx(40.0, z))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(t.chrome_fg)
                    .when(hamburger_open, |el| el.bg(t.hover_bg))
                    .hover(move |s| s.bg(t.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.toggle_hamburger(cx);
                        }),
                    )
                    .child("☰"),
            )
            // Center tab strip + drag space
            .child(tab_strip)
            // Right caption buttons: About, Minimize, Maximize/Restore, Close
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("caption-commands")
                            .h(spx(24.0, z))
                            .px(spx(8.0, z))
                            .mr(spx(4.0, z))
                            .rounded(spx(4.0, z))
                            .flex()
                            .items_center()
                            .gap(spx(6.0, z))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.muted_fg)
                            .hover(move |s| s.bg(t.hover_bg).text_color(t.chrome_fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    cx.stop_propagation();
                                    this.open_palette(cx);
                                }),
                            )
                            .child("Commands")
                            .child(
                                div()
                                    .px(spx(4.0, z))
                                    .py(spx(1.0, z))
                                    .rounded(spx(3.0, z))
                                    .bg(t.surface_elevated)
                                    .text_color(t.chrome_fg)
                                    .child("Ctrl+K"),
                            ),
                    )
                    .when(crate::settings::show_titlebar_about(is_embedded), |el| {
                      el.child(
                        div()
                            .id("caption-about")
                            .w(spx(38.0, z))
                            .h_full()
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
                                    this.close_overlays();
                                    this.about_open = true;
                                    cx.notify();
                                }),
                            )
                            .child(icons::icon(icons::INFO_SQUARE, spx(15.0, z), t.chrome_fg)),
                      )
                    })
                    .when(!is_embedded, |el| {
                        el.child(
                            div()
                                .id("caption-min")
                            .w(spx(42.0, z))
                            .h_full()
                            .window_control_area(WindowControlArea::Min)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .hover(move |s| s.bg(t.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_this, _ev, window, _cx| {
                                    window.minimize_window();
                                }),
                            )
                            .child(icons::icon(icons::WINDOW_MINIMIZE, spx(16.0, z), t.chrome_fg)),
                    )
                    .child(
                        div()
                            .id("caption-max")
                            .w(spx(42.0, z))
                            .h_full()
                            .window_control_area(WindowControlArea::Max)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .hover(move |s| s.bg(t.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_this, _ev, window, _cx| {
                                    window.zoom_window();
                                }),
                            )
                            .child(icons::icon(
                                if is_maximized {
                                    icons::WINDOW_RESTORE
                                } else {
                                    icons::WINDOW_MAXIMIZE
                                },
                                spx(16.0, z),
                                t.chrome_fg,
                            )),
                    )
                    .child(
                        div()
                            .id("caption-close")
                            .w(spx(44.0, z))
                            .h_full()
                            .window_control_area(WindowControlArea::Close)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .hover(move |s| s.bg(t.danger).text_color(gpui::rgb(0xFFFFFF)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, _cx| {
                                    this.save_all_sessions();
                                    window.remove_window();
                                }),
                            )
                            .child(icons::icon(icons::WINDOW_CLOSE, spx(16.0, z), t.chrome_fg)),
                        )
                    }),
            );

        let accent_line = if !self.tabs.is_empty() {
            div().h(spx(2.0, z)).w_full().bg(t.accent)
        } else {
            div().h(spx(1.0, z)).w_full().bg(t.hairline)
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(accent_line)
            .into_any_element()
    }
}
