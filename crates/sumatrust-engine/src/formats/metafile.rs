//! Native Windows Metafile (`.wmf`, including Aldus Placeable WMF) and Enhanced Metafile
//! (`.emf`) documents, rendered with the Windows system GDI+ library (`gdiplus.dll`).
//!
//! The metafile bytes are kept in memory and played back as vectors onto a 32-bit bitmap at
//! the exact requested scale and rotation for every render, so zooming stays crisp and no
//! temporary files are needed. Only Windows system DLLs are used.

#![cfg(windows)]

use std::sync::OnceLock;

use windows::Win32::Graphics::Gdi::{DeleteMetaFile, HMETAFILE, SetMetaFileBitsEx};
use windows::Win32::Graphics::GdiPlus::{
    FlushIntentionSync, GdipBitmapLockBits, GdipBitmapUnlockBits,
    GdipCreateBitmapFromScan0, GdipCreateMetafileFromStream, GdipCreateMetafileFromWmf,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI,
    GdipFillRectangleI, GdipFlush, GdipGetImageBounds, GdipGetImageGraphicsContext,
    GdipGetMetafileHeaderFromMetafile, GdipResetWorldTransform, GdipRotateWorldTransform,
    GdipSetInterpolationMode, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipTranslateWorldTransform, GdiplusStartup, GdiplusStartupInput, GpBitmap, GpBrush, GpGraphics,
    GpImage, GpMetafile, GpSolidFill, InterpolationModeHighQualityBicubic,
    MatrixOrderPrepend, MetafileHeader, Ok as GpOk, PixelOffsetModeHighQuality, BitmapData, Rect, RectF,
    ImageLockModeRead, SmoothingModeAntiAlias, Unit, UnitDisplay, UnitDocument, UnitInch, UnitMillimeter,
    UnitPixel, UnitPoint, WmfPlaceableFileHeader,
};
use windows::Win32::UI::Shell::SHCreateMemStream;

use sumatrust_core::color::apply_render_mode_bgra;
use sumatrust_core::model::{PageSize, RenderedPage, Rotation};

use crate::{EngineError, RenderRequest};

/// `PixelFormat32bppARGB`: 32-bit BGRA in memory, straight alpha.
const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
const PLACEABLE_KEY: u32 = 0x9AC6_CDD7;
const PLACEABLE_HEADER_LEN: usize = 22;
const MAX_RENDER_SIDE: u32 = 8192;

fn gdiplus_ready() -> bool {
    static TOKEN: OnceLock<bool> = OnceLock::new();
    *TOKEN.get_or_init(|| unsafe {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        let mut token = 0usize;
        GdiplusStartup(&mut token, &input, std::ptr::null_mut()) == GpOk
    })
}

fn is_placeable_wmf(bytes: &[u8]) -> bool {
    bytes.len() >= PLACEABLE_HEADER_LEN
        && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == PLACEABLE_KEY
}

fn is_standard_wmf(bytes: &[u8]) -> bool {
    // METAHEADER: mtType 1 (memory) or 2 (disk), mtHeaderSize 9 words, mtVersion 0x0100/0x0300.
    if bytes.len() < 18 {
        return false;
    }
    let mt_type = u16::from_le_bytes([bytes[0], bytes[1]]);
    let header_size = u16::from_le_bytes([bytes[2], bytes[3]]);
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    (mt_type == 1 || mt_type == 2) && header_size == 9 && (version == 0x0100 || version == 0x0300)
}

/// Standard (non-placeable) WMF files carry no physical frame. If the records define a
/// window extent, wrap the file in an Aldus Placeable header built from that window so the
/// page keeps the drawing's aspect ratio; otherwise the bytes are used unchanged.
fn placeable_from_standard_wmf(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 18 {
        return None;
    }
    let u16_at = |o: usize| u16::from_le_bytes([bytes[o], bytes[o + 1]]);
    let i16_at = |o: usize| i16::from_le_bytes([bytes[o], bytes[o + 1]]);
    let mut pos = 18usize;
    let mut org: Option<(i16, i16)> = None;
    let mut ext: Option<(i16, i16)> = None;
    while pos + 6 <= bytes.len() {
        let words = u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let func = u16_at(pos + 4);
        if words < 3 {
            break;
        }
        let len = words * 2;
        if pos + len > bytes.len() {
            break;
        }
        match func {
            0x020B if len >= 10 => org = Some((i16_at(pos + 8), i16_at(pos + 6))), // x, y
            0x020C if len >= 10 => ext = Some((i16_at(pos + 8), i16_at(pos + 6))),
            0 => break,
            _ => {}
        }
        pos += len;
    }
    let (ew, eh) = ext?;
    if ew == 0 || eh == 0 {
        return None;
    }
    let (ox, oy) = org.unwrap_or((0, 0));
    let (x0, x1) = if ew < 0 { (ox + ew, ox) } else { (ox, ox + ew) };
    let (y0, y1) = if eh < 0 { (oy + eh, oy) } else { (oy, oy + eh) };
    let mut out = Vec::with_capacity(22 + bytes.len());
    out.extend_from_slice(&PLACEABLE_KEY.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for v in [x0, y0, x1, y1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1440u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let mut checksum = 0u16;
    for w in out.chunks_exact(2) {
        checksum ^= u16::from_le_bytes([w[0], w[1]]);
    }
    out.extend_from_slice(&checksum.to_le_bytes());
    out.extend_from_slice(bytes);
    Some(out)
}

fn is_emf(bytes: &[u8]) -> bool {
    // ENHMETAHEADER: iType = EMR_HEADER (1), dSignature = " EMF" at offset 40.
    bytes.len() >= 44
        && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 1
        && &bytes[40..44] == b" EMF"
}

/// Loaded metafile: original bytes plus the page size in points (1/72 inch).
pub struct MetafileDoc {
    bytes: Vec<u8>,
    placeable: bool,
    standard_wmf: bool,
    pub size: PageSize,
}

struct MetafileHandle(*mut GpMetafile);

impl Drop for MetafileHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                GdipDisposeImage(self.0 as *mut GpImage);
            }
        }
    }
}

fn open_metafile(bytes: &[u8], placeable: bool, standard_wmf: bool) -> Result<MetafileHandle, String> {
    unsafe {
        let mut mf: *mut GpMetafile = std::ptr::null_mut();
        if let Some(stream) = SHCreateMemStream(Some(bytes)) {
            let status = GdipCreateMetafileFromStream(&stream, &mut mf);
            if status == GpOk && !mf.is_null() {
                return Ok(MetafileHandle(mf));
            }
            mf = std::ptr::null_mut();
        }
        if standard_wmf || placeable {
            let body = if placeable { &bytes[PLACEABLE_HEADER_LEN..] } else { bytes };
            let hwmf: HMETAFILE = SetMetaFileBitsEx(body);
            if hwmf.is_invalid() {
                return Err("invalid WMF data".into());
            }
            let header_storage;
            let header_ptr = if placeable {
                let rd = |o: usize| i16::from_le_bytes([bytes[o], bytes[o + 1]]);
                header_storage = WmfPlaceableFileHeader {
                    Key: PLACEABLE_KEY,
                    Hmf: rd(4),
                    BoundingBox: windows::Win32::Graphics::GdiPlus::PWMFRect16 {
                        Left: rd(6),
                        Top: rd(8),
                        Right: rd(10),
                        Bottom: rd(12),
                    },
                    Inch: rd(14),
                    Reserved: 0,
                    Checksum: rd(20),
                };
                &header_storage as *const WmfPlaceableFileHeader
            } else {
                std::ptr::null()
            };
            let status = GdipCreateMetafileFromWmf(hwmf, false, header_ptr, &mut mf);
            let _ = DeleteMetaFile(hwmf);
            if status == GpOk && !mf.is_null() {
                return Ok(MetafileHandle(mf));
            }
        }
        Err("Windows GDI+ could not open this metafile".into())
    }
}

fn unit_to_points(value: f32, unit: Unit, dpi: f32) -> f64 {
    let v = value as f64;
    if unit == UnitPoint {
        v
    } else if unit == UnitInch {
        v * 72.0
    } else if unit == UnitMillimeter {
        v * 72.0 / 25.4
    } else if unit == UnitDocument {
        v * 72.0 / 300.0
    } else if unit == UnitDisplay || unit == UnitPixel {
        let dpi = if dpi > 1.0 { dpi as f64 } else { 96.0 };
        v * 72.0 / dpi
    } else {
        v
    }
}

impl MetafileDoc {
    pub fn open(bytes: Vec<u8>) -> Result<Self, String> {
        if !gdiplus_ready() {
            return Err("Windows GDI+ failed to initialize".into());
        }
        let mut bytes = bytes;
        let mut placeable = is_placeable_wmf(&bytes);
        let standard_wmf = !placeable && is_standard_wmf(&bytes);
        if standard_wmf {
            if let Some(wrapped) = placeable_from_standard_wmf(&bytes) {
                bytes = wrapped;
                placeable = true;
            }
        }
        if !placeable && !standard_wmf && !is_emf(&bytes) {
            return Err("not a WMF or EMF metafile".into());
        }
        let mf = open_metafile(&bytes, placeable, standard_wmf)?;
        let (w, h) = unsafe {
            let mut header = MetafileHeader::default();
            let mut bounds = RectF::default();
            let mut unit = Unit::default();
            let hs = GdipGetMetafileHeaderFromMetafile(mf.0, &mut header);
            let bs = GdipGetImageBounds(mf.0 as *mut GpImage, &mut bounds, &mut unit);
            if bs == GpOk && bounds.Width > 0.0 && bounds.Height > 0.0 {
                let dpi = if hs == GpOk { header.DpiX } else { 96.0 };
                let dpi_y = if hs == GpOk { header.DpiY } else { 96.0 };
                (
                    unit_to_points(bounds.Width, unit, dpi),
                    unit_to_points(bounds.Height, unit, dpi_y),
                )
            } else if hs == GpOk && header.Width > 0 && header.Height > 0 {
                // Header bounds are in 0.01 mm for EMF; fall back to its DPI otherwise.
                (
                    header.Width as f64 * 72.0 / header.DpiX.max(1.0) as f64,
                    header.Height as f64 * 72.0 / header.DpiY.max(1.0) as f64,
                )
            } else {
                (0.0, 0.0)
            }
        };
        if !(w > 0.0 && h > 0.0) {
            return Err("metafile has an empty bounding box".into());
        }
        // Keep very small or very large drawings within a reasonable page size.
        let mut w = w;
        let mut h = h;
        let longest = w.max(h);
        if longest < 36.0 {
            let f = 36.0 / longest;
            w *= f;
            h *= f;
        } else if longest > 14400.0 {
            let f = 14400.0 / longest;
            w *= f;
            h *= f;
        }
        Ok(Self {
            bytes,
            placeable,
            standard_wmf,
            size: PageSize::new(w, h),
        })
    }

    pub fn render(&self, req: RenderRequest) -> Result<RenderedPage, EngineError> {
        if req.page != 0 {
            return Err(EngineError::PageOutOfBounds(req.page));
        }
        let scale = req.scale.clamp(0.1, 8.0);
        let pw = (self.size.width * scale).round().max(1.0);
        let ph = (self.size.height * scale).round().max(1.0);
        let rotated = matches!(req.rotation, Rotation::Deg90 | Rotation::Deg270);
        let (wu, hu) = if rotated {
            (ph as u32, pw as u32)
        } else {
            (pw as u32, ph as u32)
        };
        if wu > MAX_RENDER_SIDE || hu > MAX_RENDER_SIDE {
            return Err(EngineError::RenderFailed(format!(
                "render size {wu}x{hu} exceeds limit {MAX_RENDER_SIDE}"
            )));
        }
        let mf = open_metafile(&self.bytes, self.placeable, self.standard_wmf)
            .map_err(EngineError::RenderFailed)?;
        let stride = wu as usize * 4;
        let mut bgra = vec![0u8; stride * hu as usize];
        unsafe {
            let mut bmp: *mut GpBitmap = std::ptr::null_mut();
            // GDI+ allocates the pixel buffer itself: text playback (ExtTextOut) renders
            // incorrectly when the bitmap wraps a caller-supplied buffer.
            let st = GdipCreateBitmapFromScan0(
                wu as i32,
                hu as i32,
                0,
                PIXEL_FORMAT_32BPP_ARGB,
                None,
                &mut bmp,
            );
            if st != GpOk || bmp.is_null() {
                return Err(EngineError::RenderFailed(format!("GDI+ bitmap failed ({})", st.0)));
            }
            let result = draw_metafile(bmp, mf.0, wu, hu, pw as f32, ph as f32, req.rotation);
            if result.is_ok() {
                let rect = Rect { X: 0, Y: 0, Width: wu as i32, Height: hu as i32 };
                let mut data = BitmapData::default();
                let ls = GdipBitmapLockBits(bmp, &rect, ImageLockModeRead.0 as u32, PIXEL_FORMAT_32BPP_ARGB, &mut data);
                if ls == GpOk && !data.Scan0.is_null() {
                    let src_stride = data.Stride.unsigned_abs() as usize;
                    for row in 0..hu as usize {
                        let src_row = if data.Stride < 0 { hu as usize - 1 - row } else { row };
                        let src = (data.Scan0 as *const u8).add(src_row * src_stride);
                        std::ptr::copy_nonoverlapping(src, bgra.as_mut_ptr().add(row * stride), stride.min(src_stride));
                    }
                    GdipBitmapUnlockBits(bmp, &mut data);
                }
                GdipDisposeImage(bmp as *mut GpImage);
                if ls != GpOk {
                    return Err(EngineError::RenderFailed(format!("GDI+ lock bits failed ({})", ls.0)));
                }
            } else {
                GdipDisposeImage(bmp as *mut GpImage);
            }
            result?;
        }
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        let final_bgra = apply_render_mode_bgra(
            &bgra,
            wu,
            hu,
            stride,
            req.mode,
            &[],
            self.size,
            req.scale,
            req.rotation,
        );
        Ok(RenderedPage {
            width: wu,
            height: hu,
            stride,
            bgra: final_bgra,
            image_boxes: Vec::new(),
        })
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_metafile(
    bmp: *mut GpBitmap,
    mf: *mut GpMetafile,
    wu: u32,
    hu: u32,
    pw: f32,
    ph: f32,
    rotation: Rotation,
) -> Result<(), EngineError> {
    unsafe {
        let mut g: *mut GpGraphics = std::ptr::null_mut();
        let st = GdipGetImageGraphicsContext(bmp as *mut GpImage, &mut g);
        if st != GpOk || g.is_null() {
            return Err(EngineError::RenderFailed(format!("GDI+ graphics failed ({})", st.0)));
        }
        // White background: many metafiles are transparent with dark strokes.
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        if GdipCreateSolidFill(0xFFFF_FFFF, &mut brush) == GpOk && !brush.is_null() {
            GdipFillRectangleI(g, brush as *mut GpBrush, 0, 0, wu as i32, hu as i32);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        GdipResetWorldTransform(g);
        match rotation {
            Rotation::Deg90 => {
                GdipTranslateWorldTransform(g, wu as f32, 0.0, MatrixOrderPrepend);
                GdipRotateWorldTransform(g, 90.0, MatrixOrderPrepend);
            }
            Rotation::Deg180 => {
                GdipTranslateWorldTransform(g, wu as f32, hu as f32, MatrixOrderPrepend);
                GdipRotateWorldTransform(g, 180.0, MatrixOrderPrepend);
            }
            Rotation::Deg270 => {
                GdipTranslateWorldTransform(g, 0.0, hu as f32, MatrixOrderPrepend);
                GdipRotateWorldTransform(g, 270.0, MatrixOrderPrepend);
            }
            Rotation::Deg0 => {}
        }
        let st = GdipDrawImageRectI(g, mf as *mut GpImage, 0, 0, pw.round() as i32, ph.round() as i32);
        GdipFlush(g, FlushIntentionSync);
        GdipDeleteGraphics(g);
        if st != GpOk {
            return Err(EngineError::RenderFailed(format!("GDI+ metafile playback failed ({})", st.0)));
        }
        Ok(())
    }
}
