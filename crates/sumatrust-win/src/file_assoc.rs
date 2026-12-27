//! Opt-in, per-user (HKCU) file-handler registration. No administrator rights required.
//! Registers the `SumatRustPDF.Document` ProgID with open/print verbs, lists it under
//! OpenWithProgids for each supported extension, and publishes application capabilities so
//! SumatRustPDF appears in Windows "Default apps". It never forces itself as the default.

pub const PROG_ID: &str = "SumatRustPDF.Document";
pub const CAPABILITIES_PATH: &str = "Software\\SumatRustPDF\\Capabilities";

/// Registry key paths (relative to HKEY_CURRENT_USER) touched by registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationKeys {
    pub prog_id: String,
    pub prog_id_open_command: String,
    pub prog_id_print_command: String,
    pub open_with_progids: Vec<String>,
    pub application: String,
    pub capabilities: String,
    pub capability_file_associations: String,
    pub registered_applications: String,
}

pub fn registration_keys() -> RegistrationKeys {
    let prog_id = format!("Software\\Classes\\{PROG_ID}");
    RegistrationKeys {
        prog_id_open_command: format!("{prog_id}\\shell\\open\\command"),
        prog_id_print_command: format!("{prog_id}\\shell\\print\\command"),
        prog_id,
        open_with_progids: crate::supported_extensions_dotted()
            .iter()
            .map(|ext| format!("Software\\Classes\\{ext}\\OpenWithProgids"))
            .collect(),
        application: "Software\\Classes\\Applications\\SumatRustPDF.exe".to_string(),
        capabilities: CAPABILITIES_PATH.to_string(),
        capability_file_associations: format!("{CAPABILITIES_PATH}\\FileAssociations"),
        registered_applications: "Software\\RegisteredApplications".to_string(),
    }
}

/// Command line registered for the open verb.
pub fn open_command(exe: &str) -> String {
    format!("\"{exe}\" \"%1\"")
}

/// Command line registered for the print verb.
pub fn print_command(exe: &str) -> String {
    format!("\"{exe}\" /print \"%1\"")
}

#[cfg(windows)]
mod registry {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_NONE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    };

    fn create(path: &str) -> Option<HKEY> {
        let w = crate::wide(path);
        let mut key = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(w.as_ptr()),
                None,
                windows::core::PCWSTR::null(),
                Default::default(),
                KEY_READ | KEY_WRITE,
                None,
                &mut key,
                None,
            )
        };
        (status == ERROR_SUCCESS).then_some(key)
    }

    fn open(path: &str) -> Option<HKEY> {
        let w = crate::wide(path);
        let mut key = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(w.as_ptr()),
                None,
                KEY_READ | KEY_WRITE,
                &mut key,
            )
        };
        (status == ERROR_SUCCESS).then_some(key)
    }

    fn exists(path: &str) -> bool {
        match open(path) {
            Some(k) => {
                unsafe {
                    let _ = RegCloseKey(k);
                }
                true
            }
            None => false,
        }
    }

    pub fn set_string(path: &str, name: &str, value: &str) -> bool {
        let Some(key) = create(path) else {
            return false;
        };
        let n = crate::wide(name);
        let v = crate::wide(value);
        let bytes = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2) };
        let status = unsafe {
            RegSetValueExW(
                key,
                windows::core::PCWSTR(n.as_ptr()),
                None,
                REG_SZ,
                Some(bytes),
            )
        };
        unsafe {
            let _ = RegCloseKey(key);
        }
        status == ERROR_SUCCESS
    }

    pub fn set_none(path: &str, name: &str) -> bool {
        let Some(key) = create(path) else {
            return false;
        };
        let n = crate::wide(name);
        let status =
            unsafe { RegSetValueExW(key, windows::core::PCWSTR(n.as_ptr()), None, REG_NONE, None) };
        unsafe {
            let _ = RegCloseKey(key);
        }
        status == ERROR_SUCCESS
    }

    pub fn delete_value(path: &str, name: &str) {
        if let Some(key) = open(path) {
            let n = crate::wide(name);
            unsafe {
                let _ = RegDeleteValueW(key, windows::core::PCWSTR(n.as_ptr()));
                let _ = RegCloseKey(key);
            }
        }
    }

    pub fn delete_tree(path: &str) {
        let w = crate::wide(path);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, windows::core::PCWSTR(w.as_ptr()));
        }
    }

    pub fn key_exists(path: &str) -> bool {
        exists(path)
    }
}

/// Registers SumatRustPDF as an available handler for PDF/EPUB/XPS/CBZ/FB2 (current user only).
pub fn register_file_associations() -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| format!("cannot locate executable: {e}"))?;
        let exe = exe.to_string_lossy().to_string();
        let k = registration_keys();
        let icon = format!("\"{exe}\",0");

        let mut ok = true;
        ok &= registry::set_string(&k.prog_id, "", "SumatRustPDF Document");
        ok &= registry::set_string(&k.prog_id, "FriendlyTypeName", "SumatRustPDF Document");
        ok &= registry::set_string(&format!("{}\\DefaultIcon", k.prog_id), "", &icon);
        ok &= registry::set_string(&k.prog_id_open_command, "", &open_command(&exe));
        ok &= registry::set_string(&k.prog_id_print_command, "", &print_command(&exe));

        for key in &k.open_with_progids {
            ok &= registry::set_none(key, PROG_ID);
        }

        ok &= registry::set_string(&k.application, "FriendlyAppName", crate::APP_NAME);
        ok &= registry::set_string(
            &format!("{}\\shell\\open\\command", k.application),
            "",
            &open_command(&exe),
        );
        ok &= registry::set_string(&format!("{}\\DefaultIcon", k.application), "", &icon);
        for ext in crate::supported_extensions_dotted() {
            ok &= registry::set_string(&format!("{}\\SupportedTypes", k.application), &ext, "");
        }

        ok &= registry::set_string(&k.capabilities, "ApplicationName", crate::APP_NAME);
        ok &= registry::set_string(
            &k.capabilities,
            "ApplicationDescription",
            "Fast, calm reader for PDF, EPUB, XPS, OXPS, CBZ, FB2, HTML, MHTML, CHM, and TXT documents.",
        );
        for ext in crate::supported_extensions_dotted() {
            ok &= registry::set_string(&k.capability_file_associations, &ext, PROG_ID);
        }
        ok &= registry::set_string(&k.registered_applications, crate::APP_NAME, CAPABILITIES_PATH);

        crate::app_id::notify_associations_changed();
        if ok {
            Ok(())
        } else {
            Err("Some registry entries could not be written.".to_string())
        }
    }
    #[cfg(not(windows))]
    {
        Err("File association registration is only supported on Windows.".to_string())
    }
}

/// Removes everything written by [`register_file_associations`].
pub fn unregister_file_associations() -> Result<(), String> {
    #[cfg(windows)]
    {
        let k = registration_keys();
        for key in &k.open_with_progids {
            registry::delete_value(key, PROG_ID);
        }
        registry::delete_tree(&k.prog_id);
        registry::delete_tree(&k.application);
        registry::delete_tree("Software\\SumatRustPDF");
        registry::delete_value(&k.registered_applications, crate::APP_NAME);
        crate::app_id::notify_associations_changed();
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("File association registration is only supported on Windows.".to_string())
    }
}

/// Whether the ProgID is currently registered for the current user.
pub fn is_registered() -> bool {
    #[cfg(windows)]
    {
        registry::key_exists(&registration_keys().prog_id_open_command)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Opens the Windows "Default apps" settings page (best-effort).
pub fn open_default_apps_page() {
    let _ = std::process::Command::new("explorer.exe")
        .arg("ms-settings:defaultapps")
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_key_paths_are_hkcu_relative() {
        let k = registration_keys();
        assert_eq!(k.prog_id, "Software\\Classes\\SumatRustPDF.Document");
        assert_eq!(
            k.prog_id_open_command,
            "Software\\Classes\\SumatRustPDF.Document\\shell\\open\\command"
        );
        assert_eq!(k.open_with_progids.len(), 22);
        assert_eq!(k.open_with_progids[0], "Software\\Classes\\.pdf\\OpenWithProgids");
        assert_eq!(k.open_with_progids[13], "Software\\Classes\\.txt\\OpenWithProgids");
        assert!(k.open_with_progids.contains(&"Software\\Classes\\.chm\\OpenWithProgids".to_string()));
        assert_eq!(k.application, "Software\\Classes\\Applications\\SumatRustPDF.exe");
        assert_eq!(
            k.capability_file_associations,
            "Software\\SumatRustPDF\\Capabilities\\FileAssociations"
        );
        assert_eq!(k.registered_applications, "Software\\RegisteredApplications");
    }

    #[test]
    fn commands_quote_paths() {
        assert_eq!(
            open_command("C:\\Apps\\SumatRustPDF.exe"),
            "\"C:\\Apps\\SumatRustPDF.exe\" \"%1\""
        );
        assert_eq!(
            print_command("C:\\Apps\\SumatRustPDF.exe"),
            "\"C:\\Apps\\SumatRustPDF.exe\" /print \"%1\""
        );
    }
}
