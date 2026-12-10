use super::{AudioCapturer, AudioChunk, AudioError};

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::audio::win_helpers::{
        parse_wasapi_format, ComGuard, MixFormatGuard, SampleKind, WasapiFormatInfo,
    };
    use crate::audio::{
        convert_float_to_stereo_i16_le, convert_i16_to_stereo_i16_le, is_near_silent_pcm_i16_le,
    };
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    pub struct WasapiLoopbackCapturer {
        _com: ComGuard,
        _audio_client: IAudioClient,
        capture_client: IAudioCaptureClient,
        format: WasapiFormatInfo,
    }

    // Initialized with COINIT_MULTITHREADED (MTA) and owned by a single capture thread.
    unsafe impl Send for WasapiLoopbackCapturer {}

    impl WasapiLoopbackCapturer {
        pub fn new() -> Result<Self, AudioError> {
            let com = ComGuard::init_mta();
            unsafe {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| {
                        AudioError::Unavailable(format!("MMDeviceEnumerator failed: {e}"))
                    })?;
                let device = enumerator
                    .GetDefaultAudioEndpoint(eRender, eConsole)
                    .map_err(|e| {
                        AudioError::Unavailable(format!("GetDefaultAudioEndpoint failed: {e}"))
                    })?;
                let audio_client: IAudioClient =
                    device.Activate(CLSCTX_ALL, None).map_err(|e| {
                        AudioError::Unavailable(format!("Activate IAudioClient failed: {e}"))
                    })?;
                let mix_ptr = audio_client
                    .GetMixFormat()
                    .map_err(|e| AudioError::Unavailable(format!("GetMixFormat failed: {e}")))?;
                let _mix_guard = MixFormatGuard(mix_ptr);
                let format = parse_wasapi_format(mix_ptr)?;

                // 100 ms shared-mode loopback buffer (units of 100 nanoseconds).
                audio_client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_LOOPBACK,
                        1_000_000,
                        0,
                        mix_ptr,
                        None,
                    )
                    .map_err(|e| {
                        AudioError::Unavailable(format!("WASAPI loopback Initialize failed: {e}"))
                    })?;

                let capture_client: IAudioCaptureClient = audio_client
                    .GetService()
                    .map_err(|e| AudioError::Unavailable(format!("GetService capture failed: {e}")))?;

                audio_client
                    .Start()
                    .map_err(|e| AudioError::Unavailable(format!("WASAPI Start failed: {e}")))?;

                log::info!(
                    "WASAPI loopback audio capture started: {} Hz, {} ch, {:?}",
                    format.sample_rate,
                    format.channels,
                    format.sample_kind
                );

                Ok(Self {
                    _com: com,
                    _audio_client: audio_client,
                    capture_client,
                    format,
                })
            }
        }
    }

    impl AudioCapturer for WasapiLoopbackCapturer {
        fn capture_chunk(&mut self, timeout_ms: u32) -> Result<Option<AudioChunk>, AudioError> {
            let deadline = std::time::Instant::now()
                + std::time::Duration::from_millis(timeout_ms.max(5) as u64);

            loop {
                let next_frames = unsafe {
                    self.capture_client
                        .GetNextPacketSize()
                        .map_err(|e| AudioError::Io(format!("GetNextPacketSize failed: {e}")))?
                };
                if next_frames > 0 {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }

            let mut pcm_out = Vec::new();
            let bytes_per_sample = match self.format.sample_kind {
                SampleKind::Float32 => 4usize,
                SampleKind::Int16 => 2usize,
            };
            let frame_bytes = (self.format.channels as usize) * bytes_per_sample;

            loop {
                let next_frames = unsafe {
                    self.capture_client
                        .GetNextPacketSize()
                        .map_err(|e| AudioError::Io(format!("GetNextPacketSize failed: {e}")))?
                };
                if next_frames == 0 {
                    break;
                }

                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut frames_read = 0u32;
                let mut flags = 0u32;
                unsafe {
                    self.capture_client
                        .GetBuffer(&mut data_ptr, &mut frames_read, &mut flags, None, None)
                        .map_err(|e| AudioError::Io(format!("Capture GetBuffer failed: {e}")))?;
                }

                let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                if !is_silent && !data_ptr.is_null() && frames_read > 0 {
                    let byte_len = (frames_read as usize) * frame_bytes;
                    let raw = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                    let converted = match self.format.sample_kind {
                        SampleKind::Float32 => {
                            convert_float_to_stereo_i16_le(raw, self.format.channels as usize)
                        }
                        SampleKind::Int16 => {
                            convert_i16_to_stereo_i16_le(raw, self.format.channels as usize)
                        }
                    };
                    pcm_out.extend_from_slice(&converted);
                }

                unsafe {
                    self.capture_client
                        .ReleaseBuffer(frames_read)
                        .map_err(|e| AudioError::Io(format!("Capture ReleaseBuffer failed: {e}")))?;
                }
            }

            if pcm_out.is_empty() || is_near_silent_pcm_i16_le(&pcm_out) {
                return Ok(None);
            }

            Ok(Some(AudioChunk {
                sample_rate: self.format.sample_rate,
                channels: 2,
                pcm_i16_le: pcm_out,
            }))
        }

        fn sample_rate(&self) -> u32 {
            self.format.sample_rate
        }

        fn channels(&self) -> u16 {
            2
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub struct WasapiLoopbackCapturer;
    impl WasapiLoopbackCapturer {
        pub fn new() -> Result<Self, AudioError> {
            Err(AudioError::Unavailable("WASAPI is Windows-only".into()))
        }
    }
    impl AudioCapturer for WasapiLoopbackCapturer {
        fn capture_chunk(&mut self, _timeout_ms: u32) -> Result<Option<AudioChunk>, AudioError> {
            Ok(None)
        }
        fn sample_rate(&self) -> u32 {
            48_000
        }
        fn channels(&self) -> u16 {
            2
        }
    }
}

pub use imp::WasapiLoopbackCapturer;
