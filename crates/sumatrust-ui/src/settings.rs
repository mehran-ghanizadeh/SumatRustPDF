#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsCategory {
    Appearance,
    Fonts,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FontDropdown {
    Persian,
    English,
}

use crate::app::SumatRustApp;
use crate::icons;
use crate::spx;
use crate::palette::{build_palette_items, filter_palette_items};
use gpui::{
    deferred, div, img, prelude::*, rgb, AnyElement, Context, FontWeight, ImageSource, MouseButton,
    RenderImage, SharedString, Window,
};
use image::{Frame, RgbaImage};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use sumatrust_core::color::{background_rgb, text_rgb};
use sumatrust_core::model::{AccentPreset, RenderMode, ZoomMode};

impl SumatRustApp {
    pub(crate) fn render_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if self.hamburger_open {
            out.push(self.render_hamburger_menu(cx));
        }
        if self.zoom_menu_open {
            // The menu itself is rendered inside the toolbar, anchored to the zoom button.
            out.push(self.render_zoom_menu_backdrop(cx));
        }
        if self.settings_open {
            out.push(self.render_settings_modal(window, cx));
        }
        if self.about_open {
            out.push(self.render_about_modal(cx));
        }
        if self.password_prompt.is_some() {
            out.push(self.render_password_modal(cx));
        }
        if self.palette_open {
            out.push(self.render_palette_overlay(cx));
        }
        out
    }

    fn render_hamburger_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let recents: Vec<String> = self.recent_files.iter().take(12).cloned().collect();
        let z = self.ui_zoom();

        let menu_item = |id: &'static str,
                         ic: &'static str,
                         label: &'static str,
                         shortcut: &'static str| {
            div()
                .id(id)
                .h(spx(30.0, z))
                .px(spx(12.0, z))
                .rounded(spx(4.0, z))
                .flex()
                .items_center()
                .justify_between()
                .gap(spx(12.0, z))
                .cursor_pointer()
                .text_xs()
                .text_color(t.chrome_fg)
                .hover(move |s| s.bg(t.hover_bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(10.0, z))
                        .min_w_0()
                        .child(icons::icon(ic, spx(15.0, z), t.chrome_fg))
                        .child(label),
                )
                .child(div().flex_none().text_color(t.muted_fg).child(shortcut))
        };

        let mut panel = div()
            .id("hamburger-menu")
            .absolute()
            .max_h_full()
            .overflow_y_scroll()
            .top(spx(38.0, z))
            .left(spx(6.0, z))
            .w(spx(270.0, z))
            .max_w_full()
            .p(spx(6.0, z))
            .rounded(spx(6.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .gap(spx(2.0, z))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    if this.font_dropdown.is_some() {
                        this.font_dropdown = None;
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .child(menu_item("hm-open", icons::FOLDER_OPEN, "Open…", "Ctrl+O").on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    this.hamburger_open = false;
                    this.open_file_dialog(window, cx);
                }),
            ))
            .child(
                menu_item("hm-palette", icons::TERMINAL, "Command Palette…", "Ctrl+K").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        this.open_palette(cx);
                    }),
                ),
            )
            .child(menu_item("hm-settings", icons::SETTINGS, "Settings…", "").on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.close_overlays();
                    this.settings_open = true;
                    cx.notify();
                }),
            ));

        if !recents.is_empty() {
            panel = panel
                .child(div().h(spx(1.0, z)).w_full().my(spx(4.0, z)).bg(t.hairline))
                .child(
                    div()
                        .px(spx(10.0, z))
                        .py(spx(2.0, z))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted_fg)
                        .child("Recent Files"),
                );

            for (idx, path) in recents.into_iter().enumerate() {
                let name = Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&path)
                    .to_string();
                let open_path = path.clone();

                panel = panel.child(
                    div()
                        .id(("hm-recent", idx))
                        .h(spx(26.0, z))
                        .px(spx(12.0, z))
                        .rounded(spx(4.0, z))
                        .flex()
                        .items_center()
                        .gap(spx(10.0, z))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(t.chrome_fg)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .hover(move |s| s.bg(t.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, window, cx| {
                                this.hamburger_open = false;
                                this.open_path(Path::new(&open_path), None, window, cx);
                            }),
                        )
                        .child(icons::icon(icons::FILE_TEXT, spx(14.0, z), t.muted_fg))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(SharedString::from(name)),
                        ),
                );
            }
        }

        panel = panel
            .child(div().h(spx(1.0, z)).w_full().my(spx(4.0, z)).bg(t.hairline))
            .child(
                menu_item("hm-about", icons::INFO_SQUARE, "About SumatRustPDF", "").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        this.close_overlays();
                        this.about_open = true;
                        cx.notify();
                    }),
                ),
            );

        // Exit closes the standalone window; inside Visual Studio the tool window is owned by VS.
        if show_menu_exit(self.is_embedded()) {
            panel = panel.child(
                menu_item("hm-exit", icons::LOG_OUT, "Exit", "Alt+F4").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, window, _cx| {
                        this.save_all_sessions();
                        window.remove_window();
                    }),
                ),
            );
        }

        div()
            .id("hamburger-backdrop")
            .on_scroll(|_ev, _window, cx| {
                // Swallow wheel events so nothing underneath scrolls while an overlay is open.
                cx.stop_propagation();
            })
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.hamburger_open = false;
                    cx.notify();
                }),
            )
            .child(panel)
            .into_any_element()
    }

    pub(crate) fn render_zoom_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let z = self.ui_zoom();
        let presets: [(&str, Option<ZoomMode>, Option<f64>); 9] = [
            ("Fit Width", Some(ZoomMode::FitWidth), None),
            ("Fit Page", Some(ZoomMode::FitPage), None),
            ("Actual Size (100%)", Some(ZoomMode::ActualSize), None),
            ("50%", None, Some(0.5)),
            ("75%", None, Some(0.75)),
            ("125%", None, Some(1.25)),
            ("150%", None, Some(1.5)),
            ("200%", None, Some(2.0)),
            ("300%", None, Some(3.0)),
        ];

        let mut list = div()
            .id("zoom-menu")
            .occlude()
            .min_w(spx(170.0, z))
            .p(spx(5.0, z))
            .rounded(spx(6.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .gap(spx(2.0, z))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for (idx, (label, zmode, custom)) in presets.into_iter().enumerate() {
            list = list.child(
                div()
                    .id(("zoom-opt", idx))
                    .h(spx(26.0, z))
                    .px(spx(10.0, z))
                    .rounded(spx(4.0, z))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(t.chrome_fg)
                    .hover(move |s| s.bg(t.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, window, cx| {
                            this.zoom_menu_open = false;
                            if let Some(m) = zmode {
                                this.set_zoom_mode(m, window, cx);
                            } else if let Some(z) = custom {
                                this.set_custom_zoom(z, window, cx);
                            }
                        }),
                    )
                    .child(label),
            );
        }

        list.into_any_element()
    }

    /// Transparent full-window layer that closes the zoom menu on an outside click.
    /// The menu is a deferred child of the zoom button, painted above this layer.
    fn render_zoom_menu_backdrop(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("zoom-backdrop")
            .on_scroll(|_ev, _window, cx| {
                // Swallow wheel events so nothing underneath scrolls while an overlay is open.
                cx.stop_propagation();
            })
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.zoom_menu_open = false;
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn render_settings_modal(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let current_accent = self.settings.accent_color.clone();
        let z = self.ui_zoom();
        let current_theme = self.settings.page_theme;

        let mut accent_row = div().flex().flex_wrap().gap(spx(8.0, z));
        for (idx, preset) in AccentPreset::PRESETS.iter().enumerate() {
            // Preview the accent as it renders in the currently active app theme.
            let swatch_color = crate::theme::Theme::accent_for_theme(preset.hex, self.settings.app_theme);
            let is_selected = current_accent.eq_ignore_ascii_case(preset.hex);
            let hex = preset.hex.to_string();

            accent_row = accent_row.child(
                div()
                    .id(("accent-swatch", idx))
                    .w(spx(54.0, z))
                    .py(spx(6.0, z))
                    .rounded(spx(6.0, z))
                    .bg(if is_selected {
                        t.surface_elevated
                    } else {
                        t.input_bg
                    })
                    .border_1()
                    .border_color(if is_selected { t.accent } else { t.hairline })
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(spx(4.0, z))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(t.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.set_accent_color(&hex, cx);
                        }),
                    )
                    .child(
                        div()
                            .w(spx(22.0, z))
                            .h(spx(22.0, z))
                            .rounded(spx(11.0, z))
                            .bg(swatch_color)
                            .border_1()
                            .border_color(if is_selected {
                                rgb(0xFFFFFF)
                            } else {
                                rgb(0x000000)
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if is_selected { t.chrome_fg } else { t.muted_fg })
                            .child(preset.name),
                    ),
            );
        }

        let mut theme_row = div().flex().flex_wrap().gap(spx(8.0, z));
        for (idx, mode) in RenderMode::ALL.iter().copied().enumerate() {
            let is_selected = current_theme == mode;
            let bg_rgb = background_rgb(mode);
            let fg_rgb = text_rgb(mode);

            theme_row = theme_row.child(
                div()
                    .id(("page-theme", idx))
                    .w(spx(86.0, z))
                    .p(spx(6.0, z))
                    .rounded(spx(6.0, z))
                    .bg(if is_selected {
                        t.surface_elevated
                    } else {
                        t.input_bg
                    })
                    .border_1()
                    .border_color(if is_selected { t.accent } else { t.hairline })
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(spx(6.0, z))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(t.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, window, cx| {
                            this.set_page_theme(mode, window, cx);
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(spx(44.0, z))
                            .rounded(spx(4.0, z))
                            .bg(rgb(bg_rgb.to_u32()))
                            .border_1()
                            .border_color(t.hairline)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(fg_rgb.to_u32()))
                            .child("Aa"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if is_selected { t.chrome_fg } else { t.muted_fg })
                            .child(mode.label()),
                    ),
            );
        }

        let is_embedded = self.is_embedded();
        let appearance_pane = div()
            .flex()
            .flex_col()
            .gap(spx(18.0, z))
            .when(!is_embedded, |el| {
                el.child({
                use sumatrust_core::persistence::AppTheme;
                let current_app_theme = self.settings.app_theme;
                let theme_pill = |id: &'static str, label: &'static str, value: AppTheme| {
                    let active = current_app_theme == value;
                    div()
                        .id(id)
                        .h(spx(26.0, z))
                        .px(spx(14.0, z))
                        .rounded(spx(4.0, z))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_xs()
                        .bg(if active { t.accent } else { t.input_bg })
                        .text_color(if active { t.accent_fg } else { t.chrome_fg })
                        .when(!active, |el| el.hover(move |s| s.bg(t.hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.set_app_theme(value, cx);
                            }),
                        )
                        .child(label)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0, z))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_fg)
                            .child("THEME"),
                    )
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
                            .child(theme_pill("settings-theme-dark", "Dark", AppTheme::Dark))
                            .child(theme_pill("settings-theme-light", "Light", AppTheme::Light)),
                    )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0, z))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_fg)
                            .child("ACCENT COLOR"),
                    )
                    .child(accent_row),
            )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0, z))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_fg)
                            .child("PAGE COLOR MODE"),
                    )
                    .child(theme_row),
            )
            .child({
                use sumatrust_core::persistence::{UI_ZOOM_MAX, UI_ZOOM_MIN, UI_ZOOM_STEP};
                let zoom = self.ui_zoom();
                let pct = (zoom * 100.0).round() as i32;
                let at_min = zoom <= UI_ZOOM_MIN + 0.001;
                let at_max = zoom >= UI_ZOOM_MAX - 0.001;

                let step_btn = |id: &'static str, label: &'static str, enabled: bool| {
                    div()
                        .id(id)
                        .w(spx(30.0, z))
                        .h(spx(28.0, z))
                        .rounded(spx(4.0, z))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .bg(t.input_bg)
                        .text_color(if enabled { t.chrome_fg } else { t.muted_fg })
                        .when(enabled, |el| {
                            el.cursor_pointer().hover(move |st| st.bg(t.hover_bg))
                        })
                        .when(!enabled, |el| el.opacity(0.45))
                        .child(label)
                };

                let mut presets = div().flex().flex_wrap().items_center().gap(spx(6.0, z));
                for (idx, preset) in [0.50f32, 0.75, 1.00, 1.25, 1.50, 2.00].into_iter().enumerate() {
                    let active = (zoom - preset).abs() < 0.001;
                    let label = format!("{}%", (preset * 100.0).round() as i32);
                    presets = presets.child(
                        div()
                            .id(("settings-ui-zoom-preset", idx))
                            .h(spx(26.0, z))
                            .px(spx(10.0, z))
                            .rounded(spx(4.0, z))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_xs()
                            .bg(if active { t.accent } else { t.input_bg })
                            .text_color(if active { t.accent_fg } else { t.chrome_fg })
                            .when(!active, |el| el.hover(move |st| st.bg(t.hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, _window, cx| {
                                    this.set_ui_zoom(preset, cx);
                                }),
                            )
                            .child(label),
                    );
                }

                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0, z))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_fg)
                            .child("UI ZOOM"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(spx(10.0, z))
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
                                        step_btn("settings-ui-zoom-out", "−", !at_min).when(!at_min, |el| {
                                            el.on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _ev, _window, cx| {
                                                    let next = this.ui_zoom() - UI_ZOOM_STEP;
                                                    this.set_ui_zoom(next, cx);
                                                }),
                                            )
                                        }),
                                    )
                                    .child(
                                        div()
                                            .min_w(spx(52.0, z))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.chrome_fg)
                                            .child(format!("{pct}%")),
                                    )
                                    .child(
                                        step_btn("settings-ui-zoom-in", "+", !at_max).when(!at_max, |el| {
                                            el.on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _ev, _window, cx| {
                                                    let next = this.ui_zoom() + UI_ZOOM_STEP;
                                                    this.set_ui_zoom(next, cx);
                                                }),
                                            )
                                        }),
                                    ),
                            )
                            .child(presets),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted_fg)
                            .child("Scales the interface (50%–200%). Document page zoom is unchanged."),
                    )
            });

        let system_pane = 
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0, z))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.muted_fg)
                            .child("FILE ASSOCIATIONS (CURRENT USER)"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(10.0, z))
                            .child(
                                div()
                                    .id("settings-assoc-toggle")
                                    .h(spx(30.0, z))
                                    .px(spx(12.0, z))
                                    .rounded(spx(5.0, z))
                                    .bg(t.surface_elevated)
                                    .border_1()
                                    .border_color(t.hairline)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.chrome_fg)
                                    .hover(move |st| st.border_color(t.accent))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _ev, _window, cx| {
                                            this.toggle_file_associations(cx);
                                        }),
                                    )
                                    .child(if self.assoc_registered {
                                        "Unregister File Associations (Current User)"
                                    } else {
                                        "Register File Associations (Current User)"
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if self.assoc_registered {
                                        t.accent
                                    } else {
                                        t.muted_fg
                                    })
                                    .child(if self.assoc_registered {
                                        "Registered"
                                    } else {
                                        "Not registered"
                                    }),
                            ),
                    )
                    .when_some(self.assoc_status.clone(), |el, status| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(t.muted_fg)
                                .child(SharedString::from(status)),
                        )
                    })
            ;

        let fonts_pane = self.render_font_settings(cx);

        let cat = self.settings_category;
        let sidebar_item =
            |id: &'static str, label: &'static str, value: SettingsCategory| {
                let active = cat == value;
                let mut indicator = t.accent;
                indicator.a = 0.16;
                div()
                    .id(id)
                    .h(spx(32.0, z))
                    .rounded(spx(6.0, z))
                    .flex()
                    .items_center()
                    .gap(spx(8.0, z))
                    .pl(spx(8.0, z))
                    .pr(spx(10.0, z))
                    .cursor_pointer()
                    .text_sm()
                    .when(active, |el| {
                        el.bg(indicator)
                            .text_color(t.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |el| {
                        el.text_color(t.chrome_fg).hover(move |s| s.bg(t.hover_bg))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.settings_category = value;
                            this.font_dropdown = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(spx(3.0, z))
                            .h(spx(16.0, z))
                            .rounded(spx(1.5, z))
                            .when(active, |el| el.bg(t.accent)),
                    )
                    .child(label)
            };

        let sidebar = div()
            .id("settings-sidebar")
            .w(spx(164.0, z))
            .flex_shrink_1()
            .min_w(spx(108.0, z))
            .h_full()
            .p(spx(10.0, z))
            .bg(t.sidebar_bg)
            .border_r_1()
            .border_color(t.hairline)
            .rounded_bl(spx(9.0, z))
            .flex()
            .flex_col()
            .gap(spx(2.0, z))
            .child(
                div()
                    .px(spx(10.0, z))
                    .pt(spx(4.0, z))
                    .pb(spx(8.0, z))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted_fg)
                    .child("CATEGORIES"),
            )
            .child(sidebar_item(
                "settings-cat-appearance",
                "Appearance",
                SettingsCategory::Appearance,
            ))
            .child(sidebar_item(
                "settings-cat-fonts",
                "Fonts",
                SettingsCategory::Fonts,
            ))
            .child(sidebar_item(
                "settings-cat-system",
                "System",
                SettingsCategory::System,
            ));

        let done_row = div()
            .flex_shrink_0()
            .flex()
            .justify_end()
            .px(spx(22.0, z))
            .py(spx(12.0, z))
            .border_t_1()
            .border_color(t.hairline)
            .child(
                div()
                    .id("settings-done")
                    .h(spx(30.0, z))
                    .px(spx(16.0, z))
                    .rounded(spx(5.0, z))
                    .bg(t.accent)
                    .text_color(t.accent_fg)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.settings_open = false;
                            cx.notify();
                        }),
                    )
                    .child("Done"),
            );

        let content = div()
            .id("settings-content")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("settings-content-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .on_scroll(|_ev, _window, cx| {
                        // Keep wheel scrolling inside the settings pane.
                        cx.stop_propagation();
                    })
                    .p(spx(22.0, z))
                    .flex()
                    .flex_col()
                    .gap(spx(18.0, z))
                    .when(cat == SettingsCategory::Appearance, |el| {
                        el.child(appearance_pane)
                    })
                    .when(cat == SettingsCategory::Fonts, |el| el.child(fonts_pane))
                    .when(cat == SettingsCategory::System, |el| el.child(system_pane)),
            )
            .child(done_row);

        let modal = div()
            .id("settings-modal")
            .w(spx(740.0, z))
            .h(spx(500.0, z))
            .max_w_full()
            .max_h_full()
            .rounded(spx(10.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_shrink_0()
                    .h(spx(46.0, z))
                    .pl(spx(18.0, z))
                    .pr(spx(12.0, z))
                    .border_b_1()
                    .border_color(t.hairline)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.chrome_fg)
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .id("settings-close")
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
                                    this.settings_open = false;
                                    cx.notify();
                                }),
                            )
                            .child("✕"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(sidebar)
                    .child(content),
            );

        div()
            .id("settings-backdrop")
            .on_scroll(|_ev, _window, cx| {
                // Swallow wheel events so nothing underneath scrolls while an overlay is open.
                cx.stop_propagation();
            })
            .absolute()
            .inset_0()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.settings_open = false;
                    cx.notify();
                }),
            )
            .child(modal)
            .into_any_element()
    }

    fn render_password_modal(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let Some(prompt) = &self.password_prompt else {
            return div().into_any_element();
        };
        let z = self.ui_zoom();
        let filename = prompt
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document")
            .to_string();
        let error_msg = prompt.error.clone();
        let (before, after) = prompt.input.display_parts(true);
        let is_empty = prompt.input.value.is_empty();

        let modal = div()
            .id("password-modal")
            .w(spx(390.0, z))
            .max_w_full()
            .p(spx(20.0, z))
            .rounded(spx(10.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .gap(spx(12.0, z))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.chrome_fg)
                    .child("Password Required"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted_fg)
                    .child(SharedString::from(format!(
                        "Enter password to open '{filename}':"
                    ))),
            )
            .when_some(error_msg, |el, msg| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(t.danger)
                        .child(SharedString::from(msg)),
                )
            })
            .child(
                div()
                    .h(spx(32.0, z))
                    .w_full()
                    .px(spx(10.0, z))
                    .rounded(spx(5.0, z))
                    .bg(t.input_bg)
                    .border_1()
                    .border_color(t.accent)
                    .flex()
                    .items_center()
                    .text_sm()
                    .text_color(t.chrome_fg)
                    .when(is_empty, |el| {
                        el.child(div().w(spx(1.5, z)).h(spx(15.0, z)).bg(t.accent))
                            .child(div().text_xs().text_color(t.muted_fg).child("Password…"))
                    })
                    .when(!is_empty, |el| {
                        el.child(before)
                            .child(div().w(spx(1.5, z)).h(spx(15.0, z)).bg(t.accent))
                            .child(after)
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(spx(8.0, z))
                    .pt(spx(4.0, z))
                    .child(
                        div()
                            .id("pw-cancel")
                            .h(spx(30.0, z))
                            .px(spx(14.0, z))
                            .rounded(spx(5.0, z))
                            .bg(t.surface_elevated)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.chrome_fg)
                            .hover(move |s| s.bg(t.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.password_prompt = None;
                                    cx.notify();
                                }),
                            )
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("pw-unlock")
                            .h(spx(30.0, z))
                            .px(spx(16.0, z))
                            .rounded(spx(5.0, z))
                            .bg(t.accent)
                            .text_color(t.accent_fg)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, window, cx| {
                                    this.submit_password_prompt(window, cx);
                                }),
                            )
                            .child("Unlock"),
                    ),
            );

        div()
            .id("password-backdrop")
            .on_scroll(|_ev, _window, cx| {
                // Swallow wheel events so nothing underneath scrolls while an overlay is open.
                cx.stop_propagation();
            })
            .absolute()
            .inset_0()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .child(modal)
            .into_any_element()
    }

    fn render_about_modal(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let z = self.ui_zoom();
        let modal = div()
            .id("about-modal")
            .w(spx(380.0, z))
            .max_w_full()
            .p(spx(22.0, z))
            .rounded(spx(10.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .gap(spx(10.0, z))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Header: app icon + titlebar-style wordmark (Sumat + Rust in accent + PDF).
                div()
                    .flex()
                    .items_center()
                    .gap(spx(10.0, z))
                    .child(
                        img(ImageSource::Render(about_app_icon()))
                            .flex_none()
                            .w(spx(32.0, z))
                            .h(spx(32.0, z)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .text_size(spx(18.0, z))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().text_color(t.chrome_fg).child("Sumat"))
                            .child(div().text_color(t.accent).child("Rust"))
                            .child(div().text_color(t.chrome_fg).child("PDF")),
                    ),
            )
            .child(div().w_full().h(spx(1.0, z)).bg(t.hairline))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted_fg)
                    .child("Version 0.1.0 • Rust + GPUI 0.3 + MuPDF 0.8 (Static)"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(t.chrome_fg)
                    .child("Fast, calm multi-format document reader supporting PDF, EPUB, XPS, OXPS, CBZ, FB2, HTML, MHTML, CHM, TXT, MOBI, PRC, AZW, and CBR."),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .pt(spx(8.0, z))
                    .child(
                        div()
                            .id("about-close")
                            .h(spx(28.0, z))
                            .px(spx(14.0, z))
                            .rounded(spx(5.0, z))
                            .bg(t.accent)
                            .text_color(t.accent_fg)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_xs()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.about_open = false;
                                    cx.notify();
                                }),
                            )
                            .child("Close"),
                    ),
            );

        div()
            .id("about-backdrop")
            .on_scroll(|_ev, _window, cx| {
                // Swallow wheel events so nothing underneath scrolls while an overlay is open.
                cx.stop_propagation();
            })
            .absolute()
            .inset_0()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.about_open = false;
                    cx.notify();
                }),
            )
            .child(modal)
            .into_any_element()
    }

    fn render_palette_overlay(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let all_items = build_palette_items(&self.recent_files, self.active_tab().is_some());
        let z = self.ui_zoom();
        let matches = filter_palette_items(&all_items, &self.palette.input.value);
        if !matches.is_empty() && self.palette.selected_index >= matches.len() {
            self.palette.selected_index = matches.len() - 1;
        }
        let selected = self.palette.selected_index;
        let (before, after) = self.palette.input.display_parts(false);
        let is_empty = self.palette.input.value.is_empty();

        let mut results_box = div().flex().flex_col().gap(spx(2.0, z)).p(spx(6.0, z));
        if matches.is_empty() {
            results_box = results_box.child(
                div()
                    .px(spx(12.0, z))
                    .py(spx(16.0, z))
                    .text_xs()
                    .text_color(t.muted_fg)
                    .child("No matching commands"),
            );
        } else {
            for (idx, item) in matches.into_iter().take(12).enumerate() {
                let is_sel = idx == selected;
                let cmd = item.command.clone();
                results_box = results_box.child(
                    div()
                        .id(("palette-row", idx))
                        .h(spx(32.0, z))
                        .px(spx(10.0, z))
                        .rounded(spx(5.0, z))
                        .bg(if is_sel {
                            t.accent
                        } else {
                            gpui::rgba(0x00000000).into()
                        })
                        .text_color(if is_sel { t.accent_fg } else { t.chrome_fg })
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .when(!is_sel, |el| el.hover(move |s| s.bg(t.hover_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, window, cx| {
                                this.execute_palette_command(cmd.clone(), window, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spx(8.0, z))
                                .child(
                                    div()
                                        .px(spx(6.0, z))
                                        .py(spx(1.0, z))
                                        .rounded(spx(3.0, z))
                                        .bg(if is_sel {
                                            gpui::rgba(0x00000028).into()
                                        } else {
                                            t.surface_elevated
                                        })
                                        .text_xs()
                                        .text_color(if is_sel { t.accent_fg } else { t.muted_fg })
                                        .child(item.category),
                                )
                                .child(div().text_xs().child(SharedString::from(item.title))),
                        )
                        .when(!item.shortcut.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_xs()
                                    .text_color(if is_sel { t.accent_fg } else { t.muted_fg })
                                    .child(item.shortcut),
                            )
                        }),
                );
            }
        }

        let card = div()
            .id("palette-card")
            .mt(spx(72.0, z))
            .w(spx(540.0, z))
            .max_w_full()
            .rounded(spx(10.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(spx(44.0, z))
                    .px(spx(14.0, z))
                    .border_b_1()
                    .border_color(t.hairline)
                    .bg(t.input_bg)
                    .flex()
                    .items_center()
                    .text_sm()
                    .text_color(t.chrome_fg)
                    .when(is_empty, |el| {
                        el.child(div().w(spx(1.5, z)).h(spx(16.0, z)).bg(t.accent))
                            .child(
                                div()
                                    .text_color(t.muted_fg)
                                    .child("Type a command or recent file…"),
                            )
                    })
                    .when(!is_empty, |el| {
                        el.child(before)
                            .child(div().w(spx(1.5, z)).h(spx(16.0, z)).bg(t.accent))
                            .child(after)
                    }),
            )
            .child(results_box);

        div()
            .id("palette-backdrop")
            .on_scroll(|_ev, _window, cx| {
                // Swallow wheel events so nothing underneath scrolls while an overlay is open.
                cx.stop_propagation();
            })
            .absolute()
            .inset_0()
            .bg(t.backdrop)
            .flex()
            .items_start()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.palette_open = false;
                    cx.notify();
                }),
            )
            .child(card)
            .into_any_element()
    }
}

impl SumatRustApp {

    fn render_font_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let persian_on = self.settings.override_persian_font;
        let z = self.ui_zoom();
        let english_on = self.settings.override_english_font;
        let persian_label = self.settings.persian_font.label();
        let english_label = self.settings.english_font.label();
        let open = self.font_dropdown;

        let checkbox = |id: &'static str, checked: bool| {
            div()
                .id(id)
                .w(spx(18.0, z))
                .h(spx(18.0, z))
                .rounded(spx(4.0, z))
                .border_1()
                .border_color(if checked { t.accent } else { t.hairline })
                .bg(if checked { t.accent } else { t.input_bg })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_xs()
                .text_color(t.accent_fg)
                .child(if checked { "✓" } else { "" })
        };

        let dropdown_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(spx(30.0, z))
                .min_w(spx(180.0, z))
                .px(spx(10.0, z))
                .rounded(spx(5.0, z))
                .bg(t.input_bg)
                .border_1()
                .border_color(t.hairline)
                .flex()
                .items_center()
                .justify_between()
                .gap(spx(8.0, z))
                .cursor_pointer()
                .text_xs()
                .text_color(t.chrome_fg)
                .hover(move |s| s.border_color(t.accent))
                .child(label)
                .child(
                    gpui::svg()
                        .path("icons/chevron-down.svg")
                        .w(spx(12.0, z))
                        .h(spx(12.0, z))
                        .text_color(t.muted_fg),
                )
        };

        let mut persian_menu = div()
            .absolute()
            .top(spx(34.0, z))
            .right_0()
            .w(spx(190.0, z))
            .p(spx(4.0, z))
            .rounded(spx(6.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .gap(spx(2.0, z));
        for (idx, font) in sumatrust_core::fonts::PersianFont::ALL.iter().copied().enumerate() {
            let selected = self.settings.persian_font == font;
            persian_menu = persian_menu.child(
                div()
                    .id(("persian-font", idx))
                    .h(spx(28.0, z))
                    .px(spx(8.0, z))
                    .rounded(spx(4.0, z))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .bg(if selected { t.surface_elevated } else { t.panel_bg })
                    .text_color(t.chrome_fg)
                    .hover(move |s| s.bg(t.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.settings.persian_font = font;
                            this.settings.override_persian_font = true;
                            this.font_dropdown = None;
                            this.apply_font_settings(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(font.label()),
            );
        }

        let mut english_menu = div()
            .absolute()
            .top(spx(34.0, z))
            .right_0()
            .w(spx(190.0, z))
            .p(spx(4.0, z))
            .rounded(spx(6.0, z))
            .bg(t.panel_bg)
            .border_1()
            .border_color(t.hairline)
            .shadow(t.menu_shadow())
            .flex()
            .flex_col()
            .gap(spx(2.0, z));
        for (idx, font) in sumatrust_core::fonts::EnglishFont::ALL.iter().copied().enumerate() {
            let selected = self.settings.english_font == font;
            english_menu = english_menu.child(
                div()
                    .id(("english-font", idx))
                    .h(spx(28.0, z))
                    .px(spx(8.0, z))
                    .rounded(spx(4.0, z))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_xs()
                    .bg(if selected { t.surface_elevated } else { t.panel_bg })
                    .text_color(t.chrome_fg)
                    .hover(move |s| s.bg(t.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.settings.english_font = font;
                            this.settings.override_english_font = true;
                            this.font_dropdown = None;
                            this.apply_font_settings(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(font.label()),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(spx(14.0, z))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted_fg)
                    .child("Reflowable documents (HTML, EPUB, CHM, MOBI, MHTML, FB2, TXT). PDF, XPS, and comics are not affected."),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(12.0, z))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(8.0, z))
                            .child(
                                checkbox("persian-font-override", persian_on).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.settings.override_persian_font = !this.settings.override_persian_font;
                                        this.font_dropdown = None;
                                        this.apply_font_settings(cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(t.chrome_fg)
                                    .child("Persian Font"),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                dropdown_button("persian-font-dropdown", persian_label).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.font_dropdown = if this.font_dropdown == Some(FontDropdown::Persian) {
                                            None
                                        } else {
                                            Some(FontDropdown::Persian)
                                        };
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                ),
                            )
                            .when(open == Some(FontDropdown::Persian), |el| {
                                // Deferred so the open menu paints above later siblings (the other
                                // font row) and is not clipped by the scrollable content pane.
                                el.child(deferred(persian_menu).with_priority(2))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(12.0, z))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(8.0, z))
                            .child(
                                checkbox("english-font-override", english_on).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.settings.override_english_font = !this.settings.override_english_font;
                                        this.font_dropdown = None;
                                        this.apply_font_settings(cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(t.chrome_fg)
                                    .child("English Font"),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                dropdown_button("english-font-dropdown", english_label).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.font_dropdown = if this.font_dropdown == Some(FontDropdown::English) {
                                            None
                                        } else {
                                            Some(FontDropdown::English)
                                        };
                                        cx.notify();
                                        cx.stop_propagation();
                                    }),
                                ),
                            )
                            .when(open == Some(FontDropdown::English), |el| {
                                // Deferred so the open menu paints above later siblings (the other
                                // font row) and is not clipped by the scrollable content pane.
                                el.child(deferred(english_menu).with_priority(2))
                            }),
                    ),
            )
            .into_any_element()
    }
}

/// The hamburger menu offers Exit only in the standalone app, not when embedded in Visual Studio.
pub(crate) fn show_menu_exit(embedded: bool) -> bool {
    !embedded
}

/// The titlebar "i" (About) button is shown only in the standalone app.
pub(crate) fn show_titlebar_about(embedded: bool) -> bool {
    !embedded
}

/// The bright PDF app icon (same artwork as the exe and VSIX icons), decoded once as BGRA.
fn about_app_icon() -> Arc<RenderImage> {
    static ICON: OnceLock<Arc<RenderImage>> = OnceLock::new();
    ICON.get_or_init(|| {
        let png = include_bytes!("../assets/app-icon-128.png");
        let mut rgba = image::load_from_memory(png)
            .expect("embedded app icon PNG")
            .to_rgba8();
        for px in rgba.pixels_mut() {
            px.0.swap(0, 2);
        }
        let (w, h) = rgba.dimensions();
        let buf = RgbaImage::from_raw(w, h, rgba.into_raw()).expect("app icon buffer");
        Arc::new(RenderImage::new([Frame::new(buf)]))
    })
    .clone()
}

#[cfg(test)]
mod about_tests {
    #[test]
    fn embedded_about_icon_is_the_vsix_128_artwork() {
        let ui = include_bytes!("../assets/app-icon-128.png");
        let vsix = include_bytes!("../../../vsix/SumatRustPDF.Vsix/Resources/sumatrustpdf-128.png");
        assert_eq!(ui, vsix);
        let decoded = image::load_from_memory(ui).expect("decode app icon");
        assert_eq!((decoded.width(), decoded.height()), (128, 128));
    }
}
