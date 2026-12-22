use crate::theme::Theme;
use gpui::{
    div, img, prelude::*, px, Context, ImageSource, IntoElement, ObjectFit, Render, RenderImage,
    SharedString, Window,
};
use image::{Frame, RgbaImage};
use std::path::Path;
use std::sync::Arc;
use sumatrust_core::model::{DocumentMeta, RenderMode, Rotation};
use sumatrust_core::persistence::{app_data_dir, SettingsStore};
use sumatrust_engine::{DocEngine, DocHandle, RenderRequest};

/// Root GPUI view for SumatRustPDF (Phase 0/1 shell proving GPUI 0.3.0 + MuPDF rendering).
pub struct SumatRustApp {
    engine: Arc<dyn DocEngine>,
    theme: Theme,
    doc_handle: Option<DocHandle>,
    doc_meta: Option<DocumentMeta>,
    first_page: Option<Arc<RenderImage>>,
    status_message: SharedString,
}

impl SumatRustApp {
    pub fn new(
        engine: Arc<dyn DocEngine>,
        initial_file: Option<&Path>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        let settings = SettingsStore::new(app_data_dir()).load();
        let theme = Theme::from_accent_hex(&settings.accent_color);

        let mut app = Self {
            engine,
            theme,
            doc_handle: None,
            doc_meta: None,
            first_page: None,
            status_message: SharedString::from("Open a document (Ctrl+O) — Phase 1 Shell"),
        };

        if let Some(path) = initial_file {
            app.open_initial(path, settings.page_theme);
        }

        app
    }

    fn open_initial(&mut self, path: &Path, mode: RenderMode) {
        match self.engine.open(path, None) {
            Ok((handle, meta)) => {
                self.doc_handle = Some(handle);
                let title = meta.title.clone();
                let count = meta.page_count;
                self.doc_meta = Some(meta);

                match self.engine.render_page(
                    handle,
                    RenderRequest {
                        page: 0,
                        scale: 1.5,
                        rotation: Rotation::Deg0,
                        mode,
                        generation: 1,
                    },
                ) {
                    Ok(rendered) => {
                        if let Some(buf) =
                            RgbaImage::from_raw(rendered.width, rendered.height, rendered.bgra)
                        {
                            let image = Arc::new(RenderImage::new([Frame::new(buf)]));
                            self.first_page = Some(image);
                            self.status_message =
                                SharedString::from(format!("{title} — Page 1 of {count}"));
                        }
                    }
                    Err(e) => {
                        self.status_message = SharedString::from(format!("Render error: {e}"));
                    }
                }
            }
            Err(e) => {
                self.status_message = SharedString::from(format!("Could not open: {e}"));
            }
        }
    }
}

impl Drop for SumatRustApp {
    fn drop(&mut self) {
        if let Some(h) = self.doc_handle.take() {
            self.engine.close(h);
        }
    }
}

impl Render for SumatRustApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let title = self
            .doc_meta
            .as_ref()
            .map(|m| m.title.clone())
            .unwrap_or_else(|| "SumatRustPDF".to_string());

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.window_bg)
            .text_color(t.chrome_fg)
            // Custom titlebar strip
            .child(
                div()
                    .h(px(34.0))
                    .w_full()
                    .bg(t.title_bg)
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().text_xs().text_color(t.muted_fg).child("GPUI 0.3 + MuPDF")),
            )
            // 2px accent line
            .child(div().h(px(2.0)).w_full().bg(t.accent))
            // Main reading desk
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .bg(t.desk_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .p(px(20.0))
                    .child(if let Some(page_img) = &self.first_page {
                        div()
                            .shadow_lg()
                            .child(
                                img(ImageSource::Render(Arc::clone(page_img)))
                                    .object_fit(ObjectFit::Contain)
                                    .max_w_full()
                                    .max_h_full(),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .text_base()
                            .text_color(t.muted_fg)
                            .child(self.status_message.clone())
                            .into_any_element()
                    }),
            )
    }
}
