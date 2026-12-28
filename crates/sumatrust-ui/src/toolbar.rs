use crate::spx;
use crate::app::SumatRustApp;
use crate::icons;
use crate::tabs::SidebarMode;
use gpui::Hsla;
use gpui::{deferred, div, prelude::*, AnyElement, Context, MouseButton, SharedString, Window};
use sumatrust_core::model::{ViewMode, ZoomMode};

impl SumatRustApp {
    pub(crate) fn render_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let has_tab = self.active_tab().is_some();
        let (vw, vh) = self.viewport_dimensions(window);

        let (page_label, zoom_label, view_mode) = if let Some(tab) = self.active_tab() {
            let scale = tab.current_scale(vw, vh);
            let pct = (scale * 100.0).round() as i32;
            let zlabel = match tab.view_state.zoom_mode {
                ZoomMode::FitWidth => format!("Fit Width ({pct}%)"),
                ZoomMode::FitPage => format!("Fit Page ({pct}%)"),
                ZoomMode::ActualSize => "100%".to_string(),
                ZoomMode::Custom => format!("{pct}%"),
            };
            let plabel = format!("{} / {}", tab.view_state.current_page + 1, tab.page_count.max(1));
            (plabel, zlabel, tab.view_state.view_mode)
        } else {
            ("— / —".to_string(), "100%".to_string(), ViewMode::Continuous)
        };

        let sidebar_mode = self.sidebar_mode;
        let z = self.ui_zoom();
        let page_editing = self.page_jump_editing;
        let (jump_before, jump_after) = self.page_jump_input.display_parts(false);

        let sep = || {
            div()
                .w(spx(1.0, z))
                .h(spx(18.0, z))
                .mx(spx(4.0, z))
                .bg(t.hairline)
        };

        let icon_btn = |id: &'static str, ic: &'static str, label: &'static str, enabled: bool| {
            let color: Hsla = if enabled { t.chrome_fg } else { t.muted_fg };
            div()
                .id(id)
                .h(spx(26.0, z))
                .pl(spx(7.0, z))
                .pr(spx(9.0, z))
                .rounded(spx(4.0, z))
                .flex()
                .items_center()
                .justify_center()
                .gap(spx(6.0, z))
                .text_xs()
                .text_color(color)
                .when(enabled, |el| {
                    el.cursor_pointer().hover(move |s| s.bg(t.hover_bg))
                })
                .child(icons::icon(ic, spx(16.0, z), color))
                .child(label)
        };

        let chevron_btn = |id: &'static str, ic: &'static str, enabled: bool| {
            let color: Hsla = if enabled { t.chrome_fg } else { t.muted_fg };
            div()
                .id(id)
                .w(spx(28.0, z))
                .h(spx(26.0, z))
                .rounded(spx(4.0, z))
                .flex()
                .items_center()
                .justify_center()
                .when(enabled, |el| {
                    el.cursor_pointer().hover(move |s| s.bg(t.hover_bg))
                })
                .child(icons::icon(ic, spx(17.0, z), color))
        };

        let page_widget: AnyElement = if page_editing && has_tab {
            div()
                .id("toolbar-page-input")
                .h(spx(26.0, z))
                .min_w(spx(64.0, z))
                .px(spx(8.0, z))
                .rounded(spx(4.0, z))
                .bg(t.input_bg)
                .border_1()
                .border_color(t.accent)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(t.chrome_fg)
                .child(jump_before)
                .child(div().w(spx(1.5, z)).h(spx(13.0, z)).bg(t.accent))
                .child(jump_after)
                .into_any_element()
        } else {
            div()
                .id("toolbar-page-indicator")
                .h(spx(26.0, z))
                .min_w(spx(64.0, z))
                .px(spx(8.0, z))
                .rounded(spx(4.0, z))
                .bg(t.input_bg)
                .border_1()
                .border_color(t.hairline)
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(if has_tab { t.chrome_fg } else { t.muted_fg })
                .when(has_tab, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.border_color(t.accent))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev, _window, cx| {
                                this.begin_page_jump(cx);
                            }),
                        )
                })
                .child(SharedString::from(page_label))
                .into_any_element()
        };

        let panel_pill = |id: &'static str, label: &'static str, active: bool| {
            div()
                .id(id)
                .h(spx(24.0, z))
                .px(spx(8.0, z))
                .rounded(spx(4.0, z))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .cursor_pointer()
                .bg(if active { t.accent } else { gpui::rgba(0x00000000).into() })
                .text_color(if active { t.accent_fg } else { t.chrome_fg })
                .when(!active, |el| el.hover(move |s| s.bg(t.hover_bg)))
                .child(label)
        };

        let left_group = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(spx(2.0, z))
            .child(icon_btn("tb-open", icons::FOLDER_OPEN, "Open", true).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.open_file_dialog(window, cx);
                }),
            ))
            .child(icon_btn("tb-print", icons::PRINTER, "Print", has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    if this.active_tab().is_some() {
                        this.print_active_document(cx);
                    }
                }),
            ))
            .child(sep())
            .child(chevron_btn("tb-prev", icons::CHEVRON_LEFT, has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.prev_page(window, cx);
                }),
            ))
            .child(page_widget)
            .child(chevron_btn("tb-next", icons::CHEVRON_RIGHT, has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.next_page(window, cx);
                }),
            ))
            .child(sep())
            .child(chevron_btn("tb-zoom-out", icons::MINUS, has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.zoom_out(window, cx);
                }),
            ))
            .child(
                div()
                    .flex_none()
                    .child(
                    div()
                        .id("tb-zoom-selector")
                        .h(spx(26.0, z))
                        .min_w(spx(110.0, z))
                        .px(spx(8.0, z))
                        .rounded(spx(4.0, z))
                        .bg(t.input_bg)
                        .border_1()
                        .border_color(if self.zoom_menu_open {
                            t.accent
                        } else {
                            t.hairline
                        })
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spx(6.0, z))
                        .text_xs()
                        .text_color(if has_tab { t.chrome_fg } else { t.muted_fg })
                        .when(has_tab, |el| {
                            el.cursor_pointer()
                                .hover(move |s| s.border_color(t.accent))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _window, cx| {
                                        let was = this.zoom_menu_open;
                                        this.close_overlays();
                                        this.zoom_menu_open = !was;
                                        cx.notify();
                                    }),
                                )
                        })
                        .child(SharedString::from(zoom_label))
                        .child(icons::icon(
                            icons::CHEVRON_DOWN,
                            spx(14.0, z),
                            if has_tab { t.chrome_fg } else { t.muted_fg },
                        )),
           
                    )
                    .when(self.zoom_menu_open, |el| {
                        el.child(deferred(
                            div()
                                .absolute()
                                .top_full()
                                .left_0()
                                .pt(spx(4.0, z))
                                .child(self.render_zoom_menu(cx)),
                        ))
                    }),
            )
            .child(chevron_btn("tb-zoom-in", icons::PLUS, has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.zoom_in(window, cx);
                }),
            ))
            .child(sep())
            .child(chevron_btn("tb-rot-ccw", icons::ROTATE_CCW, has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.rotate_ccw(window, cx);
                }),
            ))
            .child(chevron_btn("tb-rot-cw", icons::ROTATE_CW, has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.rotate_cw(window, cx);
                }),
            ))
            .child(sep())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(2.0, z))
                    .p(spx(2.0, z))
                    .rounded(spx(5.0, z))
                    .bg(t.input_bg)
                    .border_1()
                    .border_color(t.hairline)
                    .when(!has_tab, |el| el.opacity(0.5))
                    .child(
                        panel_pill(
                            "tb-view-continuous",
                            "Continuous",
                            view_mode == ViewMode::Continuous,
                        )
                        .when(has_tab, |el| {
                            el.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    if this
                                        .active_tab()
                                        .is_some_and(|t| t.view_state.view_mode != ViewMode::Continuous)
                                    {
                                        this.toggle_view_mode(window, cx);
                                    }
                                }),
                            )
                        }),
                    )
                    .child(
                        panel_pill(
                            "tb-view-single",
                            "Single",
                            view_mode == ViewMode::SinglePage,
                        )
                        .when(has_tab, |el| {
                            el.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    if this
                                        .active_tab()
                                        .is_some_and(|t| t.view_state.view_mode != ViewMode::SinglePage)
                                    {
                                        this.toggle_view_mode(window, cx);
                                    }
                                }),
                            )
                        }),
                    ),
            )
            .child(icon_btn("tb-find", icons::SEARCH, "Find", has_tab).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    if this.active_tab().is_some() {
                        this.open_find_bar(cx);
                    }
                }),
            ))
            .child(icon_btn("tb-settings", icons::SETTINGS, "Settings", true).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.close_overlays();
                    this.settings_open = true;
                    cx.notify();
                }),
            ));


        let right_group = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(spx(4.0, z))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(2.0, z))
                    .p(spx(2.0, z))
                    .rounded(spx(5.0, z))
                    .bg(t.input_bg)
                    .border_1()
                    .border_color(t.hairline)
                    .child(
                        panel_pill("tb-panel-toc", "Contents", sidebar_mode == SidebarMode::Contents)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.set_sidebar_mode(SidebarMode::Contents, window, cx);
                                }),
                            ),
                    )
                    .child(
                        panel_pill(
                            "tb-panel-thumbs",
                            "Thumbnails",
                            sidebar_mode == SidebarMode::Thumbnails,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev, window, cx| {
                                this.set_sidebar_mode(SidebarMode::Thumbnails, window, cx);
                            }),
                        ),
                    )
                    .child(
                        panel_pill("tb-panel-hide", "Hide", sidebar_mode == SidebarMode::Hidden)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.set_sidebar_mode(SidebarMode::Hidden, window, cx);
                                }),
                            ),
                    ),
            );

        div()
            .id("main-toolbar")
            .h(spx(38.0, z))
            .w_full()
            .overflow_x_scroll()
            .bg(t.window_bg)
            .border_b_1()
            .border_color(t.hairline)
            .px(spx(8.0, z))
            .flex()
            .items_center()
            .justify_between()
            .child(left_group)
            .child(right_group)
            .into_any_element()
    }
}
