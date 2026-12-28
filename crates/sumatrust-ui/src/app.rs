use crate::palette::{
    build_palette_items, filter_palette_items, PaletteCommand, PaletteState,
};
use crate::tabs::{DocumentTab, PageRenderKey, SidebarMode};
use crate::text_input::{TextInputOutcome, TextInputState};
use crate::spx;
use crate::theme::Theme;
use gpui::{
    actions, div, prelude::*, App, Context, FocusHandle, IntoElement, KeyBinding, KeyDownEvent,
    MouseButton, Render, RenderImage, SharedString, Window,
};
use image::{Frame, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use sumatrust_core::cli::EmbedConfig;
use sumatrust_core::model::{RenderMode, Rotation, SearchMatch, ViewMode, ViewState, ZoomMode};
use sumatrust_core::persistence::{
    storage_dir_for, AppSettings, RecentFilesService, SessionService, SettingsStore,
};
use sumatrust_engine::{DocEngine, EngineError, RenderRequest};
use sumatrust_win::ipc::{IpcClient, IpcCommand, IpcOutbound};

actions!(
    sumatrust,
    [
        OpenFile,
        CloseTab,
        NextTab,
        PrevTab,
        OpenFind,
        OpenPalette,
        ToggleMenu,
        PrintDocument,
    ]
);

/// Registers global GPUI keybindings for SumatRustPDF.
pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-o", OpenFile, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-f", OpenFind, None),
        KeyBinding::new("ctrl-k", OpenPalette, None),
        KeyBinding::new("ctrl-p", PrintDocument, None),
        KeyBinding::new("f10", ToggleMenu, None),
    ]);
}

pub struct PasswordPromptState {
    pub path: PathBuf,
    pub input: TextInputState,
    pub error: Option<String>,
}

/// Root GPUI view for SumatRustPDF.
pub struct SumatRustApp {
    pub(crate) engine: Arc<dyn DocEngine>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) settings_store: SettingsStore,
    pub(crate) recent_service: RecentFilesService,
    pub(crate) session_service: SessionService,
    pub(crate) settings: AppSettings,
    pub(crate) theme: Theme,
    pub(crate) recent_files: Vec<String>,
    pub(crate) tabs: Vec<DocumentTab>,
    pub(crate) active_tab: Option<usize>,
    pub(crate) next_tab_id: u64,
    pub(crate) sidebar_mode: SidebarMode,
    pub(crate) sidebar_width: f32,
    pub(crate) resizing_sidebar: bool,
    /// Active drag of the viewport scrollbar thumb, if any.
    pub(crate) scrollbar_drag: Option<crate::viewport::ScrollbarDrag>,
    /// Window Y of the top edge of the reading desk, recorded during prepaint.
    pub(crate) viewport_origin_y: std::rc::Rc<std::cell::Cell<f32>>,
    /// Laid-out height of the main toolbar, recorded during prepaint (grows when it wraps).
    pub(crate) toolbar_height: std::rc::Rc<std::cell::Cell<f32>>,
    pub(crate) hamburger_open: bool,
    pub(crate) zoom_menu_open: bool,
    pub(crate) settings_open: bool,
    pub(crate) settings_category: crate::settings::SettingsCategory,
    pub(crate) font_dropdown: Option<crate::settings::FontDropdown>,
    pub(crate) about_open: bool,
    pub(crate) palette_open: bool,
    pub(crate) palette: PaletteState,
    pub(crate) find_open: bool,
    pub(crate) find_input: TextInputState,
    pub(crate) find_searching: bool,
    pub(crate) password_prompt: Option<PasswordPromptState>,
    pub(crate) page_jump_editing: bool,
    pub(crate) page_jump_input: TextInputState,
    pub(crate) pending_drop_images: Vec<Arc<RenderImage>>,
    pub(crate) toast_message: Option<String>,
    pub(crate) assoc_registered: bool,
    pub(crate) assoc_status: Option<String>,
    pub(crate) printing: bool,
    pub(crate) embed: EmbedConfig,
    pub(crate) ipc: Option<IpcClient>,
    pub(crate) own_hwnd: Option<isize>,
    pub(crate) last_reported_title: String,
}

fn hwnd_from_window(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

impl SumatRustApp {
    pub(crate) fn is_embedded(&self) -> bool {
        self.embed.is_embedded()
    }

    /// Current UI chrome zoom, clamped to 50%..=200%. Does not affect document page zoom.
    pub(crate) fn ui_zoom(&self) -> f32 {
        sumatrust_core::persistence::clamp_ui_zoom(self.settings.ui_zoom)
    }

    /// Sets UI zoom, persists it, and re-renders immediately.
    pub(crate) fn set_ui_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let next = sumatrust_core::persistence::clamp_ui_zoom(zoom);
        if (next - self.ui_zoom()).abs() < 0.001 {
            return;
        }
        self.settings.ui_zoom = next;
        let _ = self.settings_store.save(&self.settings);
        cx.notify();
    }

    pub fn new(
        engine: Arc<dyn DocEngine>,
        initial_file: Option<&Path>,
        embed: EmbedConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_embedded = embed.is_embedded();
        let data_dir = storage_dir_for(is_embedded);
        let settings_store = SettingsStore::new(&data_dir);
        let recent_service = RecentFilesService::new(&data_dir, RecentFilesService::DEFAULT_MAX);
        let session_service = SessionService::new(&data_dir);

        let settings = settings_store.load();
        let theme = if is_embedded {
            let (bg, fg, accent) = embed.vs_theme_colors();
            Theme::from_vs_theme(bg, fg, accent)
        } else {
            Theme::build(settings.app_theme, &settings.accent_color)
        };
        let recent_files = recent_service.get();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let own_hwnd = hwnd_from_window(window).map(|hwnd| {
            if let Some(parent) = embed.parent_hwnd {
                sumatrust_win::embed::reparent_into_container(hwnd, parent);
            }
            hwnd
        });
        let ipc = embed.ipc_pipe.as_deref().and_then(IpcClient::connect);
        if let Some(ref client) = ipc {
            client.send(&IpcOutbound::Ready);
        }

        let mut app = Self {
            engine,
            focus_handle,
            settings_store,
            recent_service,
            session_service,
            settings,
            theme,
            recent_files,
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            sidebar_mode: SidebarMode::Hidden,
            sidebar_width: 240.0,
            resizing_sidebar: false,
            scrollbar_drag: None,
            viewport_origin_y: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            toolbar_height: std::rc::Rc::new(std::cell::Cell::new(0.0)),
            hamburger_open: false,
            zoom_menu_open: false,
            settings_open: false,
            settings_category: crate::settings::SettingsCategory::Appearance,
            font_dropdown: None,
            about_open: false,
            palette_open: false,
            palette: PaletteState::default(),
            find_open: false,
            find_input: TextInputState::new(),
            find_searching: false,
            password_prompt: None,
            page_jump_editing: false,
            page_jump_input: TextInputState::new(),
            pending_drop_images: Vec::new(),
            toast_message: None,
            assoc_registered: sumatrust_win::file_assoc::is_registered(),
            assoc_status: None,
            printing: false,
            embed,
            ipc,
            own_hwnd,
            last_reported_title: String::new(),
        };
        app.engine.set_reflow_fonts(app.reflow_font_settings());
        if !is_embedded {
            sumatrust_win::jump_list::rebuild(app.recent_files.clone());
        }

        if app.ipc.is_some() {
            let window_handle = window.window_handle();
            cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let updated = window_handle.update(cx, |_view, window, cx| {
                    let _ = this.update(cx, |app, cx| {
                        app.drain_ipc_commands(window, cx);
                    });
                });
                if updated.is_err() {
                    break;
                }
            })
            .detach();
        }

        if let Some(path) = initial_file {
            app.open_path(path, None, window, cx);
        }

        app
    }

    pub(crate) fn notify_ipc_title(&mut self) {
        let Some(ref ipc) = self.ipc else {
            return;
        };
        let title = self
            .active_tab()
            .map(|t| t.title.clone())
            .unwrap_or_default();
        if title != self.last_reported_title {
            self.last_reported_title = title.clone();
            ipc.send(&IpcOutbound::TitleChanged { title });
        }
    }

    fn drain_ipc_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut cmds = Vec::new();
        if let Some(ref ipc) = self.ipc {
            while let Some(cmd) = ipc.try_recv() {
                cmds.push(cmd);
            }
        }
        if cmds.is_empty() {
            return;
        }
        let mut dirty = false;
        for cmd in cmds {
            match cmd {
                IpcCommand::SetTheme { bg, fg, accent } => {
                    self.theme = Theme::from_vs_theme(&bg, &fg, &accent);
                    dirty = true;
                }
                IpcCommand::Resize { width, height } => {
                    if let Some(hwnd) = self.own_hwnd {
                        sumatrust_win::embed::resize_hwnd(hwnd, width, height);
                    }
                }
                IpcCommand::Focus => {
                    if let Some(hwnd) = self.own_hwnd {
                        sumatrust_win::embed::focus_hwnd(hwnd);
                    }
                    window.focus(&self.focus_handle, cx);
                }
                IpcCommand::OpenFile { path } => {
                    self.open_path(Path::new(&path), None, window, cx);
                    dirty = true;
                }
                IpcCommand::Shutdown => {
                    self.save_all_sessions();
                    cx.quit();
                    return;
                }
            }
        }
        if dirty {
            cx.notify();
        }
    }

    pub(crate) fn active_tab(&self) -> Option<&DocumentTab> {
        self.active_tab.and_then(|idx| self.tabs.get(idx))
    }

    pub(crate) fn active_tab_mut(&mut self) -> Option<&mut DocumentTab> {
        self.active_tab.and_then(|idx| self.tabs.get_mut(idx))
    }

    /// Sets the active tab's vertical scroll offset, clamped, and syncs the current page.
    pub(crate) fn set_viewport_scroll_y(
        &mut self,
        scroll_y: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (vw, vh) = self.viewport_dimensions(window);
        if let Some(tab) = self.active_tab_mut() {
            tab.view_state.scroll_offset = scroll_y;
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            tab.sync_current_page_from_scroll(&layout, vh);
        }
        cx.notify();
    }

    /// True while any menu, dropdown, Command Palette, or modal is open.
    /// Wheel scrolling and Ctrl+wheel zoom are blocked in that state.
    pub(crate) fn has_open_overlay(&self) -> bool {
        any_overlay_open(
            self.hamburger_open,
            self.zoom_menu_open,
            self.palette_open,
            self.settings_open,
            self.about_open,
            self.password_prompt.is_some(),
        )
    }

    /// Toolbar height in unscaled (zoom = 1) pixels: the measured height divided by UI zoom,
    /// falling back to the single-row height before the first prepaint.
    pub(crate) fn toolbar_height_px(&self, z: f64) -> f64 {
        let measured = self.toolbar_height.get() as f64;
        if measured > 1.0 && z > 0.0 {
            (measured / z).max(38.0)
        } else {
            38.0
        }
    }

    pub(crate) fn viewport_dimensions(&self, window: &Window) -> (f64, f64) {
        let win = window.viewport_size();
        let z = self.ui_zoom() as f64;
        let sidebar_w = if self.sidebar_mode != SidebarMode::Hidden && self.active_tab().is_some() {
            self.sidebar_width as f64 + 4.0 * z
        } else {
            0.0
        };
        let accent = if self.tabs.is_empty() { 1.0 } else { 2.0 };
        let top_chrome =
            (36.0 + accent + self.toolbar_height_px(z) + if self.find_open { 38.0 } else { 0.0 }) * z;
        let vw = (f32::from(win.width) as f64 - sidebar_w).max(200.0);
        let vh = (f32::from(win.height) as f64 - top_chrome).max(200.0);
        (vw, vh)
    }

    pub(crate) fn close_overlays(&mut self) {
        self.hamburger_open = false;
        self.zoom_menu_open = false;
        self.settings_open = false;
        self.about_open = false;
        self.palette_open = false;
        self.page_jump_editing = false;
    }

    pub(crate) fn toggle_hamburger(&mut self, cx: &mut Context<Self>) {
        let was = self.hamburger_open;
        self.close_overlays();
        self.hamburger_open = !was;
        cx.notify();
    }

    pub(crate) fn open_palette(&mut self, cx: &mut Context<Self>) {
        self.close_overlays();
        self.palette.reset();
        self.palette_open = true;
        cx.notify();
    }

    pub(crate) fn open_find_bar(&mut self, cx: &mut Context<Self>) {
        self.close_overlays();
        self.find_open = true;
        if let Some(tab) = self.active_tab() {
            if !tab.search_query.is_empty() && self.find_input.value.is_empty() {
                self.find_input.set_value(tab.search_query.clone());
            }
        }
        self.find_input.select_all();
        cx.notify();
    }

    pub(crate) fn close_find_bar(&mut self, cx: &mut Context<Self>) {
        self.find_open = false;
        self.find_searching = false;
        self.find_input.clear();
        if let Some(tab) = self.active_tab_mut() {
            tab.search_query.clear();
            tab.search_matches.clear();
            tab.active_match_index = None;
            tab.search_generation = tab.search_generation.wrapping_add(1);
        }
        cx.notify();
    }

    pub(crate) fn begin_page_jump(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let cur = (tab.view_state.current_page + 1).to_string();
        self.close_overlays();
        self.page_jump_editing = true;
        self.page_jump_input.set_value(cur);
        self.page_jump_input.select_all();
        cx.notify();
    }

    pub(crate) fn open_file_dialog(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlays();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title("Open Document")
                        .add_filter(
                            "All Supported Documents",
                            &sumatrust_core::formats::SUPPORTED_EXTENSIONS,
                        );
                    for (label, exts) in sumatrust_core::formats::FORMAT_GROUPS {
                        dialog = dialog.add_filter(label, exts);
                    }
                    // Compound extension: the dialog matches it by the full ".fb2.zip" suffix.
                    dialog = dialog.add_filter("Compressed FictionBook (.fb2.zip)", &["fb2.zip"]);
                    // Compound extensions, matched by the full suffix; never registered in HKCU.
                    dialog = dialog.add_filter(
                        "Compressed Text Files (.txt.gz, .txt.bz2, .txt.xz, .txt.zst)",
                        &["txt.gz", "txt.bz2", "txt.xz", "txt.zst"],
                    );
                    dialog.add_filter("All Files", &["*"]).pick_files()
                })
                .await;

            if let Some(paths) = picked {
                let _ = this.update(cx, |app, cx| {
                    for p in paths {
                        app.open_path_no_window(&p, None, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn open_path(
        &mut self,
        path: &Path,
        password: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_path_no_window(path, password, cx);
        if let Some(tab) = self.active_tab() {
            window.set_window_title(&format!("{} — SumatRustPDF", tab.title));
        }
        self.notify_ipc_title();
    }

    fn open_path_no_window(
        &mut self,
        path: &Path,
        password: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        // Focus existing tab if already open
        if let Some(existing_idx) = self
            .tabs
            .iter()
            .position(|t| t.path.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()))
        {
            self.save_active_session();
            self.active_tab = Some(existing_idx);
            self.toast_message = None;
            cx.notify();
            return;
        }

        match self.engine.open(path, password) {
            Ok((handle, meta)) => {
                self.password_prompt = None;
                self.toast_message = None;
                self.save_active_session();

                let path_str = path.to_string_lossy().to_string();
                let restored_state = self
                    .session_service
                    .get(&path_str)
                    .unwrap_or_else(ViewState::default);

                let tab_id = self.next_tab_id;
                self.next_tab_id += 1;
                let tab = DocumentTab::new(tab_id, handle, meta, restored_state);
                self.tabs.push(tab);
                self.active_tab = Some(self.tabs.len() - 1);

                if let Ok(updated) = self.recent_service.add(&path_str) {
                    self.recent_files = updated;
                }
                sumatrust_win::app_id::add_to_recent_docs(path);
                sumatrust_win::jump_list::rebuild(self.recent_files.clone());

                self.load_outline_async(tab_id, handle, cx);
                cx.notify();
            }
            Err(EngineError::NeedsPassword) => {
                self.password_prompt = Some(PasswordPromptState {
                    path: path.to_path_buf(),
                    input: TextInputState::new(),
                    error: None,
                });
                cx.notify();
            }
            Err(EngineError::WrongPassword) => {
                self.password_prompt = Some(PasswordPromptState {
                    path: path.to_path_buf(),
                    input: TextInputState::new(),
                    error: Some("Incorrect password. Please try again.".to_string()),
                });
                cx.notify();
            }
            Err(e) => {
                self.toast_message = Some(format!("Could not open file: {e}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn submit_password_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, pw)) = self
            .password_prompt
            .as_ref()
            .map(|p| (p.path.clone(), p.input.value.clone()))
        else {
            return;
        };
        self.open_path(&path, Some(&pw), window, cx);
    }

    pub(crate) fn select_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.save_active_session();
        self.active_tab = Some(idx);
        self.page_jump_editing = false;
        if let Some(tab) = self.active_tab() {
            window.set_window_title(&format!("{} — SumatRustPDF", tab.title));
        }
        self.notify_ipc_title();
        cx.notify();
    }

    pub(crate) fn close_tab(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx >= self.tabs.len() {
            return;
        }
        self.save_tab_session(idx);
        let mut removed = self.tabs.remove(idx);
        self.pending_drop_images.extend(removed.drain_all_images());
        self.engine.close(removed.doc_handle);

        if self.tabs.is_empty() {
            self.active_tab = None;
            self.find_open = false;
            window.set_window_title("SumatRustPDF");
        } else {
            let new_idx = match self.active_tab {
                Some(active) if active > idx => active - 1,
                Some(active) if active >= self.tabs.len() => self.tabs.len() - 1,
                Some(active) => active,
                None => 0,
            };
            self.active_tab = Some(new_idx);
            if let Some(tab) = self.active_tab() {
                window.set_window_title(&format!("{} — SumatRustPDF", tab.title));
            }
        }
        self.notify_ipc_title();
        cx.notify();
    }

    pub(crate) fn cycle_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            return;
        }
        let cur = self.active_tab.unwrap_or(0) as isize;
        let len = self.tabs.len() as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        self.select_tab(next, window, cx);
    }

    pub(crate) fn go_to_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (vw, vh) = self.viewport_dimensions(window);
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        if tab.page_count == 0 {
            return;
        }
        let target = page.min(tab.page_count - 1);
        tab.view_state.current_page = target;
        let layout = tab.compute_layout(vw, vh);
        if tab.view_state.view_mode == ViewMode::Continuous {
            tab.view_state.scroll_offset = tab.scroll_offset_for_page(&layout, target);
            tab.clamp_scroll(&layout, vw, vh);
        } else {
            tab.view_state.scroll_offset = 0.0;
            tab.scroll_x = 0.0;
        }
        cx.notify();
    }

    pub(crate) fn next_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.view_state.current_page + 1 < tab.page_count {
            self.go_to_page(tab.view_state.current_page + 1, window, cx);
        }
    }

    pub(crate) fn prev_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.view_state.current_page > 0 {
            self.go_to_page(tab.view_state.current_page - 1, window, cx);
        }
    }

    pub(crate) fn zoom_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vw, vh) = self.viewport_dimensions(window);
        let engine = Arc::clone(&self.engine);
        if let Some(tab) = self.active_tab_mut() {
            tab.zoom_in(vw, vh);
            engine.set_generation(tab.doc_handle, tab.render_generation);
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn zoom_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vw, vh) = self.viewport_dimensions(window);
        let engine = Arc::clone(&self.engine);
        if let Some(tab) = self.active_tab_mut() {
            tab.zoom_out(vw, vh);
            engine.set_generation(tab.doc_handle, tab.render_generation);
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn set_zoom_mode(
        &mut self,
        mode: ZoomMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (vw, vh) = self.viewport_dimensions(window);
        let engine = Arc::clone(&self.engine);
        if let Some(tab) = self.active_tab_mut() {
            tab.set_zoom_mode(mode);
            engine.set_generation(tab.doc_handle, tab.render_generation);
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn set_custom_zoom(
        &mut self,
        zoom: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (vw, vh) = self.viewport_dimensions(window);
        let engine = Arc::clone(&self.engine);
        if let Some(tab) = self.active_tab_mut() {
            tab.set_custom_zoom(zoom);
            engine.set_generation(tab.doc_handle, tab.render_generation);
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn rotate_cw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vw, vh) = self.viewport_dimensions(window);
        let engine = Arc::clone(&self.engine);
        if let Some(tab) = self.active_tab_mut() {
            tab.view_state.rotation = tab.view_state.rotation.rotate_cw();
            let generation = tab.bump_generation();
            engine.set_generation(tab.doc_handle, generation);
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn rotate_ccw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (vw, vh) = self.viewport_dimensions(window);
        let engine = Arc::clone(&self.engine);
        if let Some(tab) = self.active_tab_mut() {
            tab.view_state.rotation = tab.view_state.rotation.rotate_ccw();
            let generation = tab.bump_generation();
            engine.set_generation(tab.doc_handle, generation);
            let layout = tab.compute_layout(vw, vh);
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn set_view_mode(
        &mut self,
        mode: ViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (vw, vh) = self.viewport_dimensions(window);
        if let Some(tab) = self.active_tab_mut() {
            tab.view_state.view_mode = mode;
            let layout = tab.compute_layout(vw, vh);
            if mode == ViewMode::Continuous {
                let p = tab.view_state.current_page;
                tab.view_state.scroll_offset = tab.scroll_offset_for_page(&layout, p);
            } else {
                tab.view_state.scroll_offset = 0.0;
            }
            tab.clamp_scroll(&layout, vw, vh);
            cx.notify();
        }
    }

    pub(crate) fn toggle_view_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.active_tab().map(|t| t.view_state.view_mode) {
            Some(ViewMode::Continuous) => ViewMode::SinglePage,
            _ => ViewMode::Continuous,
        };
        self.set_view_mode(next, window, cx);
    }

    pub(crate) fn set_sidebar_mode(
        &mut self,
        mode: SidebarMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_mode = mode;
        if let Some(tab) = self.active_tab_mut() {
            tab.sidebar_scroll_y = 0.0;
        }
        cx.notify();
    }


    pub(crate) fn reflow_font_settings(&self) -> sumatrust_core::fonts::ReflowFontSettings {
        sumatrust_core::fonts::ReflowFontSettings {
            override_persian_font: self.settings.override_persian_font,
            persian_font: self.settings.persian_font,
            override_english_font: self.settings.override_english_font,
            english_font: self.settings.english_font,
        }
    }

    pub(crate) fn apply_font_settings(&mut self, cx: &mut Context<Self>) {
        let _ = self.settings_store.save(&self.settings);
        self.engine.set_reflow_fonts(self.reflow_font_settings());
        self.reload_reflowable_tabs(cx);
        cx.notify();
    }

    fn reload_reflowable_tabs(&mut self, cx: &mut Context<Self>) {
        let jobs: Vec<(usize, PathBuf, ViewState, f64)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| (i, tab.path.clone(), tab.view_state.clone(), tab.scroll_x))
            .collect();
        for (idx, path, view, scroll_x) in jobs {
            match self.engine.open(&path, None) {
                Ok((handle, meta)) => {
                    if !meta.is_reflowable {
                        self.engine.close(handle);
                        continue;
                    }
                    let tab = &mut self.tabs[idx];
                    let old = tab.doc_handle;
                    let evicted = tab.drain_all_images();
                    self.pending_drop_images.extend(evicted);
                    self.engine.close(old);
                    let tab_id = tab.id;
                    tab.doc_handle = handle;
                    tab.page_count = meta.page_count;
                    tab.page_sizes = meta.page_sizes;
                    tab.view_state = view;
                    if tab.page_count > 0 {
                        tab.view_state.current_page = tab.view_state.current_page.min(tab.page_count - 1);
                    }
                    tab.scroll_x = scroll_x;
                    tab.rendered_pages.clear();
                    tab.rendering_pages.clear();
                    tab.thumbnails.clear();
                    tab.rendering_thumbnails.clear();
                    tab.links_cache.clear();
                    tab.outline_loaded = false;
                    let generation = tab.bump_generation();
                    self.engine.set_generation(handle, generation);
                    self.load_outline_async(tab_id, handle, cx);
                }
                Err(_) => {}
            }
        }
    }

    pub(crate) fn set_accent_color(&mut self, hex: &str, cx: &mut Context<Self>) {
        if self.is_embedded() {
            return;
        }
        self.settings.accent_color = hex.to_string();
        self.theme = Theme::build(self.settings.app_theme, hex);
        let _ = self.settings_store.save(&self.settings);
        cx.notify();
    }

    pub(crate) fn set_app_theme(&mut self, theme: sumatrust_core::persistence::AppTheme, cx: &mut Context<Self>) {
        if self.is_embedded() || self.settings.app_theme == theme {
            return;
        }
        self.settings.app_theme = theme;
        self.theme = Theme::build(theme, &self.settings.accent_color);
        let _ = self.settings_store.save(&self.settings);
        cx.notify();
    }

    pub(crate) fn toggle_app_theme(&mut self, cx: &mut Context<Self>) {
        use sumatrust_core::persistence::AppTheme;
        let next = match self.settings.app_theme {
            AppTheme::Dark => AppTheme::Light,
            AppTheme::Light => AppTheme::Dark,
        };
        self.set_app_theme(next, cx);
    }

    pub(crate) fn set_page_theme(
        &mut self,
        mode: RenderMode,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.page_theme == mode {
            return;
        }
        self.settings.page_theme = mode;
        let _ = self.settings_store.save(&self.settings);

        for tab in &mut self.tabs {
            let evicted = tab.drain_all_images();
            self.pending_drop_images.extend(evicted);
            let generation = tab.bump_generation();
            self.engine.set_generation(tab.doc_handle, generation);
        }
        cx.notify();
    }

    /// Opens a document forwarded from the shell, drag-and-drop, or another instance.
    pub fn open_external_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path(path, None, window, cx);
    }

    /// Entry point for printing (Ctrl+P, toolbar, palette, /print).
    pub fn request_print(&mut self, cx: &mut Context<Self>) {
        self.print_active_document(cx);
    }

    /// Listens for secondary instances that forward their file paths over the named pipe.
    pub fn listen_for_forwarded_instances(
        &mut self,
        rx: std::sync::mpsc::Receiver<sumatrust_win::single_instance::InstanceMessage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
            loop {
                let rx_for_wait = std::sync::Arc::clone(&rx);
                let msg = cx
                    .background_executor()
                    .spawn(async move { rx_for_wait.lock().ok().and_then(|r| r.recv().ok()) })
                    .await;
                let Some(msg) = msg else {
                    break;
                };
                let updated = window_handle.update(cx, |_view, window, cx| {
                    let _ = this.update(cx, |app, cx| {
                        app.close_overlays();
                        for path in &msg.files {
                            app.open_path(path, None, window, cx);
                        }
                        if msg.print && !msg.files.is_empty() {
                            app.print_active_document(cx);
                        }
                        window.activate_window();
                        cx.notify();
                    });
                });
                if updated.is_err() {
                    break;
                }
                sumatrust_win::single_instance::focus_own_window();
            }
        })
        .detach();
    }

    pub(crate) fn toggle_file_associations(&mut self, cx: &mut Context<Self>) {
        let result = if self.assoc_registered {
            sumatrust_win::file_assoc::unregister_file_associations()
        } else {
            sumatrust_win::file_assoc::register_file_associations()
        };
        self.assoc_registered = sumatrust_win::file_assoc::is_registered();
        self.assoc_status = Some(match result {
            Ok(()) if self.assoc_registered => {
                "Registered for the current user. Use Windows Default apps to choose SumatRustPDF as default.".to_string()
            }
            Ok(()) => "File associations removed for the current user.".to_string(),
            Err(e) => format!("Could not update file associations: {e}"),
        });
        sumatrust_win::jump_list::rebuild(self.recent_files.clone());
        cx.notify();
    }

    pub(crate) fn print_active_document(&mut self, cx: &mut Context<Self>) {
        if self.printing {
            self.toast_message = Some("A print job is already in progress.".to_string());
            cx.notify();
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        if !sumatrust_win::print::is_available() {
            self.toast_message = Some("Printing is only available on Windows.".to_string());
            cx.notify();
            return;
        }
        let handle = tab.doc_handle;
        let page_count = tab.page_count;
        let current_page = tab.view_state.current_page;
        let rotation = tab.view_state.rotation;
        let title = tab.title.clone();
        let engine = Arc::clone(&self.engine);
        self.printing = true;
        self.toast_message = Some("Opening the print dialog…".to_string());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    sumatrust_win::print::print_with_dialog(
                        &title,
                        page_count,
                        current_page,
                        |page, scale| {
                            engine
                                .render_page(
                                    handle,
                                    RenderRequest {
                                        page,
                                        scale,
                                        rotation,
                                        mode: RenderMode::Original,
                                        // Never treated as stale by viewport generation bumps.
                                        generation: u64::MAX,
                                    },
                                )
                                .map(|r| (r.width, r.height, r.bgra))
                                .map_err(|e| e.to_string())
                        },
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.printing = false;
                app.toast_message = match outcome {
                    sumatrust_win::print::PrintOutcome::Printed { pages } => {
                        Some(format!("Sent {pages} page(s) to the printer."))
                    }
                    sumatrust_win::print::PrintOutcome::Cancelled => None,
                    sumatrust_win::print::PrintOutcome::Failed(e) => Some(format!("Print failed: {e}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn save_tab_session(&self, idx: usize) {
        if let Some(tab) = self.tabs.get(idx) {
            let path_str = tab.path.to_string_lossy();
            let _ = self.session_service.save(&path_str, &tab.view_state);
        }
    }

    pub(crate) fn save_active_session(&self) {
        if let Some(idx) = self.active_tab {
            self.save_tab_session(idx);
        }
    }

    pub(crate) fn save_all_sessions(&self) {
        for idx in 0..self.tabs.len() {
            self.save_tab_session(idx);
        }
    }

    // --- Async engine tasks ---

    pub(crate) fn ensure_page_rendered(
        &mut self,
        tab_id: u64,
        page: usize,
        scale: f64,
        rotation: Rotation,
        cx: &mut Context<Self>,
    ) {
        let mode = self.settings.page_theme;
        let key = PageRenderKey::new(page, scale, rotation, mode);

        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.rendered_pages.contains_key(&key) || tab.rendering_pages.contains(&key) {
            return;
        }
        tab.rendering_pages.insert(key);
        let handle = tab.doc_handle;
        let generation = tab.render_generation;
        let engine = Arc::clone(&self.engine);

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    engine.render_page(
                        handle,
                        RenderRequest {
                            page,
                            scale,
                            rotation,
                            mode,
                            generation,
                        },
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                let Some(tab) = app.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                match res {
                    Ok(rendered) => {
                        if let Some(buf) =
                            RgbaImage::from_raw(rendered.width, rendered.height, rendered.bgra)
                        {
                            let image = Arc::new(RenderImage::new([Frame::new(buf)]));
                            let evicted = tab.insert_rendered_page(key, image);
                            app.pending_drop_images.extend(evicted);
                            cx.notify();
                        } else {
                            tab.rendering_pages.remove(&key);
                        }
                    }
                    Err(_) => {
                        tab.rendering_pages.remove(&key);
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn ensure_thumbnail_rendered(
        &mut self,
        tab_id: u64,
        page: usize,
        cx: &mut Context<Self>,
    ) {
        let mode = self.settings.page_theme;
        let key = (page, mode);
        let thumb_w = (self.sidebar_width as f64 - 40.0).clamp(90.0, 220.0);

        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.thumbnails.contains_key(&key) || tab.rendering_thumbnails.contains(&key) {
            return;
        }
        let page_w = tab
            .page_sizes
            .get(page)
            .map(|s| s.width.max(1.0))
            .unwrap_or(612.0);
        let scale = (thumb_w / page_w).clamp(0.1, 0.5);
        tab.rendering_thumbnails.insert(key);
        let handle = tab.doc_handle;
        let generation = tab.render_generation;
        let engine = Arc::clone(&self.engine);

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    engine.render_page(
                        handle,
                        RenderRequest {
                            page,
                            scale,
                            rotation: Rotation::Deg0,
                            mode,
                            generation,
                        },
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                let Some(tab) = app.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                match res {
                    Ok(rendered) => {
                        if let Some(buf) =
                            RgbaImage::from_raw(rendered.width, rendered.height, rendered.bgra)
                        {
                            let image = Arc::new(RenderImage::new([Frame::new(buf)]));
                            let evicted = tab.insert_thumbnail(key, image);
                            app.pending_drop_images.extend(evicted);
                            cx.notify();
                        } else {
                            tab.rendering_thumbnails.remove(&key);
                        }
                    }
                    Err(_) => {
                        tab.rendering_thumbnails.remove(&key);
                    }
                }
            });
        })
        .detach();
    }

    fn load_outline_async(
        &mut self,
        tab_id: u64,
        handle: sumatrust_engine::DocHandle,
        cx: &mut Context<Self>,
    ) {
        let engine = Arc::clone(&self.engine);
        cx.spawn(async move |this, cx| {
            let outline = cx
                .background_executor()
                .spawn(async move { engine.outline(handle).unwrap_or_default() })
                .await;

            let _ = this.update(cx, |app, cx| {
                if let Some(tab) = app.tabs.iter_mut().find(|t| t.id == tab_id) {
                    // Expand top-level outline nodes by default for immediate browsing
                    for (idx, item) in outline.iter().enumerate() {
                        if !item.children.is_empty() {
                            tab.expanded_outline_nodes.insert(idx.to_string());
                        }
                    }
                    tab.outline = outline;
                    tab.outline_loaded = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn ensure_links_loaded(&mut self, tab_id: u64, page: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.links_cache.contains_key(&page) || tab.links_loading.contains(&page) {
            return;
        }
        tab.links_loading.insert(page);
        let handle = tab.doc_handle;
        let engine = Arc::clone(&self.engine);

        cx.spawn(async move |this, cx| {
            let links = cx
                .background_executor()
                .spawn(async move { engine.links(handle, page).unwrap_or_default() })
                .await;

            let _ = this.update(cx, |app, cx| {
                if let Some(tab) = app.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.links_loading.remove(&page);
                    tab.links_cache.insert(page, links);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn trigger_search(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.value.trim().to_string();
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        tab.search_generation = tab.search_generation.wrapping_add(1);
        let generation = tab.search_generation;
        tab.search_query = query.clone();
        tab.search_matches.clear();
        tab.active_match_index = None;

        if query.is_empty() {
            self.find_searching = false;
            cx.notify();
            return;
        }

        let tab_id = tab.id;
        let handle = tab.doc_handle;
        let page_count = tab.page_count;
        let engine = Arc::clone(&self.engine);
        self.find_searching = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let matches = cx
                .background_executor()
                .spawn(async move {
                    let mut all: Vec<SearchMatch> = Vec::new();
                    for page in 0..page_count {
                        if let Ok(found) = engine.search_page(handle, page, &query) {
                            all.extend(found);
                        }
                    }
                    all
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if let Some(tab) = app.tabs.iter_mut().find(|t| t.id == tab_id) {
                    if tab.search_generation == generation {
                        let has_any = !matches.is_empty();
                        tab.search_matches = matches;
                        tab.active_match_index = if has_any { Some(0) } else { None };
                        app.find_searching = false;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn next_search_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_page = {
            let Some(tab) = self.active_tab_mut() else {
                return;
            };
            if tab.search_matches.is_empty() {
                return;
            }
            let next = match tab.active_match_index {
                Some(i) => (i + 1) % tab.search_matches.len(),
                None => 0,
            };
            tab.active_match_index = Some(next);
            tab.search_matches[next].page
        };
        self.go_to_page(target_page, window, cx);
    }

    pub(crate) fn prev_search_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_page = {
            let Some(tab) = self.active_tab_mut() else {
                return;
            };
            if tab.search_matches.is_empty() {
                return;
            }
            let prev = match tab.active_match_index {
                Some(0) | None => tab.search_matches.len() - 1,
                Some(i) => i - 1,
            };
            tab.active_match_index = Some(prev);
            tab.search_matches[prev].page
        };
        self.go_to_page(target_page, window, cx);
    }

    pub(crate) fn execute_palette_command(
        &mut self,
        cmd: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette_open = false;
        match cmd {
            PaletteCommand::OpenFile => self.open_file_dialog(window, cx),
            PaletteCommand::CloseTab => {
                if let Some(idx) = self.active_tab {
                    self.close_tab(idx, window, cx);
                }
            }
            PaletteCommand::NextTab => self.cycle_tab(1, window, cx),
            PaletteCommand::PrevTab => self.cycle_tab(-1, window, cx),
            PaletteCommand::Find => self.open_find_bar(cx),
            PaletteCommand::SidebarContents => {
                self.set_sidebar_mode(SidebarMode::Contents, window, cx)
            }
            PaletteCommand::SidebarThumbnails => {
                self.set_sidebar_mode(SidebarMode::Thumbnails, window, cx)
            }
            PaletteCommand::SidebarHide => self.set_sidebar_mode(SidebarMode::Hidden, window, cx),
            PaletteCommand::ZoomFitWidth => self.set_zoom_mode(ZoomMode::FitWidth, window, cx),
            PaletteCommand::ZoomFitPage => self.set_zoom_mode(ZoomMode::FitPage, window, cx),
            PaletteCommand::ZoomActualSize => self.set_zoom_mode(ZoomMode::ActualSize, window, cx),
            PaletteCommand::ZoomIn => self.zoom_in(window, cx),
            PaletteCommand::ZoomOut => self.zoom_out(window, cx),
            PaletteCommand::RotateLeft => self.rotate_ccw(window, cx),
            PaletteCommand::RotateRight => self.rotate_cw(window, cx),
            PaletteCommand::ViewContinuous => {
                self.set_view_mode(ViewMode::Continuous, window, cx)
            }
            PaletteCommand::ViewSinglePage => {
                self.set_view_mode(ViewMode::SinglePage, window, cx)
            }
            PaletteCommand::PageTheme(mode) => self.set_page_theme(mode, window, cx),
            PaletteCommand::ToggleAppTheme => self.toggle_app_theme(cx),
            PaletteCommand::OpenSettings => {
                self.close_overlays();
                self.settings_open = true;
                cx.notify();
            }
            PaletteCommand::PrintDocument => self.print_active_document(cx),
            PaletteCommand::About => {
                self.close_overlays();
                self.about_open = true;
                cx.notify();
            }
            PaletteCommand::Exit => {
                self.save_all_sessions();
                window.remove_window();
            }
            PaletteCommand::OpenRecent(path) => {
                self.open_path(Path::new(&path), None, window, cx);
            }
        }
    }

    fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &ev.keystroke;

        // 1. Password modal captures all keys
        if let Some(prompt) = &mut self.password_prompt {
            match prompt.input.handle_keystroke(ks, false) {
                TextInputOutcome::Submit => {
                    self.submit_password_prompt(window, cx);
                }
                TextInputOutcome::Cancel => {
                    self.password_prompt = None;
                    cx.notify();
                }
                TextInputOutcome::Changed | TextInputOutcome::CursorMoved => {
                    cx.notify();
                }
                _ => {}
            }
            return;
        }

        // 2. Command Palette captures typing + Up/Down/Enter/Esc
        if self.palette_open {
            let items = build_palette_items(&self.recent_files, self.active_tab().is_some());
            let filtered = filter_palette_items(&items, &self.palette.input.value);
            if ks.key == "up" {
                self.palette.move_up(filtered.len().min(12));
                cx.notify();
                return;
            }
            if ks.key == "down" {
                self.palette.move_down(filtered.len().min(12));
                cx.notify();
                return;
            }
            match self.palette.input.handle_keystroke(ks, false) {
                TextInputOutcome::Submit => {
                    if let Some(item) = filtered.get(self.palette.selected_index) {
                        self.execute_palette_command(item.command.clone(), window, cx);
                    }
                }
                TextInputOutcome::Cancel => {
                    self.palette_open = false;
                    cx.notify();
                }
                TextInputOutcome::Changed => {
                    self.palette.selected_index = 0;
                    cx.notify();
                }
                TextInputOutcome::CursorMoved => cx.notify(),
                _ => {}
            }
            return;
        }

        // 3. Inline Page Jump input
        if self.page_jump_editing {
            match self.page_jump_input.handle_keystroke(ks, true) {
                TextInputOutcome::Submit => {
                    if let Ok(num) = self.page_jump_input.value.trim().parse::<usize>() {
                        if num >= 1 {
                            self.go_to_page(num - 1, window, cx);
                        }
                    }
                    self.page_jump_editing = false;
                    cx.notify();
                }
                TextInputOutcome::Cancel => {
                    self.page_jump_editing = false;
                    cx.notify();
                }
                TextInputOutcome::Changed | TextInputOutcome::CursorMoved => cx.notify(),
                _ => {}
            }
            return;
        }

        // 4. Find Bar input
        if self.find_open && !self.settings_open && !self.about_open && !self.hamburger_open {
            match self.find_input.handle_keystroke(ks, false) {
                TextInputOutcome::Submit => {
                    self.next_search_match(window, cx);
                    return;
                }
                TextInputOutcome::SubmitPrev => {
                    self.prev_search_match(window, cx);
                    return;
                }
                TextInputOutcome::Cancel => {
                    self.close_find_bar(cx);
                    return;
                }
                TextInputOutcome::Changed => {
                    self.trigger_search(cx);
                    return;
                }
                TextInputOutcome::CursorMoved => {
                    cx.notify();
                    return;
                }
                TextInputOutcome::Ignored => {}
            }
        }

        // 5. Escape closes any open modal/overlay
        if ks.key == "escape" {
            if self.settings_open || self.about_open || self.hamburger_open || self.zoom_menu_open {
                self.close_overlays();
                cx.notify();
                return;
            }
            if self.toast_message.is_some() {
                self.toast_message = None;
                cx.notify();
                return;
            }
        }

        // 6. Reading navigation & zoom keys (when no ctrl/alt modifier)
        if !ks.modifiers.control && !ks.modifiers.platform && !ks.modifiers.alt {
            match ks.key.as_str() {
                "right" | "pagedown" | "space" => self.next_page(window, cx),
                "left" | "pageup" => self.prev_page(window, cx),
                "+" | "=" => self.zoom_in(window, cx),
                "-" => self.zoom_out(window, cx),
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if ch == "+" || ch == "=" {
                            self.zoom_in(window, cx);
                        } else if ch == "-" {
                            self.zoom_out(window, cx);
                        }
                    }
                }
            }
        }
    }
}

impl Drop for SumatRustApp {
    fn drop(&mut self) {
        self.save_all_sessions();
        for tab in self.tabs.drain(..) {
            self.engine.close(tab.doc_handle);
        }
    }
}

impl Render for SumatRustApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Release evicted GPU textures on the UI thread
        for img in self.pending_drop_images.drain(..) {
            let _ = window.drop_image(img);
        }

        // Scale rem-based text (text_xs/sm/base/lg/xl) with UI zoom.
        // Explicit spx(, z) chrome sizes are scaled separately via spx().
        window.set_rem_size(gpui::px(16.0 * self.ui_zoom()));

        let t = self.theme;
        let titlebar = self.render_titlebar(window, cx);
        let toolbar = self.render_toolbar(window, cx);
        let find_bar = if self.find_open {
            Some(self.render_find_bar(window, cx))
        } else {
            None
        };
        let sidebar = self.render_sidebar(window, cx);
        let viewport = self.render_viewport(window, cx);
        let overlays = self.render_overlays(window, cx);
        let toast = self.toast_message.clone();
        let z = self.ui_zoom();

        div()
            .id("sumatrust-root")
            .font({
                let mut ui_font = gpui::font("Segoe UI");
                ui_font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec!["Vazirmatn".into()]));
                ui_font
            })
            .track_focus(&self.focus_handle)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(t.window_bg)
            .text_color(t.chrome_fg)
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| {
                this.open_file_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(idx) = this.active_tab {
                    this.close_tab(idx, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.cycle_tab(1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                this.cycle_tab(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenFind, _window, cx| {
                if this.active_tab().is_some() {
                    this.open_find_bar(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenPalette, _window, cx| {
                this.open_palette(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleMenu, _window, cx| {
                this.toggle_hamburger(cx);
            }))
            .on_action(cx.listener(|this, _: &PrintDocument, _window, cx| {
                this.print_active_document(cx);
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                let supported: Vec<PathBuf> = paths
                    .paths()
                    .iter()
                    .filter(|p| sumatrust_core::formats::is_supported_document(p))
                    .cloned()
                    .collect();
                if supported.is_empty() {
                    this.toast_message =
                        Some("Drop a supported document (PDF, EPUB, XPS, HTML, MHTML, CHM, TXT, MOBI, CBR, …) to open it.".to_string());
                }
                for p in supported {
                    this.open_path(&p, None, window, cx);
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                if this.resizing_sidebar {
                    let x = f32::from(ev.position.x);
                    this.sidebar_width = x.clamp(160.0, 480.0);
                    cx.notify();
                }
                if let Some(drag) = this.scrollbar_drag {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        // Button was released outside the window.
                        this.scrollbar_drag = None;
                        cx.notify();
                    } else {
                        let delta_y = (f32::from(ev.position.y) - drag.start_mouse_y) as f64;
                        let new_scroll_y = crate::viewport::scroll_y_from_thumb_drag(
                            drag.start_scroll_y,
                            delta_y,
                            drag.track_height,
                            drag.thumb_height,
                            drag.max_scroll,
                        );
                        this.set_viewport_scroll_y(new_scroll_y, window, cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    if this.resizing_sidebar {
                        this.resizing_sidebar = false;
                        cx.notify();
                    }
                    if this.scrollbar_drag.is_some() {
                        this.scrollbar_drag = None;
                        cx.notify();
                    }
                }),
            )
            .child(titlebar)
            .child(toolbar)
            .when_some(find_bar, |el, fb| el.child(fb))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .when_some(sidebar, |el, sb| el.child(sb))
                    .child(viewport),
            )
            .when_some(toast, |el, msg| {
                el.child(
                    div()
                        .id("toast-banner")
                        .absolute()
                        .bottom(spx(16.0, z))
                        .right(spx(16.0, z))
                        .px(spx(14.0, z))
                        .py(spx(8.0, z))
                        .rounded(spx(6.0, z))
                        .bg(t.panel_bg)
                        .border_1()
                        .border_color(t.accent)
                        .shadow(t.menu_shadow())
                        .flex()
                        .items_center()
                        .gap(spx(10.0, z))
                        .text_xs()
                        .text_color(t.chrome_fg)
                        .child(SharedString::from(msg))
                        .child(
                            div()
                                .cursor_pointer()
                                .text_color(t.muted_fg)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, _window, cx| {
                                        this.toast_message = None;
                                        cx.notify();
                                    }),
                                )
                                .child("✕"),
                        ),
                )
            })
            .children(overlays)
    }
}
/// Pure overlay check used by SumatRustApp::has_open_overlay.
pub(crate) fn any_overlay_open(
    hamburger_open: bool,
    zoom_menu_open: bool,
    palette_open: bool,
    settings_open: bool,
    about_open: bool,
    password_prompt_open: bool,
) -> bool {
    hamburger_open
        || zoom_menu_open
        || palette_open
        || settings_open
        || about_open
        || password_prompt_open
}

#[cfg(test)]
mod overlay_tests {
    use super::any_overlay_open;

    #[test]
    fn no_overlay_does_not_block_wheel() {
        assert!(!any_overlay_open(false, false, false, false, false, false));
    }

    #[test]
    fn each_overlay_blocks_wheel() {
        assert!(any_overlay_open(true, false, false, false, false, false), "hamburger");
        assert!(any_overlay_open(false, true, false, false, false, false), "zoom menu");
        assert!(any_overlay_open(false, false, true, false, false, false), "palette");
        assert!(any_overlay_open(false, false, false, true, false, false), "settings");
        assert!(any_overlay_open(false, false, false, false, true, false), "about");
        assert!(any_overlay_open(false, false, false, false, false, true), "password");
    }
}
