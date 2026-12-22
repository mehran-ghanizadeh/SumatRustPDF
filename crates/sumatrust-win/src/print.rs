//! Native Windows printing: `PrintDlgW` page-range dialog + GDI (`StartDocW`, `StartPage`,
//! `StretchDIBits`, `EndPage`, `EndDoc`). The dialog and spooling run on a background thread.

/// Selection returned by the print dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintSelection {
    /// 0-based inclusive page indices to print, in order.
    pub pages: Vec<usize>,
    pub copies: u16,
}

/// Outcome of a print job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintOutcome {
    Printed { pages: usize },
    Cancelled,
    Failed(String),
}

/// Resolves the dialog's page-range choice into 0-based page indices.
///
/// `flags_pagenums` / `flags_current` mirror PD_PAGENUMS / PD_CURRENTPAGE (or PD_SELECTION).
/// `from` and `to` are 1-based as entered by the user.
pub fn resolve_page_range(
    page_count: usize,
    current_page: usize,
    flags_pagenums: bool,
    flags_current: bool,
    from: u16,
    to: u16,
) -> Vec<usize> {
    if page_count == 0 {
        return Vec::new();
    }
    if flags_current {
        return vec![current_page.min(page_count - 1)];
    }
    if flags_pagenums {
        let mut a = (from.max(1) as usize).min(page_count);
        let mut b = (to.max(1) as usize).min(page_count);
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        return (a - 1..b).collect();
    }
    (0..page_count).collect()
}

/// Computes the destination rectangle (x, y, w, h) in printer pixels that fits a bitmap of
/// `img_w` x `img_h` into `area_w` x `area_h`, centered, preserving aspect ratio.
pub fn fit_rect(img_w: u32, img_h: u32, area_w: i32, area_h: i32) -> (i32, i32, i32, i32) {
    let iw = img_w.max(1) as f64;
    let ih = img_h.max(1) as f64;
    let aw = area_w.max(1) as f64;
    let ah = area_h.max(1) as f64;
    let scale = (aw / iw).min(ah / ih);
    let w = (iw * scale).round().max(1.0) as i32;
    let h = (ih * scale).round().max(1.0) as i32;
    ((area_w - w) / 2, (area_h - h) / 2, w, h)
}

/// Render scale (relative to 72 dpi PDF points) for a printer DPI, capped at 300 DPI.
pub fn print_render_scale(printer_dpi_x: i32) -> f64 {
    let dpi = if printer_dpi_x <= 0 { 300 } else { printer_dpi_x.min(300) };
    (dpi as f64 / 72.0).max(1.0)
}

pub fn is_available() -> bool {
    cfg!(windows)
}

/// Shows the print dialog and prints the chosen pages. `render` is called for each 0-based page
/// with a render scale and must return `(width, height, bgra_top_down)`.
///
/// Must be called from a background thread (it blocks while the dialog is open).
pub fn print_with_dialog<F>(
    document_name: &str,
    page_count: usize,
    current_page: usize,
    mut render: F,
) -> PrintOutcome
where
    F: FnMut(usize, f64) -> Result<(u32, u32, Vec<u8>), String>,
{
    #[cfg(windows)]
    {
        imp::print_with_dialog(document_name, page_count, current_page, &mut render)
    }
    #[cfg(not(windows))]
    {
        let _ = (document_name, page_count, current_page, &mut render);
        PrintOutcome::Failed("Printing is only supported on Windows.".to_string())
    }
}

#[cfg(windows)]
mod imp {
    use super::{PrintOutcome, fit_rect, print_render_scale, resolve_page_range};
    use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps,
        HALFTONE, HORZRES, LOGPIXELSX, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
    };
    use windows::Win32::Storage::Xps::{DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
    use windows::Win32::UI::Controls::Dialogs::{
        PD_CURRENTPAGE, PD_DISABLEPRINTTOFILE, PD_HIDEPRINTTOFILE, PD_NOSELECTION, PD_PAGENUMS,
        PD_RETURNDC, PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGEX_FLAGS, PRINTDLGW, PrintDlgW,
    };

    pub fn print_with_dialog(
        document_name: &str,
        page_count: usize,
        current_page: usize,
        render: &mut dyn FnMut(usize, f64) -> Result<(u32, u32, Vec<u8>), String>,
    ) -> PrintOutcome {
        if page_count == 0 {
            return PrintOutcome::Failed("The document has no pages.".to_string());
        }

        let mut pd = PRINTDLGW {
            lStructSize: std::mem::size_of::<PRINTDLGW>() as u32,
            Flags: PD_RETURNDC
                | PD_NOSELECTION
                | PD_HIDEPRINTTOFILE
                | PD_DISABLEPRINTTOFILE
                | PD_USEDEVMODECOPIESANDCOLLATE,
            nFromPage: 1,
            nToPage: page_count.min(u16::MAX as usize) as u16,
            nMinPage: 1,
            nMaxPage: page_count.min(u16::MAX as usize) as u16,
            nCopies: 1,
            ..Default::default()
        };

        let ok = unsafe { PrintDlgW(&mut pd) }.as_bool();
        if !ok {
            free_handles(&pd);
            return PrintOutcome::Cancelled;
        }
        let hdc = pd.hDC;
        if hdc.is_invalid() {
            free_handles(&pd);
            return PrintOutcome::Failed("The printer did not provide a device context.".to_string());
        }

        let flags: PRINTDLGEX_FLAGS = pd.Flags;
        let pages = resolve_page_range(
            page_count,
            current_page,
            flags.0 & PD_PAGENUMS.0 != 0,
            flags.0 & PD_CURRENTPAGE.0 != 0,
            pd.nFromPage,
            pd.nToPage,
        );

        let outcome = spool(hdc, document_name, &pages, render);

        unsafe {
            let _ = DeleteDC(hdc);
        }
        free_handles(&pd);
        outcome
    }

    fn free_handles(pd: &PRINTDLGW) {
        unsafe {
            if !pd.hDevMode.is_invalid() {
                let _ = GlobalFree(Some(HGLOBAL(pd.hDevMode.0)));
            }
            if !pd.hDevNames.is_invalid() {
                let _ = GlobalFree(Some(HGLOBAL(pd.hDevNames.0)));
            }
        }
    }

    fn spool(
        hdc: windows::Win32::Graphics::Gdi::HDC,
        document_name: &str,
        pages: &[usize],
        render: &mut dyn FnMut(usize, f64) -> Result<(u32, u32, Vec<u8>), String>,
    ) -> PrintOutcome {
        let (dpi_x, area_w, area_h) = unsafe {
            (
                GetDeviceCaps(Some(hdc), LOGPIXELSX),
                GetDeviceCaps(Some(hdc), HORZRES),
                GetDeviceCaps(Some(hdc), VERTRES),
            )
        };
        let scale = print_render_scale(dpi_x);
        let doc_name = crate::wide(document_name);
        let di = DOCINFOW {
            cbSize: std::mem::size_of::<DOCINFOW>() as i32,
            lpszDocName: windows::core::PCWSTR(doc_name.as_ptr()),
            ..Default::default()
        };
        if unsafe { StartDocW(hdc, &di) } <= 0 {
            return PrintOutcome::Failed("Could not start the print job.".to_string());
        }

        let mut printed = 0usize;
        for &page in pages {
            let (w, h, bgra) = match render(page, scale) {
                Ok(v) => v,
                Err(e) => {
                    unsafe {
                        windows::Win32::Storage::Xps::AbortDoc(hdc);
                    }
                    return PrintOutcome::Failed(format!("Could not render page {}: {e}", page + 1));
                }
            };
            if w == 0 || h == 0 || bgra.len() < (w as usize) * (h as usize) * 4 {
                continue;
            }
            if unsafe { StartPage(hdc) } <= 0 {
                unsafe {
                    windows::Win32::Storage::Xps::AbortDoc(hdc);
                }
                return PrintOutcome::Failed("Could not start a printed page.".to_string());
            }
            unsafe {
                if SetStretchBltMode(hdc, HALFTONE) == 0 {
                    SetStretchBltMode(hdc, COLORONCOLOR);
                }
            }

            // Convert top-down BGRA to bottom-up BGR (24bpp) rows, DWORD aligned.
            let src_stride = w as usize * 4;
            let dst_stride = ((w as usize * 3) + 3) & !3;
            let mut dib = vec![255u8; dst_stride * h as usize];
            for y in 0..h as usize {
                let src = &bgra[y * src_stride..y * src_stride + src_stride];
                let dst_row = (h as usize - 1 - y) * dst_stride;
                for x in 0..w as usize {
                    dib[dst_row + x * 3] = src[x * 4];
                    dib[dst_row + x * 3 + 1] = src[x * 4 + 1];
                    dib[dst_row + x * 3 + 2] = src[x * 4 + 2];
                }
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: h as i32, // bottom-up
                    biPlanes: 1,
                    biBitCount: 24,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let (dx, dy, dw, dh) = fit_rect(w, h, area_w, area_h);
            unsafe {
                StretchDIBits(
                    hdc,
                    dx,
                    dy,
                    dw,
                    dh,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    Some(dib.as_ptr() as *const core::ffi::c_void),
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                EndPage(hdc);
            }
            printed += 1;
        }

        unsafe {
            EndDoc(hdc);
        }
        PrintOutcome::Printed { pages: printed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_range_all_pages_current_and_range() {
        assert_eq!(resolve_page_range(5, 2, false, false, 1, 1), vec![0, 1, 2, 3, 4]);
        assert_eq!(resolve_page_range(5, 2, false, true, 1, 1), vec![2]);
        assert_eq!(resolve_page_range(10, 0, true, false, 3, 6), vec![2, 3, 4, 5]);
        assert_eq!(resolve_page_range(10, 0, true, false, 6, 3), vec![2, 3, 4, 5]);
        assert_eq!(resolve_page_range(4, 0, true, false, 2, 99), vec![1, 2, 3]);
        assert!(resolve_page_range(0, 0, false, false, 0, 0).is_empty());
    }

    #[test]
    fn fit_rect_preserves_aspect_and_centers() {
        // Portrait page on landscape-ish area: limited by height.
        let (x, y, w, h) = fit_rect(100, 200, 1000, 1000);
        assert_eq!((w, h), (500, 1000));
        assert_eq!((x, y), (250, 0));

        let (x, y, w, h) = fit_rect(200, 100, 1000, 1000);
        assert_eq!((w, h), (1000, 500));
        assert_eq!((x, y), (0, 250));
    }

    #[test]
    fn render_scale_caps_at_300_dpi() {
        assert!((print_render_scale(600) - 300.0 / 72.0).abs() < 1e-9);
        assert!((print_render_scale(150) - 150.0 / 72.0).abs() < 1e-9);
    }
}
