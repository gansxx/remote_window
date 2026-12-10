use anyhow::{bail, Context, Result};
use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl DirtyRect {
    pub fn area(self) -> u64 {
        (self.w as u64) * (self.h as u64)
    }
}

/// Downscales a tightly packed BGRA image by `scale_percent` (`1..=100`).
pub fn downscale_bgra(src: &[u8], src_w: u32, src_h: u32, scale_percent: u8) -> (u32, u32, Vec<u8>) {
    if scale_percent >= 100 || src_w <= 1 || src_h <= 1 {
        return (src_w, src_h, src.to_vec());
    }

    let pct = scale_percent.clamp(10, 99) as u32;
    let dst_w = ((src_w * pct) / 100).max(1);
    let dst_h = ((src_h * pct) / 100).max(1);
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];

    let src_stride = (src_w as usize) * 4;
    let dst_stride = (dst_w as usize) * 4;

    // Fast fixed-point bilinear downscaling (16.16 precision).
    let scale_x = ((src_w as u64) << 16) / (dst_w as u64);
    let scale_y = ((src_h as u64) << 16) / (dst_h as u64);

    for dy in 0..(dst_h as usize) {
        let sy_fp = (dy as u64) * scale_y;
        let y0 = (sy_fp >> 16).min((src_h - 1) as u64) as usize;
        let y1 = (y0 + 1).min((src_h - 1) as usize);
        let fy = (sy_fp & 0xFFFF) as u32;
        let inv_fy = 65536 - fy;

        let row0 = &src[y0 * src_stride..(y0 + 1) * src_stride];
        let row1 = &src[y1 * src_stride..(y1 + 1) * src_stride];
        let dst_row = &mut dst[dy * dst_stride..(dy + 1) * dst_stride];

        for dx in 0..(dst_w as usize) {
            let sx_fp = (dx as u64) * scale_x;
            let x0 = (sx_fp >> 16).min((src_w - 1) as u64) as usize;
            let x1 = (x0 + 1).min((src_w - 1) as usize);
            let fx = (sx_fp & 0xFFFF) as u32;
            let inv_fx = 65536 - fx;

            let w00 = ((inv_fx as u64) * (inv_fy as u64)) >> 16;
            let w10 = ((fx as u64) * (inv_fy as u64)) >> 16;
            let w01 = ((inv_fx as u64) * (fy as u64)) >> 16;
            let w11 = ((fx as u64) * (fy as u64)) >> 16;

            let p00 = x0 * 4;
            let p10 = x1 * 4;
            let out = dx * 4;

            for c in 0..3 {
                let sum = (row0[p00 + c] as u64) * w00
                    + (row0[p10 + c] as u64) * w10
                    + (row1[p00 + c] as u64) * w01
                    + (row1[p10 + c] as u64) * w11;
                dst_row[out + c] = (sum >> 16).min(255) as u8;
            }
            dst_row[out + 3] = 255;
        }
    }

    (dst_w, dst_h, dst)
}

/// Computes the bounding dirty rectangle across `32x32` tiles between two equal-sized BGRA frames.
/// Returns `None` if no significant pixel difference exists (allowing 0-byte idle frame skip).
pub fn compute_dirty_rect(
    prev_bgra: &[u8],
    curr_bgra: &[u8],
    width: u32,
    height: u32,
) -> Option<DirtyRect> {
    let expected = (width as usize) * (height as usize) * 4;
    if width == 0 || height == 0 || prev_bgra.len() != expected || curr_bgra.len() != expected {
        return None;
    }

    const TILE: u32 = 32;
    const DIFF_THRESH: i16 = 3;
    let stride = (width as usize) * 4;
    let tiles_x = width.div_ceil(TILE);
    let tiles_y = height.div_ceil(TILE);

    let mut min_tx = u32::MAX;
    let mut min_ty = u32::MAX;
    let mut max_tx = 0u32;
    let mut max_ty = 0u32;

    for ty in 0..tiles_y {
        let y_start = ty * TILE;
        let y_end = (y_start + TILE).min(height);
        for tx in 0..tiles_x {
            let x_start = tx * TILE;
            let x_end = (x_start + TILE).min(width);
            let mut dirty = false;

            'tile_loop: for y in (y_start..y_end).step_by(2) {
                let row_off = (y as usize) * stride;
                for x in (x_start..x_end).step_by(2) {
                    let p = row_off + (x as usize) * 4;
                    let db = (prev_bgra[p] as i16 - curr_bgra[p] as i16).abs();
                    let dg = (prev_bgra[p + 1] as i16 - curr_bgra[p + 1] as i16).abs();
                    let dr = (prev_bgra[p + 2] as i16 - curr_bgra[p + 2] as i16).abs();
                    if db > DIFF_THRESH || dg > DIFF_THRESH || dr > DIFF_THRESH {
                        dirty = true;
                        break 'tile_loop;
                    }
                }
            }

            if dirty {
                min_tx = min_tx.min(tx);
                min_ty = min_ty.min(ty);
                max_tx = max_tx.max(tx);
                max_ty = max_ty.max(ty);
            }
        }
    }

    if min_tx == u32::MAX {
        return None;
    }

    let rx = (min_tx * TILE).min(width - 1);
    let ry = (min_ty * TILE).min(height - 1);
    let rx_end = ((max_tx + 1) * TILE).min(width);
    let ry_end = ((max_ty + 1) * TILE).min(height);
    Some(DirtyRect {
        x: rx as u16,
        y: ry as u16,
        w: (rx_end - rx) as u16,
        h: (ry_end - ry) as u16,
    })
}

/// Encodes an already-scaled BGRA image to JPEG directly (zero scale copy).
pub fn encode_scaled_bgra_to_jpeg(bgra: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() != expected {
        bail!(
            "BGRA buffer length mismatch: got {}, expected {} ({width}x{height})",
            bgra.len(),
            expected
        );
    }
    let q = quality.clamp(1, 100);
    let mut jpeg_out = Vec::with_capacity((width as usize * height as usize) / 8);
    let encoder = Encoder::new(&mut jpeg_out, q);
    encoder
        .encode(bgra, width as u16, height as u16, ColorType::Bgra)
        .context("JPEG encode (scaled BGRA)")?;
    Ok(jpeg_out)
}

/// Encodes a sub-rectangle of an already-scaled BGRA frame into JPEG.
pub fn encode_bgra_rect_to_jpeg(
    bgra: &[u8],
    width: u32,
    height: u32,
    rect: DirtyRect,
    quality: u8,
) -> Result<Vec<u8>> {
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() != expected {
        bail!(
            "BGRA buffer length mismatch: got {}, expected {} ({width}x{height})",
            bgra.len(),
            expected
        );
    }
    if rect.x == 0 && rect.y == 0 && rect.w as u32 == width && rect.h as u32 == height {
        return encode_scaled_bgra_to_jpeg(bgra, width, height, quality);
    }
    let rx = (rect.x as u32).min(width.saturating_sub(1));
    let ry = (rect.y as u32).min(height.saturating_sub(1));
    let rw = (rect.w as u32).min(width - rx).max(1);
    let rh = (rect.h as u32).min(height - ry).max(1);

    let full_stride = (width as usize) * 4;
    let patch_stride = (rw as usize) * 4;
    let mut patch = vec![0u8; patch_stride * (rh as usize)];
    for row in 0..(rh as usize) {
        let src_off = ((ry as usize) + row) * full_stride + (rx as usize) * 4;
        let dst_off = row * patch_stride;
        patch[dst_off..dst_off + patch_stride].copy_from_slice(&bgra[src_off..src_off + patch_stride]);
    }
    encode_scaled_bgra_to_jpeg(&patch, rw, rh, quality)
}

/// Encodes a tightly packed BGRA frame to JPEG, optionally downscaling first.
/// At `scale_percent >= 100`, encodes directly from `bgra` with zero pixel buffer copy.
pub fn encode_bgra_to_jpeg(
    bgra: &[u8],
    width: u32,
    height: u32,
    scale_percent: u8,
    quality: u8,
) -> Result<(u32, u32, Vec<u8>)> {
    if scale_percent >= 100 {
        let jpeg_out = encode_scaled_bgra_to_jpeg(bgra, width, height, quality)?;
        Ok((width, height, jpeg_out))
    } else {
        let (dw, dh, scaled) = downscale_bgra(bgra, width, height, scale_percent);
        let jpeg_out = encode_scaled_bgra_to_jpeg(&scaled, dw, dh, quality)?;
        Ok((dw, dh, jpeg_out))
    }
}

/// Decodes JPEG bytes into tightly packed RGBA pixels.
pub fn decode_jpeg_to_rgba(jpeg_data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    decode_jpeg_with_colorspace(jpeg_data, ColorSpace::RGBA)
}

/// Decodes JPEG bytes into tightly packed BGRA pixels (native Windows/WinUI `WriteableBitmap` layout).
pub fn decode_jpeg_to_bgra(jpeg_data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    decode_jpeg_with_colorspace(jpeg_data, ColorSpace::BGRA)
}

fn decode_jpeg_with_colorspace(
    jpeg_data: &[u8],
    cs: ColorSpace,
) -> Result<(u32, u32, Vec<u8>)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(cs);
    let mut decoder = JpegDecoder::new_with_options(jpeg_data, options);
    let pixels = decoder.decode().context("decode JPEG")?;
    let info = decoder
        .info()
        .context("missing JPEG dimensions after decode")?;
    let w = info.width as u32;
    let h = info.height as u32;
    let expected = (w as usize) * (h as usize) * 4;
    if pixels.len() != expected {
        bail!(
            "decoded pixel length mismatch: got {}, expected {}",
            pixels.len(),
            expected
        );
    }
    Ok((w, h, pixels))
}

/// Composites a decoded 4-byte-per-pixel patch (`BGRA` or `RGBA`) onto `canvas` at `(rect_x, rect_y)`.
pub fn composite_patch(
    canvas: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    patch: &[u8],
    rect_x: u32,
    rect_y: u32,
    patch_w: u32,
    patch_h: u32,
) {
    if canvas_w == 0 || canvas_h == 0 || patch_w == 0 || patch_h == 0 {
        return;
    }
    if canvas.len() < (canvas_w as usize) * (canvas_h as usize) * 4 {
        return;
    }
    if patch.len() < (patch_w as usize) * (patch_h as usize) * 4 {
        return;
    }
    if rect_x >= canvas_w || rect_y >= canvas_h {
        return;
    }
    let copy_w = patch_w.min(canvas_w - rect_x) as usize;
    let copy_h = patch_h.min(canvas_h - rect_y) as usize;
    let dst_stride = (canvas_w as usize) * 4;
    let src_stride = (patch_w as usize) * 4;
    let row_bytes = copy_w * 4;

    for row in 0..copy_h {
        let src_off = row * src_stride;
        let dst_off = ((rect_y as usize) + row) * dst_stride + (rect_x as usize) * 4;
        canvas[dst_off..dst_off + row_bytes].copy_from_slice(&patch[src_off..src_off + row_bytes]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_and_decode_roundtrip_100_and_50_percent() {
        let w = 64u32;
        let h = 48u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                bgra[idx] = 200; // B
                bgra[idx + 1] = 40; // G
                bgra[idx + 2] = 20; // R
                bgra[idx + 3] = 255; // A
            }
        }

        let (ew, eh, jpg) = encode_bgra_to_jpeg(&bgra, w, h, 100, 85).unwrap();
        assert_eq!((ew, eh), (64, 48));
        assert!(!jpg.is_empty());

        let (dw, dh, rgba) = decode_jpeg_to_rgba(&jpg).unwrap();
        assert_eq!((dw, dh), (64, 48));
        assert_eq!(rgba.len(), (64 * 48 * 4) as usize);
        assert!(rgba[0] < 60, "R should be low, got {}", rgba[0]);
        assert!(rgba[1] < 80, "G should be low, got {}", rgba[1]);
        assert!(rgba[2] > 160, "B should be high, got {}", rgba[2]);

        let (bw, bh, decoded_bgra) = decode_jpeg_to_bgra(&jpg).unwrap();
        assert_eq!((bw, bh), (64, 48));
        assert!(decoded_bgra[0] > 160, "B should be high in BGRA, got {}", decoded_bgra[0]);
        assert!(decoded_bgra[2] < 60, "R should be low in BGRA, got {}", decoded_bgra[2]);

        let (sw, sh, sjpg) = encode_bgra_to_jpeg(&bgra, w, h, 50, 75).unwrap();
        assert_eq!((sw, sh), (32, 24));
        let (sdw, sdh, srgba) = decode_jpeg_to_rgba(&sjpg).unwrap();
        assert_eq!((sdw, sdh), (32, 24));
        assert_eq!(srgba.len(), (32 * 24 * 4) as usize);
    }

    #[test]
    fn dirty_rect_skips_identical_and_crops_small_changes() {
        let w = 256u32;
        let h = 256u32;
        let prev = vec![30u8; (w * h * 4) as usize];
        let mut curr = prev.clone();
        assert_eq!(compute_dirty_rect(&prev, &curr, w, h), None);

        // Paint a 40x40 bright block at (96, 128)
        for y in 128..168 {
            for x in 96..136 {
                let p = ((y * w + x) * 4) as usize;
                curr[p] = 240;
                curr[p + 1] = 200;
                curr[p + 2] = 50;
                curr[p + 3] = 255;
            }
        }
        let rect = compute_dirty_rect(&prev, &curr, w, h).expect("dirty rect expected");
        assert!(rect.x <= 96 && rect.y <= 128);
        assert!(rect.x + rect.w >= 136 && rect.y + rect.h >= 168);
        assert!(rect.area() < (w as u64 * h as u64) / 2);

        let full_jpg = encode_scaled_bgra_to_jpeg(&curr, w, h, 75).unwrap();
        let patch_jpg = encode_bgra_rect_to_jpeg(&curr, w, h, rect, 75).unwrap();
        assert!(patch_jpg.len() < full_jpg.len());

        let mut canvas = prev.clone();
        let (pw, ph, patch_bgra) = decode_jpeg_to_bgra(&patch_jpg).unwrap();
        composite_patch(
            &mut canvas,
            w,
            h,
            &patch_bgra,
            rect.x as u32,
            rect.y as u32,
            pw,
            ph,
        );
        let check_p = ((140 * w + 110) * 4) as usize;
        assert!(canvas[check_p] > 190);
        assert_eq!(canvas[0], 30);
    }
}
