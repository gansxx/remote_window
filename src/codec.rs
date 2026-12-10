use anyhow::{bail, Context, Result};
use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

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

/// Encodes a tightly packed BGRA frame to JPEG, optionally downscaling first.
/// At `scale_percent >= 100`, encodes directly from `bgra` with zero pixel buffer copy.
pub fn encode_bgra_to_jpeg(
    bgra: &[u8],
    width: u32,
    height: u32,
    scale_percent: u8,
    quality: u8,
) -> Result<(u32, u32, Vec<u8>)> {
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

    if scale_percent >= 100 {
        let encoder = Encoder::new(&mut jpeg_out, q);
        encoder
            .encode(bgra, width as u16, height as u16, ColorType::Bgra)
            .context("JPEG encode (100% BGRA)")?;
        Ok((width, height, jpeg_out))
    } else {
        let (dw, dh, scaled) = downscale_bgra(bgra, width, height, scale_percent);
        let encoder = Encoder::new(&mut jpeg_out, q);
        encoder
            .encode(&scaled, dw as u16, dh as u16, ColorType::Bgra)
            .context("JPEG encode (scaled BGRA)")?;
        Ok((dw, dh, jpeg_out))
    }
}

/// Decodes JPEG bytes into tightly packed RGBA pixels.
pub fn decode_jpeg_to_rgba(jpeg_data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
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
            "decoded RGBA length mismatch: got {}, expected {}",
            pixels.len(),
            expected
        );
    }
    Ok((w, h, pixels))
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
        // Check color channel ordering (R=20, G=40, B=200) survived BGRA -> JPEG -> RGBA!
        assert!(rgba[0] < 60, "R should be low, got {}", rgba[0]);
        assert!(rgba[1] < 80, "G should be low, got {}", rgba[1]);
        assert!(rgba[2] > 160, "B should be high, got {}", rgba[2]);

        let (sw, sh, sjpg) = encode_bgra_to_jpeg(&bgra, w, h, 50, 75).unwrap();
        assert_eq!((sw, sh), (32, 24));
        let (sdw, sdh, srgba) = decode_jpeg_to_rgba(&sjpg).unwrap();
        assert_eq!((sdw, sdh), (32, 24));
        assert_eq!(srgba.len(), (32 * 24 * 4) as usize);
    }
}
