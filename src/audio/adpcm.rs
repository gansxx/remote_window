//! Stereo IMA-ADPCM 4:1 codec for low-overhead UDP audio streaming.
//!
//! Packet format (independently decodable per datagram):
//! - Bytes `0..2`: Left channel predictor (`i16` LE)
//! - Byte  `2`:    Left step index (`0..=88`)
//! - Bytes `3..5`: Right channel predictor (`i16` LE)
//! - Byte  `5`:    Right step index (`0..=88`)
//! - Bytes `6..`:  1 byte per stereo sample frame: low nibble = Left, high nibble = Right

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

const INDEX_TABLE: [i8; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Debug, Clone, Copy, Default)]
pub struct ImaState {
    pub predictor: i32,
    pub index: usize,
}

impl ImaState {
    pub fn from_header(predictor: i16, index: u8) -> Self {
        Self {
            predictor: predictor as i32,
            index: (index as usize).min(88),
        }
    }

    pub fn encode_sample(&mut self, sample: i16) -> u8 {
        let step = STEP_TABLE[self.index];
        let mut diff = (sample as i32) - self.predictor;
        let mut nibble = 0u8;
        if diff < 0 {
            nibble = 8;
            diff = -diff;
        }
        let mut delta = step >> 3;
        if diff >= step {
            nibble |= 4;
            diff -= step;
            delta += step;
        }
        if diff >= (step >> 1) {
            nibble |= 2;
            diff -= step >> 1;
            delta += step >> 1;
        }
        if diff >= (step >> 2) {
            nibble |= 1;
            delta += step >> 2;
        }
        if (nibble & 8) != 0 {
            self.predictor -= delta;
        } else {
            self.predictor += delta;
        }
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index as i32 + INDEX_TABLE[nibble as usize] as i32).clamp(0, 88) as usize;
        nibble
    }

    pub fn decode_nibble(&mut self, nibble: u8) -> i16 {
        let nib = (nibble & 0x0F) as usize;
        let step = STEP_TABLE[self.index];
        let mut delta = step >> 3;
        if (nib & 4) != 0 {
            delta += step;
        }
        if (nib & 2) != 0 {
            delta += step >> 1;
        }
        if (nib & 1) != 0 {
            delta += step >> 2;
        }
        if (nib & 8) != 0 {
            self.predictor -= delta;
        } else {
            self.predictor += delta;
        }
        self.predictor = self.predictor.clamp(-32768, 32767);
        self.index = (self.index as i32 + INDEX_TABLE[nib] as i32).clamp(0, 88) as usize;
        self.predictor as i16
    }
}

/// Encodes stereo `i16` LE PCM (`4 bytes/frame`) into stereo IMA-ADPCM (`6 + frames` bytes).
/// Returns `(encoded_bytes, sample_frames)`.
pub fn encode_stereo_i16_to_adpcm(pcm_le: &[u8]) -> (Vec<u8>, u16) {
    let frames = pcm_le.len() / 4;
    if frames == 0 {
        return (Vec::new(), 0);
    }

    let first_l = i16::from_le_bytes([pcm_le[0], pcm_le[1]]);
    let first_r = i16::from_le_bytes([pcm_le[2], pcm_le[3]]);

    let mut st_l = ImaState::from_header(first_l, 0);
    let mut st_r = ImaState::from_header(first_r, 0);

    let remaining = frames.saturating_sub(1);
    let mut out = Vec::with_capacity(6 + remaining);
    out.extend_from_slice(&first_l.to_le_bytes());
    out.push(0);
    out.extend_from_slice(&first_r.to_le_bytes());
    out.push(0);

    for f in 1..frames {
        let base = f * 4;
        let l = i16::from_le_bytes([pcm_le[base], pcm_le[base + 1]]);
        let r = i16::from_le_bytes([pcm_le[base + 2], pcm_le[base + 3]]);
        let nl = st_l.encode_sample(l);
        let nr = st_r.encode_sample(r);
        out.push((nl & 0x0F) | ((nr & 0x0F) << 4));
    }

    (out, frames.min(u16::MAX as usize) as u16)
}

/// Decodes stereo IMA-ADPCM bytes back into stereo `i16` LE PCM bytes.
pub fn decode_adpcm_to_stereo_i16(adpcm: &[u8], expected_frames: u16) -> Vec<u8> {
    if adpcm.len() < 6 {
        return Vec::new();
    }
    let first_l = i16::from_le_bytes([adpcm[0], adpcm[1]]);
    let idx_l = adpcm[2];
    let first_r = i16::from_le_bytes([adpcm[3], adpcm[4]]);
    let idx_r = adpcm[5];

    let mut st_l = ImaState::from_header(first_l, idx_l);
    let mut st_r = ImaState::from_header(first_r, idx_r);

    let max_body = adpcm.len() - 6;
    let body_frames = if expected_frames > 0 {
        ((expected_frames as usize).saturating_sub(1)).min(max_body)
    } else {
        max_body
    };

    let mut out = Vec::with_capacity((1 + body_frames) * 4);
    out.extend_from_slice(&first_l.to_le_bytes());
    out.extend_from_slice(&first_r.to_le_bytes());

    for &packed in &adpcm[6..6 + body_frames] {
        let l = st_l.decode_nibble(packed & 0x0F);
        let r = st_r.decode_nibble((packed >> 4) & 0x0F);
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{pcm_rms_i16_le, AudioCapturer, SyntheticAudioCapturer};

    #[test]
    fn adpcm_achieves_4x_compression_and_preserves_sine_wave() {
        let mut cap = SyntheticAudioCapturer::new();
        let chunk = cap.capture_chunk(20).unwrap().unwrap();
        assert_eq!(chunk.pcm_i16_le.len(), 960 * 4);

        let (encoded, frames) = encode_stereo_i16_to_adpcm(&chunk.pcm_i16_le);
        assert_eq!(frames, 960);
        // 6 + 959 = 965 bytes vs 3840 bytes PCM (~3.98x smaller, single UDP packet!)
        assert_eq!(encoded.len(), 6 + 959);

        let decoded = decode_adpcm_to_stereo_i16(&encoded, frames);
        assert_eq!(decoded.len(), chunk.pcm_i16_le.len());

        // Check SNR / error against original 440Hz sine wave
        let orig_rms = pcm_rms_i16_le(&chunk.pcm_i16_le) as f64;
        let dec_rms = pcm_rms_i16_le(&decoded) as f64;
        assert!((orig_rms - dec_rms).abs() < 300.0);

        let mut err_sq = 0.0f64;
        let samples = decoded.len() / 2;
        for i in 0..samples {
            let a = i16::from_le_bytes([chunk.pcm_i16_le[i * 2], chunk.pcm_i16_le[i * 2 + 1]]) as f64;
            let b = i16::from_le_bytes([decoded[i * 2], decoded[i * 2 + 1]]) as f64;
            let d = a - b;
            err_sq += d * d;
        }
        let err_rms = (err_sq / samples as f64).sqrt();
        assert!(err_rms < 400.0, "ADPCM error RMS too high: {err_rms}");
    }
}
