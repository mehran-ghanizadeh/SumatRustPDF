//! Single-instance gate: a per-session named mutex decides the primary instance; secondary
//! launches forward their file paths to the primary over a named pipe and exit.
//!
//! Message framing: newline-separated UTF-8 paths. An empty payload means "just focus".

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

pub const MUTEX_NAME: &str = "Local\\SumatRustPDF.SingleInstance";
pub const PIPE_NAME: &str = "\\\\.\\pipe\\SumatRustPDF.SingleInstance";

/// One message forwarded from a secondary instance.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstanceMessage {
    pub files: Vec<PathBuf>,
    pub print: bool,
}

/// Serializes a message: optional `/print` marker line followed by one path per line.
pub fn encode_message(files: &[String], print: bool) -> String {
    let mut out = String::new();
    if print {
        out.push_str("/print\n");
    }
    for f in files {
        let clean = f.replace(['\r', '\n'], "");
        if !clean.is_empty() {
            out.push_str(&clean);
            out.push('\n');
        }
    }
    out
}

/// Parses a forwarded payload.
pub fn decode_message(payload: &str) -> InstanceMessage {
    let mut msg = InstanceMessage::default();
    for line in payload.split('\n') {
        let line = line.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("/print") {
            msg.print = true;
            continue;
        }
        msg.files.push(PathBuf::from(line));
    }
    msg
}

/// Outcome of the single-instance check.
pub enum InstanceRole {
    /// This process is the primary instance. Dropping the guard releases the mutex.
    Primary(PrimaryGuard),
    /// Another instance is running and received our forwarded message.
    Forwarded,
    /// Another instance holds the mutex but did not answer on the pipe; continue standalone.
    PrimaryUnavailable,
}

pub struct PrimaryGuard {
    #[cfg(windows)]
    mutex: windows::Win32::Foundation::HANDLE,
}

// The mutex handle is only closed on drop; it is safe to move between threads.
unsafe impl Send for PrimaryGuard {}

impl Drop for PrimaryGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.mutex);
        }
    }
}

/// Tries to become the primary instance; otherwise forwards `files` to the running primary.
pub fn acquire_or_forward(files: &[String], print: bool) -> InstanceRole {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;

        let name = crate::wide(MUTEX_NAME);
        let handle = match CreateMutexW(None, true, windows::core::PCWSTR(name.as_ptr())) {
            Ok(h) => h,
            Err(_) => return InstanceRole::Primary(PrimaryGuard { mutex: Default::default() }),
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            let payload = encode_message(files, print);
            if send_to_primary(&payload, 3000) {
                InstanceRole::Forwarded
            } else {
                InstanceRole::PrimaryUnavailable
            }
        } else {
            InstanceRole::Primary(PrimaryGuard { mutex: handle })
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (files, print);
        InstanceRole::Primary(PrimaryGuard {})
    }
}

#[cfg(windows)]
unsafe fn send_to_primary(payload: &str, timeout_ms: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_MODE, OPEN_EXISTING, WriteFile,
    };
    use windows::Win32::System::Pipes::WaitNamedPipeW;

    let name = crate::wide(PIPE_NAME);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
    loop {
        let opened = unsafe {
            CreateFileW(
                windows::core::PCWSTR(name.as_ptr()),
                windows::Win32::Foundation::GENERIC_WRITE.0,
                FILE_SHARE_MODE(0),
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        if let Ok(h) = opened {
            let bytes = payload.as_bytes();
            let mut written = 0u32;
            let ok = unsafe { WriteFile(h, Some(bytes), Some(&mut written), None) }.is_ok();
            unsafe {
                let _ = CloseHandle(h);
            }
            return ok;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        unsafe {
            let _ = WaitNamedPipeW(windows::core::PCWSTR(name.as_ptr()), 250);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Starts the primary instance's background pipe listener. Received messages are delivered
/// through the returned channel.
pub fn start_listener() -> Receiver<InstanceMessage> {
    let (tx, rx) = std::sync::mpsc::channel::<InstanceMessage>();
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("SumatRustPDF.PipeListener".into())
            .spawn(move || server_loop(tx));
    }
    #[cfg(not(windows))]
    {
        std::mem::forget(tx);
    }
    rx
}

#[cfg(windows)]
fn server_loop(tx: std::sync::mpsc::Sender<InstanceMessage>) {
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::ReadFile;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_INBOUND;
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe,         PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    let name = crate::wide(PIPE_NAME);
    loop {
        let pipe = unsafe {
            CreateNamedPipeW(
                windows::core::PCWSTR(name.as_ptr()),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                64 * 1024,
                64 * 1024,
                0,
                None,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            std::thread::sleep(std::time::Duration::from_millis(500));
            continue;
        }

        let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok();
        if connected {
            let mut data: Vec<u8> = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let mut read = 0u32;
                let ok = unsafe { ReadFile(pipe, Some(&mut buf), Some(&mut read), None) }.is_ok();
                if !ok || read == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..read as usize]);
                if data.len() > 4 * 1024 * 1024 {
                    break;
                }
            }
            let payload = String::from_utf8_lossy(&data).to_string();
            if tx.send(decode_message(&payload)).is_err() {
                unsafe {
                    let _ = DisconnectNamedPipe(pipe);
                    let _ = CloseHandle(pipe);
                }
                return;
            }
        }
        unsafe {
            let _ = DisconnectNamedPipe(pipe);
            let _ = CloseHandle(pipe);
        }
    }
}

/// Brings this process's top-level window to the foreground (restoring it if minimized).
pub fn focus_own_window() {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::core::BOOL;
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE,
            SetForegroundWindow, ShowWindow,
        };

        struct Ctx {
            pid: u32,
            found: HWND,
        }
        unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid == ctx.pid && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                ctx.found = hwnd;
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut ctx = Ctx {
            pid: std::process::id(),
            found: HWND::default(),
        };
        unsafe {
            let _ = EnumWindows(Some(callback), LPARAM(&mut ctx as *mut Ctx as isize));
            if !ctx.found.is_invalid() {
                if IsIconic(ctx.found).as_bool() {
                    let _ = ShowWindow(ctx.found, SW_RESTORE);
                }
                let _ = SetForegroundWindow(ctx.found);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_framing_round_trip() {
        let files = vec!["C:\\Docs\\a.pdf".to_string(), "D:\\book.epub".to_string()];
        let encoded = encode_message(&files, false);
        assert_eq!(encoded, "C:\\Docs\\a.pdf\nD:\\book.epub\n");
        let decoded = decode_message(&encoded);
        assert_eq!(decoded.files, vec![PathBuf::from("C:\\Docs\\a.pdf"), PathBuf::from("D:\\book.epub")]);
        assert!(!decoded.print);
    }

    #[test]
    fn empty_payload_means_focus_only() {
        assert!(decode_message("").files.is_empty());
        assert!(decode_message("\n").files.is_empty());
        assert_eq!(encode_message(&[], false), "");
    }

    #[test]
    fn print_marker_is_preserved() {
        let encoded = encode_message(&["x.pdf".to_string()], true);
        let decoded = decode_message(&encoded);
        assert!(decoded.print);
        assert_eq!(decoded.files, vec![PathBuf::from("x.pdf")]);
    }

    #[test]
    fn instance_names_match_spec() {
        assert_eq!(MUTEX_NAME, "Local\\SumatRustPDF.SingleInstance");
        assert_eq!(PIPE_NAME, "\\\\.\\pipe\\SumatRustPDF.SingleInstance");
    }
}
