use crate::model::{PageBox, PageSize, RenderMode, Rgb, Rotation};

/// Background color used for the page card, settings preview, and duotone ramp.
pub fn background_rgb(mode: RenderMode) -> Rgb {
    match mode {
        RenderMode::Dark => Rgb::new(0x2B, 0x2B, 0x2B),
        RenderMode::Sepia => Rgb::new(0xF4, 0xEC, 0xD8),
        RenderMode::Calculator => Rgb::new(0x97, 0xA4, 0x88),
        RenderMode::Original | RenderMode::Light => Rgb::new(0xFF, 0xFF, 0xFF),
    }
}

/// Text color used for the settings preview and duotone ramp.
pub fn text_rgb(mode: RenderMode) -> Rgb {
    match mode {
        RenderMode::Light => Rgb::new(0x55, 0x55, 0x55),
        RenderMode::Dark => Rgb::new(0xE6, 0xE6, 0xE6),
        RenderMode::Sepia => Rgb::new(0x5B, 0x46, 0x36),
        RenderMode::Calculator => Rgb::new(0x0A, 0x0A, 0x0A),
        RenderMode::Original => Rgb::new(0x22, 0x22, 0x22),
    }
}

/// Applies the selected `RenderMode` to a BGRA8 pixel buffer (in-place or cloned).
///
/// - `Original`: identity (no change).
/// - `Light`: ITU-R BT.601 grayscale.
/// - `Dark`: inverts RGB while preserving original pixels inside `image_boxes`.
/// - `Sepia` / `Calculator`: remaps luminance onto the text -> background duotone ramp.
pub fn apply_render_mode_bgra(
    src_bgra: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    mode: RenderMode,
    image_boxes: &[PageBox],
    page_size: PageSize,
    scale: f64,
    rotation: Rotation,
) -> Vec<u8> {
    match mode {
        RenderMode::Original => src_bgra.to_vec(),
        RenderMode::Light => grayscale_bgra(src_bgra),
        RenderMode::Dark => invert_except_images_bgra(
            src_bgra,
            width,
            height,
            stride,
            image_boxes,
            page_size,
            scale,
            rotation,
        ),
        RenderMode::Sepia | RenderMode::Calculator => duotone_bgra(src_bgra, mode),
    }
}

fn grayscale_bgra(src: &[u8]) -> Vec<u8> {
    let mut dst = vec![0u8; src.len()];
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        // BGRA layout: s[0]=B, s[1]=G, s[2]=R, s[3]=A
        let lum = ((s[2] as u32 * 77 + s[1] as u32 * 150 + s[0] as u32 * 29) >> 8) as u8;
        d[0] = lum;
        d[1] = lum;
        d[2] = lum;
        d[3] = s[3];
    }
    dst
}

fn duotone_bgra(src: &[u8], mode: RenderMode) -> Vec<u8> {
    let bg = background_rgb(mode);
    let txt = text_rgb(mode);
    let mut dst = vec![0u8; src.len()];
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let lum = ((s[2] as i32 * 77 + s[1] as i32 * 150 + s[0] as i32 * 29) >> 8).clamp(0, 255);
        let r = (txt.r as i32 + ((bg.r as i32 - txt.r as i32) * lum) / 255) as u8;
        let g = (txt.g as i32 + ((bg.g as i32 - txt.g as i32) * lum) / 255) as u8;
        let b = (txt.b as i32 + ((bg.b as i32 - txt.b as i32) * lum) / 255) as u8;
        d[0] = b;
        d[1] = g;
        d[2] = r;
        d[3] = s[3];
    }
    dst
}

#[allow(clippy::too_many_arguments)]
fn invert_except_images_bgra(
    src: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    image_boxes: &[PageBox],
    page_size: PageSize,
    scale: f64,
    rotation: Rotation,
) -> Vec<u8> {
    let mut dst = vec![0u8; src.len()];
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        d[0] = 255 - s[0];
        d[1] = 255 - s[1];
        d[2] = 255 - s[2];
        d[3] = s[3];
    }

    for &b in image_boxes {
        let (x0, y0, x1, y1) = map_box_to_pixels(b, page_size, scale, rotation, width, height);
        let byte_len = (x1.saturating_sub(x0)) * 4;
        if byte_len == 0 {
            continue;
        }
        for y in y0..y1 {
            let off = y * stride + x0 * 4;
            if off + byte_len <= src.len() && off + byte_len <= dst.len() {
                dst[off..off + byte_len].copy_from_slice(&src[off..off + byte_len]);
            }
        }
    }
    dst
}

/// Maps an unrotated page-point box to clamped pixel coordinates in the scaled & rotated bitmap.
pub fn map_box_to_pixels(
    box_pt: PageBox,
    sz: PageSize,
    scale: f64,
    rotation: Rotation,
    img_w: u32,
    img_h: u32,
) -> (usize, usize, usize, usize) {
    let w = sz.width;
    let h = sz.height;
    let map = |x: f64, y: f64| -> (f64, f64) {
        match rotation {
            Rotation::Deg90 => (h - y, x),
            Rotation::Deg180 => (w - x, h - y),
            Rotation::Deg270 => (y, w - x),
            Rotation::Deg0 => (x, y),
        }
    };
    let (ax, ay) = map(box_pt.x0, box_pt.y0);
    let (bx, by) = map(box_pt.x1, box_pt.y1);
    let x0 = (ax.min(bx) * scale).floor().clamp(0.0, img_w as f64) as usize;
    let y0 = (ay.min(by) * scale).floor().clamp(0.0, img_h as f64) as usize;
    let x1 = (ax.max(bx) * scale).ceil().clamp(0.0, img_w as f64) as usize;
    let y1 = (ay.max(by) * scale).ceil().clamp(0.0, img_h as f64) as usize;
    (x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grayscale_preserves_alpha_and_desaturates() {
        // Pure red in BGRA: B=0, G=0, R=255, A=255
        let px = [0u8, 0, 255, 255];
        let out = apply_render_mode_bgra(
            &px,
            1,
            1,
            4,
            RenderMode::Light,
            &[],
            PageSize::new(1.0, 1.0),
            1.0,
            Rotation::Deg0,
        );
        // (255 * 77) >> 8 = 76
        assert_eq!(out, vec![76, 76, 76, 255]);
    }

    #[test]
    fn sepia_and_calculator_map_white_to_bg_and_black_to_text() {
        let white_and_black = [255u8, 255, 255, 255, 0, 0, 0, 255];
        for mode in [RenderMode::Sepia, RenderMode::Calculator] {
            let out = apply_render_mode_bgra(
                &white_and_black,
                2,
                1,
                8,
                mode,
                &[],
                PageSize::new(2.0, 1.0),
                1.0,
                Rotation::Deg0,
            );
            let bg = background_rgb(mode);
            let txt = text_rgb(mode);
            assert_eq!(&out[0..4], &[bg.b, bg.g, bg.r, 255]);
            assert_eq!(&out[4..8], &[txt.b, txt.g, txt.r, 255]);
        }
    }

    #[test]
    fn dark_mode_inverts_background_but_preserves_image_region() {
        // 2x1 image: pixel 0 is white (outside image), pixel 1 is blue (inside image box)
        let src = [255u8, 255, 255, 255, 200, 100, 50, 255];
        let img_box = PageBox::new(1.0, 0.0, 2.0, 1.0);
        let out = apply_render_mode_bgra(
            &src,
            2,
            1,
            8,
            RenderMode::Dark,
            &[img_box],
            PageSize::new(2.0, 1.0),
            1.0,
            Rotation::Deg0,
        );
        // Pixel 0 inverted -> black
        assert_eq!(&out[0..4], &[0, 0, 0, 255]);
        // Pixel 1 restored -> original BGRA
        assert_eq!(&out[4..8], &[200, 100, 50, 255]);
    }
}
