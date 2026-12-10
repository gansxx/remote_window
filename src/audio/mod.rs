pub mod adpcm;
pub mod capture;
pub mod playback;

use std::f32::consts::TAU;
use thiserror::Error;

#[cfg(windows)]
pub(crate) mod win_helpers {
    use super::AudioError;
    use std::ffi::c_void;
    use windows::core::GUID;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE};
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
    };

    pub const WAVE_FORMAT_PCM_TAG: u16 = 1;
    pub const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
    pub const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;

    pub const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    pub const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    pub struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        pub fn init_mta() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let should_uninit = hr.is_ok() && hr != RPC_E_CHANGED_MODE;
            Self { should_uninit }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    pub struct MixFormatGuard(pub *mut WAVEFORMATEX);

    impl Drop for MixFormatGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CoTaskMemFree(Some(self.0 as *const c_void));
                }
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SampleKind {
        Float32,
        Int16,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct WasapiFormatInfo {
        pub sample_rate: u32,
        pub channels: u16,
        pub sample_kind: SampleKind,
    }

    /// Safely inspects a packed WASAPI `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` pointer.
    pub unsafe fn parse_wasapi_format(
        wf_ptr: *const WAVEFORMATEX,
    ) -> Result<WasapiFormatInfo, AudioError> {
        if wf_ptr.is_null() {
            return Err(AudioError::Unavailable("null WAVEFORMATEX".into()));
        }
        let wf = std::ptr::read_unaligned(wf_ptr);
        let sample_rate = wf.nSamplesPerSec;
        let channels = wf.nChannels;
        let bits = wf.wBitsPerSample;
        let tag = wf.wFormatTag;

        let sample_kind = if tag == WAVE_FORMAT_IEEE_FLOAT_TAG && bits == 32 {
            SampleKind::Float32
        } else if tag == WAVE_FORMAT_PCM_TAG && bits == 16 {
            SampleKind::Int16
        } else if tag == WAVE_FORMAT_EXTENSIBLE_TAG {
            let ext = std::ptr::read_unaligned(wf_ptr as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            if sub == SUBTYPE_IEEE_FLOAT && bits == 32 {
                SampleKind::Float32
            } else if sub == SUBTYPE_PCM && bits == 16 {
                SampleKind::Int16
            } else {
                return Err(AudioError::Unavailable(format!(
                    "unsupported WASAPI extensible format (bits={bits})"
                )));
            }
        } else {
            return Err(AudioError::Unavailable(format!(
                "unsupported WASAPI format tag={tag}, bits={bits}"
            )));
        };

        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::Unavailable("invalid 0Hz/0ch mix format".into()));
        }

        Ok(WasapiFormatInfo {
            sample_rate,
            channels,
            sample_kind,
        })
    }
}

#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub sample_rate: u32,
    pub channels: u16,
    pub pcm_i16_le: Vec<u8>,
}

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("audio device unavailable: {0}")]
    Unavailable(String),
    #[error("audio I/O error: {0}")]
    Io(String),
}

pub trait AudioCapturer: Send {
    fn capture_chunk(&mut self, timeout_ms: u32) -> Result<Option<AudioChunk>, AudioError>;
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> u16;
}

/// Converts interleaved IEEE f32 PCM bytes into stereo 16-bit signed LE PCM bytes.
pub fn convert_float_to_stereo_i16_le(bytes: &[u8], in_channels: usize) -> Vec<u8> {
    if in_channels == 0 || bytes.len() < in_channels * 4 {
        return Vec::new();
    }
    let frame_bytes = in_channels * 4;
    let frames = bytes.len() / frame_bytes;
    let mut out = Vec::with_capacity(frames * 4);

    for f in 0..frames {
        let base = f * frame_bytes;
        let read_f32 = |ch: usize| -> f32 {
            let off = base + ch * 4;
            f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
        };
        let (l, r) = match in_channels {
            1 => {
                let m = read_f32(0);
                (m, m)
            }
            2 => (read_f32(0), read_f32(1)),
            n => {
                // Downmix multi-channel (e.g. 5.1/7.1) gently to stereo.
                let mut ls = 0.0f32;
                let mut rs = 0.0f32;
                let mut lc = 0usize;
                let mut rc = 0usize;
                for ch in 0..n {
                    let v = read_f32(ch);
                    if ch % 2 == 0 {
                        ls += v;
                        lc += 1;
                    } else {
                        rs += v;
                        rc += 1;
                    }
                }
                (
                    ls / (lc.max(1) as f32),
                    rs / (rc.max(1) as f32),
                )
            }
        };
        let li = (l.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        let ri = (r.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&li.to_le_bytes());
        out.extend_from_slice(&ri.to_le_bytes());
    }
    out
}

/// Converts interleaved i16 LE PCM bytes into stereo 16-bit signed LE PCM bytes.
pub fn convert_i16_to_stereo_i16_le(bytes: &[u8], in_channels: usize) -> Vec<u8> {
    if in_channels == 0 || bytes.len() < in_channels * 2 {
        return Vec::new();
    }
    if in_channels == 2 {
        let aligned = (bytes.len() / 4) * 4;
        return bytes[..aligned].to_vec();
    }
    let frame_bytes = in_channels * 2;
    let frames = bytes.len() / frame_bytes;
    let mut out = Vec::with_capacity(frames * 4);

    for f in 0..frames {
        let base = f * frame_bytes;
        let read_i16 = |ch: usize| -> i16 {
            let off = base + ch * 2;
            i16::from_le_bytes([bytes[off], bytes[off + 1]])
        };
        let (l, r) = if in_channels == 1 {
            let m = read_i16(0);
            (m, m)
        } else {
            (read_i16(0), read_i16(1))
        };
        out.extend_from_slice(&l.to_le_bytes());
        out.extend_from_slice(&r.to_le_bytes());
    }
    out
}

/// Returns `true` when all samples have magnitude `<= 8` (near-silent noise floor).
pub fn is_near_silent_pcm_i16_le(pcm_le: &[u8]) -> bool {
    for pair in pcm_le.chunks_exact(2) {
        let sample = i16::from_le_bytes([pair[0], pair[1]]);
        if sample.saturating_abs() > 8 {
            return false;
        }
    }
    true
}

/// Computes the RMS amplitude across all `i16` LE samples.
pub fn pcm_rms_i16_le(pcm_le: &[u8]) -> f32 {
    let mut sum_sq = 0.0f64;
    let mut count = 0usize;
    for pair in pcm_le.chunks_exact(2) {
        let s = i16::from_le_bytes([pair[0], pair[1]]) as f64;
        sum_sq += s * s;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum_sq / (count as f64)).sqrt() as f32
    }
}

/// Linearly resamples stereo i16 LE PCM to `out_rate` and `out_channels` as normalized `f32` samples.
pub fn resample_stereo_i16_to_f32(
    pcm_le: &[u8],
    in_rate: u32,
    out_rate: u32,
    out_channels: usize,
) -> Vec<f32> {
    let in_frames = pcm_le.len() / 4;
    if in_frames == 0 || in_rate == 0 || out_rate == 0 || out_channels == 0 {
        return Vec::new();
    }
    let out_frames = if in_rate == out_rate {
        in_frames
    } else {
        (((in_frames as u64) * (out_rate as u64)) / (in_rate as u64)).max(1) as usize
    };
    let read_lr = |idx: usize| -> (f32, f32) {
        let i = idx.min(in_frames - 1) * 4;
        let l = i16::from_le_bytes([pcm_le[i], pcm_le[i + 1]]) as f32 / 32768.0;
        let r = i16::from_le_bytes([pcm_le[i + 2], pcm_le[i + 3]]) as f32 / 32768.0;
        (l, r)
    };

    let mut out = Vec::with_capacity(out_frames * out_channels);
    for o in 0..out_frames {
        let (l, r) = if in_rate == out_rate {
            read_lr(o)
        } else {
            let pos = (o as f64) * (in_rate as f64) / (out_rate as f64);
            let idx0 = (pos.floor() as usize).min(in_frames - 1);
            let idx1 = (idx0 + 1).min(in_frames - 1);
            let frac = (pos - (idx0 as f64)) as f32;
            let (l0, r0) = read_lr(idx0);
            let (l1, r1) = read_lr(idx1);
            (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
        };
        match out_channels {
            1 => out.push(0.5 * (l + r)),
            2 => {
                out.push(l);
                out.push(r);
            }
            n => {
                out.push(l);
                out.push(r);
                for _ in 2..n {
                    out.push(0.0);
                }
            }
        }
    }
    out
}

/// Linearly resamples stereo i16 LE PCM to `out_rate` and `out_channels` as `i16` samples.
pub fn resample_stereo_i16_to_i16(
    pcm_le: &[u8],
    in_rate: u32,
    out_rate: u32,
    out_channels: usize,
) -> Vec<i16> {
    resample_stereo_i16_to_f32(pcm_le, in_rate, out_rate, out_channels)
        .into_iter()
        .map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect()
}

/// Deterministic 48 kHz stereo 440 Hz sine-wave generator for headless E2E audio testing.
pub struct SyntheticAudioCapturer {
    sample_rate: u32,
    phase: usize,
}

impl Default for SyntheticAudioCapturer {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntheticAudioCapturer {
    pub fn new() -> Self {
        Self {
            sample_rate: 48_000,
            phase: 0,
        }
    }
}

impl AudioCapturer for SyntheticAudioCapturer {
    fn capture_chunk(&mut self, timeout_ms: u32) -> Result<Option<AudioChunk>, AudioError> {
        let sleep_ms = timeout_ms.clamp(10, 25);
        std::thread::sleep(std::time::Duration::from_millis(sleep_ms as u64));

        let frames = ((self.sample_rate as usize) * (sleep_ms as usize)) / 1000;
        let mut pcm_i16_le = Vec::with_capacity(frames * 4);
        for _ in 0..frames {
            let t = (self.phase as f32) / (self.sample_rate as f32);
            let sample = ((t * 440.0 * TAU).sin() * 8000.0).round() as i16;
            let bytes = sample.to_le_bytes();
            pcm_i16_le.extend_from_slice(&bytes);
            pcm_i16_le.extend_from_slice(&bytes);
            self.phase = self.phase.wrapping_add(1);
        }
        Ok(Some(AudioChunk {
            sample_rate: self.sample_rate,
            channels: 2,
            pcm_i16_le,
        }))
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> u16 {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_to_stereo_i16_and_silence_detection() {
        let mut f_bytes = Vec::new();
        f_bytes.extend_from_slice(&0.5f32.to_le_bytes());
        f_bytes.extend_from_slice(&(-0.5f32).to_le_bytes());
        let pcm = convert_float_to_stereo_i16_le(&f_bytes, 2);
        assert_eq!(pcm.len(), 4);
        let l = i16::from_le_bytes([pcm[0], pcm[1]]);
        let r = i16::from_le_bytes([pcm[2], pcm[3]]);
        assert!((l - 16384).abs() <= 2);
        assert!((r + 16384).abs() <= 2);
        assert!(!is_near_silent_pcm_i16_le(&pcm));
        assert!(pcm_rms_i16_le(&pcm) > 10_000.0);

        let silent = vec![0u8; 64];
        assert!(is_near_silent_pcm_i16_le(&silent));
        assert_eq!(pcm_rms_i16_le(&silent), 0.0);
    }

    #[test]
    fn resample_changes_frame_count_proportionally() {
        let mut cap = SyntheticAudioCapturer::new();
        let chunk = cap.capture_chunk(20).unwrap().unwrap();
        assert_eq!(chunk.pcm_i16_le.len(), 960 * 4);
        assert!(pcm_rms_i16_le(&chunk.pcm_i16_le) > 3000.0);

        let down = resample_stereo_i16_to_f32(&chunk.pcm_i16_le, 48_000, 44_100, 2);
        assert_eq!(down.len(), 882 * 2);
        let up_i16 = resample_stereo_i16_to_i16(&chunk.pcm_i16_le, 48_000, 48_000, 1);
        assert_eq!(up_i16.len(), 960);
    }
}
