//! Win32 child-window embedding helpers for Visual Studio VSIX tool window hosting.

/// Reparents `hwnd_raw` into a Visual Studio host container HWND and converts it into a
/// borderless `WS_CHILD` window sized to the parent's client area.
#[cfg(windows)]
pub fn reparent_into_container(hwnd_raw: isize, parent_hwnd: isize) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowLongPtrW, MoveWindow, SetParent, SetWindowLongPtrW, SetWindowPos,
        GWL_EXSTYLE, GWL_STYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, WS_BORDER,
        WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DLGFRAME, WS_EX_APPWINDOW,
        WS_EX_CLIENTEDGE, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME, WS_VISIBLE,
    };

    if hwnd_raw == 0 || parent_hwnd == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    let parent = HWND(parent_hwnd as *mut _);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let strip = WS_POPUP.0
            | WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_SYSMENU.0
            | WS_MINIMIZEBOX.0
            | WS_MAXIMIZEBOX.0
            | WS_BORDER.0
            | WS_DLGFRAME.0;
        let new_style =
            (style & !strip) | WS_CHILD.0 | WS_VISIBLE.0 | WS_CLIPCHILDREN.0 | WS_CLIPSIBLINGS.0;
        SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let strip_ex = WS_EX_APPWINDOW.0 | WS_EX_WINDOWEDGE.0 | WS_EX_CLIENTEDGE.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex_style & !strip_ex) as isize);

        let _ = SetParent(hwnd, Some(parent));

        let mut rc = RECT::default();
        if GetClientRect(parent, &mut rc).is_ok() {
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            let _ = MoveWindow(hwnd, 0, 0, w, h, true);
        }
    }
}

#[cfg(not(windows))]
pub fn reparent_into_container(_hwnd_raw: isize, _parent_hwnd: isize) {}

/// Resizes an embedded child HWND to the given physical pixel dimensions.
#[cfg(windows)]
pub fn resize_hwnd(hwnd_raw: isize, width: i32, height: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::MoveWindow;

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    let w = width.max(1);
    let h = height.max(1);
    unsafe {
        let _ = MoveWindow(hwnd, 0, 0, w, h, true);
    }
}

#[cfg(not(windows))]
pub fn resize_hwnd(_hwnd_raw: isize, _width: i32, _height: i32) {}

/// Moves Win32 keyboard focus to the embedded child HWND.
#[cfg(windows)]
pub fn focus_hwnd(hwnd_raw: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let _ = SetFocus(Some(hwnd));
    }
}

#[cfg(not(windows))]
pub fn focus_hwnd(_hwnd_raw: isize) {}
