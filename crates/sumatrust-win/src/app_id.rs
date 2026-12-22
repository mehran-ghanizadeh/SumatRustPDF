//! Process identity for the taskbar and shell recent-documents integration. Best-effort.

/// Sets the explicit AppUserModelID. Call once, before any window is created.
pub fn set_explicit_app_id() {
    #[cfg(windows)]
    unsafe {
        let id = crate::wide(crate::APP_USER_MODEL_ID);
        let _ = windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(
            windows::core::PCWSTR(id.as_ptr()),
        );
    }
}

/// Adds a file to the shell recent-documents store (feeds the taskbar Recent list).
pub fn add_to_recent_docs(path: &std::path::Path) {
    #[cfg(windows)]
    unsafe {
        let p = crate::wide(&path.to_string_lossy());
        windows::Win32::UI::Shell::SHAddToRecentDocs(
            windows::Win32::UI::Shell::SHARD_PATHW.0 as u32,
            Some(p.as_ptr() as *const core::ffi::c_void),
        );
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// Tells the shell that file associations changed.
pub fn notify_associations_changed() {
    #[cfg(windows)]
    unsafe {
        windows::Win32::UI::Shell::SHChangeNotify(
            windows::Win32::UI::Shell::SHCNE_ASSOCCHANGED,
            windows::Win32::UI::Shell::SHCNF_IDLIST,
            None,
            None,
        );
    }
}
