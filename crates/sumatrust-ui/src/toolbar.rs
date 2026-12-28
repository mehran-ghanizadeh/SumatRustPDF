use crate::spx;
use crate::app::SumatRustApp;
use crate::icons;
use crate::tabs::SidebarMode;
use gpui::Hsla;
use crate::theme::Theme;
use gpui::{
    canvas, deferred, div, prelude::*, AnyElement, Context, IntoElement, MouseButton,
    Render, SharedString, Window,
};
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
        let win_w = f32::from(window.viewport_size().width);
        let compact_labels = toolbar_compact_labels(win_w, z);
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
                .when(compact_labels, |el| {
                    el.w(spx(28.0, z)).px(spx(0.0, z))
                })
                .when(!compact_labels, |el| el.pl(spx(7.0, z)).pr(spx(9.0, z)))
                .rounded(spx(4.0, z))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(spx(6.0, z))
                .text_xs()
                .text_color(color)
                .when(enabled, |el| {
                    el.cursor_pointer().hover(move |s| s.bg(t.hover_bg))
                })
                .when(compact_labels, |el| {
                    el.tooltip(move |_window, cx| {
                        cx.new(|_| ToolbarTooltip {
                            text: label,
                            theme: t,
                            zoom: z,
                        })
                        .into()
                    })
                })
                .child(icons::icon(ic, spx(16.0, z), color))
                .when(!compact_labels, |el| el.child(label))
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

        let cluster = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(spx(2.0, z))
        };

        let open_print = cluster()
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
            ;

        let pages = cluster()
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
            ;

        let zoom = cluster()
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
            ;

        let rotate = cluster()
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
            ;

        let view_modes = cluster().child(
                div()
                    .flex()
                    .flex_none()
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
            ;

        let find_settings = cluster()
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


        let left_group = div()
            .flex()
            .flex_wrap()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_x(spx(4.0, z))
            .gap_y(spx(4.0, z))
            .child(open_print)
            .child(sep())
            .child(pages)
            .child(sep())
            .child(zoom)
            .child(sep())
            .child(rotate)
            .child(sep())
            .child(view_modes)
            .child(find_settings);

        let right_group = div()
            .flex()
            .flex_none()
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

        // Record the laid-out toolbar height so viewport/sidebar sizing follows wrapped rows.
        let height_cell = self.toolbar_height.clone();
        let measure = canvas(
            move |bounds, window, _cx| {
                let h = f32::from(bounds.size.height);
                if (height_cell.get() - h).abs() > 0.5 {
                    height_cell.set(h);
                    window.on_next_frame(|window, _cx| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        div()
            .id("main-toolbar")
            .relative()
            .min_h(spx(38.0, z))
            .w_full()
            .flex_none()
            .bg(t.window_bg)
            .border_b_1()
            .border_color(t.hairline)
            .px(spx(8.0, z))
            .py(spx(4.0, z))
            .flex()
            .flex_wrap()
            // Top-align rows so the right-side Contents/Thumbnails/Hide group stays on row 1 when the toolbar wraps.
            .items_start()
            .justify_between()
            .gap_x(spx(4.0, z))
            .gap_y(spx(4.0, z))
            .child(measure)
            .child(left_group)
            .child(right_group)
            .into_any_element()
    }
}

/// Below this window width (scaled by UI zoom) Open, Print, Find, and Settings show icons only.
pub(crate) const TOOLBAR_COMPACT_WIDTH: f32 = 860.0;

pub(crate) fn toolbar_compact_labels(window_width: f32, ui_zoom: f32) -> bool {
    window_width < TOOLBAR_COMPACT_WIDTH * ui_zoom.max(0.5)
}

struct ToolbarTooltip {
    text: &'static str,
    theme: Theme,
    zoom: f32,
}

impl Render for ToolbarTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let z = self.zoom;
        div()
            .px(spx(8.0, z))
            .py(spx(4.0, z))
            .rounded(spx(4.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .text_xs()
            .text_color(t.chrome_fg)
            .child(self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{show_menu_exit, show_titlebar_about};

    #[test]
    fn embedded_mode_hides_exit_and_titlebar_about() {
        assert!(show_menu_exit(false));
        assert!(!show_menu_exit(true));
        assert!(show_titlebar_about(false));
        assert!(!show_titlebar_about(true));
    }

    #[test]
    fn compact_labels_follow_width_and_ui_zoom() {
        assert!(!toolbar_compact_labels(1200.0, 1.0));
        assert!(!toolbar_compact_labels(860.0, 1.0));
        assert!(toolbar_compact_labels(859.0, 1.0));
        assert!(toolbar_compact_labels(420.0, 1.0));
        // At 200% UI zoom the controls are twice as wide, so labels collapse sooner.
        assert!(toolbar_compact_labels(1200.0, 2.0));
        // At 50% UI zoom a moderately narrow window still fits the labels.
        assert!(!toolbar_compact_labels(600.0, 0.5));
    }
}
