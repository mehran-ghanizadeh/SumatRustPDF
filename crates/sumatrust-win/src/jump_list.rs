//! Taskbar jump list: a custom "Recent" category built from `recent.json` plus user tasks.
//! Entirely best-effort; any COM failure is ignored.

/// Maximum recent documents shown in the jump list.
pub const MAX_JUMPLIST_ITEMS: usize = 10;

/// Filters recent paths to existing supported files, capped.
pub fn jumplist_entries(recent: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in recent {
        let path = std::path::Path::new(p);
        if crate::is_supported_document(path) && path.exists() && !out.iter().any(|e| e.eq_ignore_ascii_case(p)) {
            out.push(p.clone());
        }
        if out.len() >= MAX_JUMPLIST_ITEMS {
            break;
        }
    }
    out
}

/// Rebuilds the jump list for this application. Runs COM work on a short-lived background thread.
pub fn rebuild(recent: Vec<String>) {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("SumatRustPDF.JumpList".into())
            .spawn(move || {
                let _ = std::panic::catch_unwind(|| unsafe { rebuild_core(&recent) });
            });
    }
    #[cfg(not(windows))]
    let _ = recent;
}

#[cfg(windows)]
unsafe fn rebuild_core(recent: &[String]) -> windows::core::Result<()> {
    const PKEY_TITLE: windows::Win32::Foundation::PROPERTYKEY = windows::Win32::Foundation::PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
        pid: 2,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemAlloc, CoUninitialize,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
        KDC_RECENT, ShellLink,
    };
    use windows::core::{Interface, PCWSTR};

    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    if exe.is_empty() {
        return Ok(());
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = hr.is_ok();

    let result = (|| -> windows::core::Result<()> {
        unsafe {
            let cdl: ICustomDestinationList =
                CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
            let app_id = crate::wide(crate::APP_USER_MODEL_ID);
            cdl.SetAppID(PCWSTR(app_id.as_ptr()))?;

            let mut max_slots = 0u32;
            let removed: IObjectArray = cdl.BeginList(&mut max_slots)?;
            let mut removed_paths: Vec<String> = Vec::new();
            if let Ok(count) = removed.GetCount() {
                for i in 0..count {
                    if let Ok(link) = removed.GetAt::<IShellLinkW>(i) {
                        let mut buf = [0u16; 1024];
                        if link.GetPath(&mut buf, std::ptr::null_mut(), 0).is_ok() {
                            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                            removed_paths.push(String::from_utf16_lossy(&buf[..len]));
                        }
                    }
                }
            }

            let make_link = |path: &str, args: &str, title: &str, desc: &str| -> windows::core::Result<IShellLinkW> {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                let wpath = crate::wide(path);
                link.SetPath(PCWSTR(wpath.as_ptr()))?;
                if !args.is_empty() {
                    let wargs = crate::wide(args);
                    link.SetArguments(PCWSTR(wargs.as_ptr()))?;
                }
                link.SetIconLocation(PCWSTR(wpath.as_ptr()), 0)?;
                let wdesc = crate::wide(desc);
                link.SetDescription(PCWSTR(wdesc.as_ptr()))?;

                let store: IPropertyStore = link.cast()?;
                let wtitle = crate::wide(title);
                let bytes = wtitle.len() * 2;
                let mem = CoTaskMemAlloc(bytes) as *mut u16;
                if !mem.is_null() {
                    std::ptr::copy_nonoverlapping(wtitle.as_ptr(), mem, wtitle.len());
                    let mut pv = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::default();
                    {
                        let inner = &mut pv.Anonymous.Anonymous;
                        inner.vt = VT_LPWSTR;
                        inner.Anonymous.pwszVal = windows::core::PWSTR(mem);
                    }
                    let _ = store.SetValue(&PKEY_TITLE, &pv);
                    let _ = store.Commit();
                    let _ = PropVariantClear(&mut pv);
                }
                Ok(link)
            };

            // Custom recent category from recent.json.
            let entries = jumplist_entries(recent);
            if !entries.is_empty() {
                let coll: IObjectCollection =
                    CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
                let mut added = 0usize;
                for p in entries.iter().take(max_slots.max(1) as usize) {
                    if removed_paths.iter().any(|r| r.eq_ignore_ascii_case(p)) {
                        continue;
                    }
                    let title = std::path::Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| p.clone());
                    let quoted = format!("\"{p}\"");
                    if let Ok(link) = make_link(&exe, &quoted, &title, p) {
                        if coll.AddObject(&link).is_ok() {
                            added += 1;
                        }
                    }
                }
                if added > 0 {
                    let category = crate::wide("Recent");
                    let arr: IObjectArray = coll.cast()?;
                    let _ = cdl.AppendCategory(PCWSTR(category.as_ptr()), &arr);
                }
            }

            let _ = cdl.AppendKnownCategory(KDC_RECENT);

            // User tasks.
            let tasks: IObjectCollection =
                CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(open) = make_link(&exe, "", "Open…", "Open a document") {
                let _ = tasks.AddObject(&open);
            }
            if let Ok(new_window) = make_link(&exe, "/newwindow", "New window", "Open an additional window") {
                let _ = tasks.AddObject(&new_window);
            }
            let tasks_arr: IObjectArray = tasks.cast()?;
            let _ = cdl.AddUserTasks(&tasks_arr);

            cdl.CommitList()?;
        }
        Ok(())
    })();

    if should_uninit {
        unsafe { CoUninitialize() };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumplist_entries_skip_missing_and_unsupported() {
        let recent = vec![
            "Z:\\definitely\\missing.pdf".to_string(),
            "notes.txt".to_string(),
        ];
        assert!(jumplist_entries(&recent).is_empty());
    }
}
