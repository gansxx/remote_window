use anyhow::{bail, Context, Result};
use jpeg_encoder::{ColorType, Encoder};
use openh264::decoder::Decoder as OpenH264Decoder;
use openh264::encoder::{
    BitRate, Encoder as OpenH264Encoder, EncoderConfig, FrameRate, FrameType, UsageType,
};
use openh264::formats::{YUVSlices, YUVSource};
use openh264::OpenH264API;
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

/// Rounds dimensions down to even values with a minimum of 16 for H.264 I420.
pub fn align_h264_dims(width: u32, height: u32) -> (u32, u32) {
    ((width & !1).max(16), (height & !1).max(16))
}

/// Fast fixed-point BT.601 conversion from tightly packed BGRA to planar I420 (Y, U, V).
/// Output buffer is resized to `w * h * 3 / 2`. If `width`/`height` are odd, the last row/col is cropped.
pub fn bgra_to_i420(bgra: &[u8], width: u32, height: u32, y_plane: &mut Vec<u8>, u_plane: &mut Vec<u8>, v_plane: &mut Vec<u8>) -> Result<(usize, usize)> {
    let expected = (width as usize) * (height as usize) * 4;
    if bgra.len() < expected {
        bail!(
            "BGRA buffer too small for I420 conversion: got {}, expected {}",
            bgra.len(),
            expected
        );
    }
    let w = (width & !1) as usize;
    let h = (height & !1) as usize;
    if w < 2 || h < 2 {
        bail!("image too small for I420 conversion: {width}x{height}");
    }
    let cw = w / 2;
    let ch = h / 2;
    y_plane.resize(w * h, 0);
    u_plane.resize(cw * ch, 0);
    v_plane.resize(cw * ch, 0);

    let src_stride = (width as usize) * 4;
    for y in (0..h).step_by(2) {
        let row0 = &bgra[y * src_stride..y * src_stride + w * 4];
        let row1 = &bgra[(y + 1) * src_stride..(y + 1) * src_stride + w * 4];
        let (y_row0, y_row1) = y_plane[y * w..(y + 2) * w].split_at_mut(w);
        let uv_row = y / 2;
        let u_out = &mut u_plane[uv_row * cw..(uv_row + 1) * cw];
        let v_out = &mut v_plane[uv_row * cw..(uv_row + 1) * cw];

        for cx in 0..cw {
            let x = cx * 2;
            let p00 = x * 4;
            let p01 = p00 + 4;

            let b00 = row0[p00] as i32;
            let g00 = row0[p00 + 1] as i32;
            let r00 = row0[p00 + 2] as i32;

            let b01 = row0[p01] as i32;
            let g01 = row0[p01 + 1] as i32;
            let r01 = row0[p01 + 2] as i32;

            let b10 = row1[p00] as i32;
            let g10 = row1[p00 + 1] as i32;
            let r10 = row1[p00 + 2] as i32;

            let b11 = row1[p01] as i32;
            let g11 = row1[p01 + 1] as i32;
            let r11 = row1[p01 + 2] as i32;

            y_row0[x] = (((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16).clamp(0, 255) as u8;
            y_row0[x + 1] = (((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16).clamp(0, 255) as u8;
            y_row1[x] = (((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16).clamp(0, 255) as u8;
            y_row1[x + 1] = (((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16).clamp(0, 255) as u8;

            let r_avg = (r00 + r01 + r10 + r11 + 2) >> 2;
            let g_avg = (g00 + g01 + g10 + g11 + 2) >> 2;
            let b_avg = (b00 + b01 + b10 + b11 + 2) >> 2;
            u_out[cx] = (((-38 * r_avg - 74 * g_avg + 112 * b_avg + 128) >> 8) + 128).clamp(0, 255) as u8;
            v_out[cx] = (((112 * r_avg - 94 * g_avg - 18 * b_avg + 128) >> 8) + 128).clamp(0, 255) as u8;
        }
    }

    Ok((w, h))
}

/// Fast fixed-point BT.601 conversion from planar I420 to RGBA8888.
#[allow(clippy::too_many_arguments)]
pub fn i420_to_rgba(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
    rgba_out: &mut Vec<u8>,
) {
    i420_to_rgbx::<false>(y, u, v, y_stride, u_stride, v_stride, width, height, rgba_out);
}

/// Fast fixed-point BT.601 conversion from planar I420 to BGRA8888.
#[allow(clippy::too_many_arguments)]
pub fn i420_to_bgra(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
    bgra_out: &mut Vec<u8>,
) {
    i420_to_rgbx::<true>(y, u, v, y_stride, u_stride, v_stride, width, height, bgra_out);
}

#[allow(clippy::too_many_arguments)]
fn i420_to_rgbx<const BGRA: bool>(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
    out: &mut Vec<u8>,
) {
    out.resize(width * height * 4, 255);
    let dst_stride = width * 4;
    for row in 0..height {
        let uv_row = row / 2;
        let y_base = row * y_stride;
        let u_base = uv_row * u_stride;
        let v_base = uv_row * v_stride;
        let dst_row = &mut out[row * dst_stride..(row + 1) * dst_stride];

        for col in 0..width {
            let uv_col = col / 2;
            let yy = y[y_base + col] as i32 - 16;
            let c = if yy > 0 { 298 * yy } else { 0 };
            let d = u[u_base + uv_col] as i32 - 128;
            let e = v[v_base + uv_col] as i32 - 128;

            let r = ((c + 409 * e + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 100 * d - 208 * e + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 516 * d + 128) >> 8).clamp(0, 255) as u8;

            let p = col * 4;
            if BGRA {
                dst_row[p] = b;
                dst_row[p + 1] = g;
                dst_row[p + 2] = r;
            } else {
                dst_row[p] = r;
                dst_row[p + 1] = g;
                dst_row[p + 2] = b;
            }
            dst_row[p + 3] = 255;
        }
    }
}

/// Computes dynamic H.264 target bitrate (bps) from quality (`20..=95`), dimensions, and FPS.
pub fn compute_h264_target_bitrate(quality: u8, width: u32, height: u32, fps: u8) -> u32 {
    let pixels = (width as f64) * (height as f64);
    let q_norm = (quality.clamp(20, 95) as f64) / 70.0;
    let fps_norm = (fps.clamp(5, 60) as f64) / 30.0;
    let base_bps = (pixels / (1280.0 * 720.0)) * 2_500_000.0;
    let raw = (base_bps * q_norm * fps_norm.sqrt()).round() as u32;
    raw.clamp(500_000, 10_000_000)
}

/// Stateful OpenH264 inter-frame screen-content encoder (zero external NASM/FFmpeg runtime deps).
pub struct H264Encoder {
    encoder: Option<OpenH264Encoder>,
    width: u32,
    height: u32,
    target_bitrate: u32,
    target_fps: u8,
    y_plane: Vec<u8>,
    u_plane: Vec<u8>,
    v_plane: Vec<u8>,
}

impl Default for H264Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl H264Encoder {
    pub fn new() -> Self {
        Self {
            encoder: None,
            width: 0,
            height: 0,
            target_bitrate: 0,
            target_fps: 0,
            y_plane: Vec::new(),
            u_plane: Vec::new(),
            v_plane: Vec::new(),
        }
    }

    fn ensure_encoder(&mut self, width: u32, height: u32, quality: u8, fps: u8) -> Result<bool> {
        let bitrate = compute_h264_target_bitrate(quality, width, height, fps);
        let br_diff = self.target_bitrate.abs_diff(bitrate);
        let need_recreate = self.encoder.is_none()
            || self.width != width
            || self.height != height
            || self.target_fps != fps
            || (self.target_bitrate > 0 && br_diff * 4 >= self.target_bitrate);

        if need_recreate {
            let api = OpenH264API::from_source();
            let config = EncoderConfig::new()
                .bitrate(BitRate::from_bps(bitrate))
                .max_frame_rate(FrameRate::from_hz(fps.clamp(5, 60) as f32))
                .usage_type(UsageType::ScreenContentRealTime)
                .skip_frames(false);
            let enc = OpenH264Encoder::with_api_config(api, config)
                .context("initialize OpenH264 encoder")?;
            self.encoder = Some(enc);
            self.width = width;
            self.height = height;
            self.target_bitrate = bitrate;
            self.target_fps = fps;
            return Ok(true);
        }
        Ok(false)
    }

    /// Encodes a tightly packed BGRA frame into an Annex-B H.264 bitstream.
    /// Returns `(is_idr, annex_b_bytes, encoded_width, encoded_height)`.
    pub fn encode_bgra(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
        quality: u8,
        fps: u8,
        force_idr: bool,
    ) -> Result<(bool, Vec<u8>, u32, u32)> {
        let (w, h) = bgra_to_i420(bgra, width, height, &mut self.y_plane, &mut self.u_plane, &mut self.v_plane)?;
        let (ew, eh) = align_h264_dims(w as u32, h as u32);
        if ew as usize != w || eh as usize != h {
            // Pad very tiny synthetic frames if needed
            let (pw, ph) = (ew as usize, eh as usize);
            let mut y_pad = vec![16u8; pw * ph];
            let mut u_pad = vec![128u8; (pw / 2) * (ph / 2)];
            let mut v_pad = vec![128u8; (pw / 2) * (ph / 2)];
            for r in 0..h.min(ph) {
                let cw = w.min(pw);
                y_pad[r * pw..r * pw + cw].copy_from_slice(&self.y_plane[r * w..r * w + cw]);
            }
            for r in 0..(h / 2).min(ph / 2) {
                let cw = (w / 2).min(pw / 2);
                u_pad[r * (pw / 2)..r * (pw / 2) + cw]
                    .copy_from_slice(&self.u_plane[r * (w / 2)..r * (w / 2) + cw]);
                v_pad[r * (pw / 2)..r * (pw / 2) + cw]
                    .copy_from_slice(&self.v_plane[r * (w / 2)..r * (w / 2) + cw]);
            }
            self.y_plane = y_pad;
            self.u_plane = u_pad;
            self.v_plane = v_pad;
        }

        let recreated = self.ensure_encoder(ew, eh, quality, fps)?;
        let encoder = self.encoder.as_mut().context("OpenH264 encoder missing")?;
        if force_idr || recreated {
            encoder.force_intra_frame();
        }

        let yuv = YUVSlices::new(
            (&self.y_plane, &self.u_plane, &self.v_plane),
            (ew as usize, eh as usize),
            (ew as usize, (ew as usize) / 2, (ew as usize) / 2),
        );
        let bitstream = encoder.encode(&yuv).context("OpenH264 encode")?;
        let is_idr = matches!(bitstream.frame_type(), FrameType::IDR | FrameType::I);
        let bytes = bitstream.to_vec();
        Ok((is_idr, bytes, ew, eh))
    }
}

/// Stateful OpenH264 decoder outputting tightly packed RGBA8888 frames.
pub struct H264Decoder {
    decoder: OpenH264Decoder,
}

impl H264Decoder {
    pub fn new() -> Result<Self> {
        let decoder = OpenH264Decoder::new().context("initialize OpenH264 decoder")?;
        Ok(Self { decoder })
    }

    pub fn reset(&mut self) -> Result<()> {
        self.decoder = OpenH264Decoder::new().context("reset OpenH264 decoder")?;
        Ok(())
    }

    pub fn decode_to_rgba(&mut self, annex_b: &[u8]) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let maybe_yuv = self.decoder.decode(annex_b).context("OpenH264 decode")?;
        let Some(yuv) = maybe_yuv else {
            return Ok(None);
        };
        let (w, h) = yuv.dimensions();
        let (ys, us, vs) = yuv.strides();
        let mut rgba = Vec::new();
        i420_to_rgba(yuv.y(), yuv.u(), yuv.v(), ys, us, vs, w, h, &mut rgba);
        Ok(Some((w as u32, h as u32, rgba)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_inter_frame_encode_decode_roundtrip() {
        let w = 160u32;
        let h = 120u32;
        let mut enc = H264Encoder::new();
        let mut dec = H264Decoder::new().unwrap();

        let mut base = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let checker = ((x / 16 + y / 16) % 2) == 0;
                base[idx] = if checker { 210 } else { 40 }; // B
                base[idx + 1] = if checker { 60 } else { 190 }; // G
                base[idx + 2] = if checker { 30 } else { 60 }; // R
                base[idx + 3] = 255;
            }
        }

        let mut idr_size = 0usize;
        let mut inter_sizes = Vec::new();
        let mut last_rgba = Vec::new();

        for frame_idx in 0..5u32 {
            let mut frame = base.clone();
            // Small moving patch on subsequent frames
            let px0 = 20 + frame_idx * 4;
            let py0 = 20;
            for y in py0..py0 + 16 {
                for x in px0..px0 + 16 {
                    let idx = ((y * w + x) * 4) as usize;
                    frame[idx] = 30;
                    frame[idx + 1] = 220;
                    frame[idx + 2] = 240;
                    frame[idx + 3] = 255;
                }
            }
            let (is_idr, bytes, ew, eh) = enc
                .encode_bgra(&frame, w, h, 75, 30, frame_idx == 0)
                .unwrap();
            assert_eq!((ew, eh), (w, h));
            assert!(!bytes.is_empty());
            if frame_idx == 0 {
                assert!(is_idr, "first frame must be IDR");
                idr_size = bytes.len();
            } else {
                assert!(!is_idr, "subsequent frames should be inter-predicted P-frames");
                inter_sizes.push(bytes.len());
            }

            if let Some((dw, dh, rgba)) = dec.decode_to_rgba(&bytes).unwrap() {
                assert_eq!((dw, dh), (w, h));
                last_rgba = rgba;
            }
        }

        assert!(!last_rgba.is_empty(), "expected decoded H.264 RGBA frame");
        let avg_inter = inter_sizes.iter().sum::<usize>() / inter_sizes.len();
        assert!(
            avg_inter < idr_size,
            "expected inter frames (avg {avg_inter}B) smaller than IDR ({idr_size}B)"
        );
        // Check a background pixel at (2, 2) where checker is true: R low, B high
        assert!(last_rgba[2] > 150, "expected high B channel, got {}", last_rgba[2]);
        assert!(last_rgba[0] < 100, "expected low R channel, got {}", last_rgba[0]);
    }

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
