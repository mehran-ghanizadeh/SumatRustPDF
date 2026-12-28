//! Duplex Named Pipe IPC client for Visual Studio VSIX live theme sync and control.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::mpsc::{self, Receiver, Sender};

/// Commands received from the Visual Studio extension over the Named Pipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum IpcCommand {
    SetTheme {
        bg: String,
        fg: String,
        accent: String,
    },
    Resize {
        width: i32,
        height: i32,
    },
    Focus,
    OpenFile {
        path: String,
    },
    Shutdown,
}

/// Events sent from SumatRustPDF to the Visual Studio extension over the Named Pipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum IpcOutbound {
    Ready,
    TitleChanged { title: String },
    FocusChanged { focused: bool },
}

/// Parses one newline-delimited JSON IPC message. Supports both `"type"` and `"cmd"` as discriminator.
pub fn parse_ipc_command(line: &str) -> Option<IpcCommand> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(cmd) = serde_json::from_str::<IpcCommand>(trimmed) {
        return Some(cmd);
    }
    let mut val: Value = serde_json::from_str(trimmed).ok()?;
    let obj = val.as_object_mut()?;
    if !obj.contains_key("type") {
        if let Some(cmd_name) = obj.remove("cmd") {
            obj.insert("type".to_string(), cmd_name);
        }
    }
    serde_json::from_value::<IpcCommand>(val).ok()
}

pub fn serialize_ipc_outbound(msg: &IpcOutbound) -> Option<String> {
    serde_json::to_string(msg).ok()
}

/// Duplex Named Pipe client using overlapped Win32 I/O so reads and writes never deadlock each other.
pub struct IpcClient {
    rx: Receiver<IpcCommand>,
    tx: Sender<String>,
}

impl IpcClient {
    pub fn try_recv(&self) -> Option<IpcCommand> {
        self.rx.try_recv().ok()
    }

    pub fn send(&self, msg: &IpcOutbound) {
        if let Some(line) = serialize_ipc_outbound(msg) {
            let _ = self.tx.send(line);
        }
    }

    #[cfg(windows)]
    pub fn connect(pipe_name: &str) -> Option<Self> {
        use std::sync::Arc;
        use std::time::Duration;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_IO_PENDING, HANDLE, INVALID_HANDLE_VALUE,
        };
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, ReadFile, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_OVERLAPPED,
            FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
        };
        use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
        use windows::Win32::System::Threading::CreateEventW;

        struct PipeHandle(HANDLE);
        unsafe impl Send for PipeHandle {}
        unsafe impl Sync for PipeHandle {}
        impl Drop for PipeHandle {
            fn drop(&mut self) {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }

        let full_name = if pipe_name.starts_with(r"\\.\pipe\") {
            pipe_name.to_string()
        } else {
            format!(r"\\.\pipe\{pipe_name}")
        };
        let wide: Vec<u16> = full_name.encode_utf16().chain(std::iter::once(0)).collect();

        let mut handle = INVALID_HANDLE_VALUE;
        for _ in 0..40 {
            let res = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_OVERLAPPED.0),
                    None,
                )
            };
            if let Ok(h) = res {
                if h != INVALID_HANDLE_VALUE {
                    handle = h;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        if handle == INVALID_HANDLE_VALUE {
            return None;
        }

        let shared = Arc::new(PipeHandle(handle));
        let (in_tx, in_rx) = mpsc::channel::<IpcCommand>();
        let (out_tx, out_rx) = mpsc::channel::<String>();

        // Reader thread: forwards commands and emits Shutdown on pipe EOF / disconnect.
        let reader_handle = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("sumatrust-ipc-reader".into())
            .spawn(move || {
                let Ok(ev) = (unsafe { CreateEventW(None, true, false, None) }) else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let mut line_buf = Vec::<u8>::with_capacity(1024);

                loop {
                    let mut ov = OVERLAPPED {
                        hEvent: ev,
                        ..Default::default()
                    };
                    let mut n: u32 = 0;
                    let ok = unsafe {
                        ReadFile(
                            reader_handle.0,
                            Some(&mut buf),
                            Some(&mut n),
                            Some(&mut ov),
                        )
                    };
                    let bytes_read = match ok {
                        Ok(()) => n as usize,
                        Err(_) => {
                            if unsafe { GetLastError() } == ERROR_IO_PENDING {
                                let mut transferred: u32 = 0;
                                if unsafe {
                                    GetOverlappedResult(reader_handle.0, &ov, &mut transferred, true)
                                }
                                .is_err()
                                {
                                    break;
                                }
                                transferred as usize
                            } else {
                                break;
                            }
                        }
                    };
                    if bytes_read == 0 {
                        break;
                    }
                    for &b in &buf[..bytes_read] {
                        if b == b'\n' {
                            if let Ok(s) = std::str::from_utf8(&line_buf) {
                                if let Some(cmd) = parse_ipc_command(s) {
                                    if in_tx.send(cmd).is_err() {
                                        unsafe {
                                            let _ = CloseHandle(ev);
                                        }
                                        return;
                                    }
                                }
                            }
                            line_buf.clear();
                        } else if b != b'\r' {
                            line_buf.push(b);
                        }
                    }
                }
                let _ = in_tx.send(IpcCommand::Shutdown);
                unsafe {
                    let _ = CloseHandle(ev);
                }
            })
            .ok();

        // Writer thread
        let writer_handle = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("sumatrust-ipc-writer".into())
            .spawn(move || {
                let Ok(ev) = (unsafe { CreateEventW(None, true, false, None) }) else {
                    return;
                };
                while let Ok(mut line) = out_rx.recv() {
                    line.push('\n');
                    let bytes = line.as_bytes();
                    let mut written_total = 0usize;
                    while written_total < bytes.len() {
                        let mut ov = OVERLAPPED {
                            hEvent: ev,
                            ..Default::default()
                        };
                        let mut n: u32 = 0;
                        let slice = &bytes[written_total..];
                        let ok = unsafe {
                            WriteFile(
                                writer_handle.0,
                                Some(slice),
                                Some(&mut n),
                                Some(&mut ov),
                            )
                        };
                        let step = match ok {
                            Ok(()) => n as usize,
                            Err(_) => {
                                if unsafe { GetLastError() } == ERROR_IO_PENDING {
                                    let mut transferred: u32 = 0;
                                    if unsafe {
                                        GetOverlappedResult(
                                            writer_handle.0,
                                            &ov,
                                            &mut transferred,
                                            true,
                                        )
                                    }
                                    .is_err()
                                    {
                                        unsafe {
                                            let _ = CloseHandle(ev);
                                        }
                                        return;
                                    }
                                    transferred as usize
                                } else {
                                    unsafe {
                                        let _ = CloseHandle(ev);
                                    }
                                    return;
                                }
                            }
                        };
                        if step == 0 {
                            break;
                        }
                        written_total += step;
                    }
                }
                unsafe {
                    let _ = CloseHandle(ev);
                }
            })
            .ok();

        Some(Self {
            rx: in_rx,
            tx: out_tx,
        })
    }

    #[cfg(not(windows))]
    pub fn connect(_pipe_name: &str) -> Option<Self> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipc_commands_with_type_and_cmd_aliases() {
        assert_eq!(
            parse_ipc_command(r##"{"type":"setTheme","bg":"#1E1E1E","fg":"#F1F1F1","accent":"#007ACC"}"##),
            Some(IpcCommand::SetTheme {
                bg: "#1E1E1E".into(),
                fg: "#F1F1F1".into(),
                accent: "#007ACC".into(),
            })
        );
        assert_eq!(
            parse_ipc_command(r#"{"cmd":"resize","width":640,"height":480}"#),
            Some(IpcCommand::Resize {
                width: 640,
                height: 480
            })
        );
        assert_eq!(parse_ipc_command(r#"{"type":"focus"}"#), Some(IpcCommand::Focus));
        assert_eq!(
            parse_ipc_command(r#"{"type":"openFile","path":"C:\\book.pdf"}"#),
            Some(IpcCommand::OpenFile {
                path: r"C:\book.pdf".into()
            })
        );
        assert_eq!(
            parse_ipc_command(r#"{"type":"shutdown"}"#),
            Some(IpcCommand::Shutdown)
        );
        assert_eq!(parse_ipc_command(""), None);
        assert_eq!(parse_ipc_command("not json"), None);
    }

    #[test]
    fn serializes_outbound_messages() {
        assert_eq!(
            serialize_ipc_outbound(&IpcOutbound::Ready).as_deref(),
            Some(r#"{"type":"ready"}"#)
        );
        assert_eq!(
            serialize_ipc_outbound(&IpcOutbound::TitleChanged {
                title: "guide.pdf".into()
            })
            .as_deref(),
            Some(r#"{"type":"titleChanged","title":"guide.pdf"}"#)
        );
    }
}
