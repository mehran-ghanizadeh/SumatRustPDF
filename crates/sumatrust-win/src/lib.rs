//! Windows integration crate (Phase 5: single-instance, jump list, HKCU file registration, GDI printing).

pub const APP_USER_MODEL_ID: &str = "byAI.SumatRustPDF";

pub mod app_id {
    /// Sets the process explicit AppUserModelID (Phase 5).
    pub fn set_explicit_app_id() {}
}

pub mod single_instance {
    /// Named mutex + named pipe single-instance gate (Phase 5).
    pub struct SingleInstanceGate;

    impl SingleInstanceGate {
        pub fn try_acquire_primary() -> bool {
            true
        }
    }
}

pub mod jump_list {
    /// Windows taskbar jump list builder (Phase 5).
    pub fn rebuild(_is_registered: bool) {}
}

pub mod file_assoc {
    /// Opt-in HKCU ProgID registration for PDF/EPUB/XPS/CBZ/FB2 (Phase 5).
    pub fn is_registered() -> bool {
        false
    }
}

pub mod print {
    /// Native Windows print dialog + GDI page printing (Phase 5).
    pub fn is_available() -> bool {
        cfg!(windows)
    }
}
