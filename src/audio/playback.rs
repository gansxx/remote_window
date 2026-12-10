use super::AudioChunk;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

pub struct AudioPlayer {
    tx: mpsc::SyncSender<AudioChunk>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AudioPlayer {
    pub fn start(initial_muted: bool) -> Self {
        let (tx, rx) = mpsc::sync_channel::<AudioChunk>(8);
        let muted = Arc::new(AtomicBool::new(initial_muted));
        let stop = Arc::new(AtomicBool::new(false));

        let muted_c = Arc::clone(&muted);
        let stop_c = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("client-audio-player".into())
            .spawn(move || {
                #[cfg(windows)]
                win_player::run_playback_loop(rx, muted_c, stop_c);
                #[cfg(not(windows))]
                {
                    let _ = (rx, muted_c, stop_c);
                }
            })
            .ok();

        Self {
            tx,
            muted,
            stop,
            thread,
        }
    }

    pub fn push(&self, chunk: AudioChunk) {
        if !self.muted.load(Ordering::Relaxed) {
            let _ = self.tx.try_send(chunk);
        }
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(windows)]
mod win_player {
    use super::*;
    use crate::audio::win_helpers::{
        parse_wasapi_format, ComGuard, MixFormatGuard, SampleKind, WasapiFormatInfo,
    };
    use crate::audio::{resample_stereo_i16_to_f32, resample_stereo_i16_to_i16};
    use std::collections::VecDeque;
    use std::time::Duration;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    struct RenderPipeline {
        _com: ComGuard,
        _audio_client: IAudioClient,
        render_client: IAudioRenderClient,
        buffer_frames: u32,
        format: WasapiFormatInfo,
    }

    impl RenderPipeline {
        fn new() -> anyhow::Result<Self> {
            let com = ComGuard::init_mta();
            unsafe {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
                let audio_client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                let mix_ptr = audio_client.GetMixFormat()?;
                let _mix_guard = MixFormatGuard(mix_ptr);
                let format = parse_wasapi_format(mix_ptr)?;

                audio_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    0,
                    1_000_000,
                    0,
                    mix_ptr,
                    None,
                )?;
                let buffer_frames = audio_client.GetBufferSize()?;
                let render_client: IAudioRenderClient = audio_client.GetService()?;
                audio_client.Start()?;

                log::info!(
                    "WASAPI audio playback initialized: {} Hz, {} ch, {:?}",
                    format.sample_rate,
                    format.channels,
                    format.sample_kind
                );

                Ok(Self {
                    _com: com,
                    _audio_client: audio_client,
                    render_client,
                    buffer_frames,
                    format,
                })
            }
        }
    }

    pub fn run_playback_loop(
        rx: mpsc::Receiver<AudioChunk>,
        muted: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    ) {
        let Ok(pipeline) = RenderPipeline::new() else {
            log::warn!("No WASAPI audio output device available; remote audio playback disabled");
            while !stop.load(Ordering::Relaxed) {
                if rx.recv_timeout(Duration::from_millis(100)).is_err() {
                    continue;
                }
            }
            return;
        };

        let out_rate = pipeline.format.sample_rate;
        let out_ch = pipeline.format.channels as usize;
        let max_queued_samples = (out_rate as usize) * out_ch / 3; // cap ~330ms to keep latency tight
        let mut queue_f32: VecDeque<f32> = VecDeque::new();
        let mut queue_i16: VecDeque<i16> = VecDeque::new();

        while !stop.load(Ordering::Relaxed) {
            if muted.load(Ordering::Relaxed) {
                while rx.try_recv().is_ok() {}
                queue_f32.clear();
                queue_i16.clear();
                std::thread::sleep(Duration::from_millis(30));
                continue;
            }

            // Drain newly arrived chunks into the local playout buffer.
            loop {
                match rx.try_recv() {
                    Ok(chunk) => match pipeline.format.sample_kind {
                        SampleKind::Float32 => {
                            let samples = resample_stereo_i16_to_f32(
                                &chunk.pcm_i16_le,
                                chunk.sample_rate,
                                out_rate,
                                out_ch,
                            );
                            queue_f32.extend(samples);
                            while queue_f32.len() > max_queued_samples {
                                queue_f32.pop_front();
                            }
                        }
                        SampleKind::Int16 => {
                            let samples = resample_stereo_i16_to_i16(
                                &chunk.pcm_i16_le,
                                chunk.sample_rate,
                                out_rate,
                                out_ch,
                            );
                            queue_i16.extend(samples);
                            while queue_i16.len() > max_queued_samples {
                                queue_i16.pop_front();
                            }
                        }
                    },
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }

            let pending_frames = match pipeline.format.sample_kind {
                SampleKind::Float32 => queue_f32.len() / out_ch,
                SampleKind::Int16 => queue_i16.len() / out_ch,
            };

            if pending_frames == 0 {
                match rx.recv_timeout(Duration::from_millis(15)) {
                    Ok(chunk) => {
                        if !muted.load(Ordering::Relaxed) {
                            match pipeline.format.sample_kind {
                                SampleKind::Float32 => queue_f32.extend(resample_stereo_i16_to_f32(
                                    &chunk.pcm_i16_le,
                                    chunk.sample_rate,
                                    out_rate,
                                    out_ch,
                                )),
                                SampleKind::Int16 => queue_i16.extend(resample_stereo_i16_to_i16(
                                    &chunk.pcm_i16_le,
                                    chunk.sample_rate,
                                    out_rate,
                                    out_ch,
                                )),
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                continue;
            }

            unsafe {
                let Ok(padding) = pipeline._audio_client.GetCurrentPadding() else {
                    break;
                };
                let avail_frames = pipeline.buffer_frames.saturating_sub(padding) as usize;
                let write_frames = avail_frames.min(pending_frames);
                if write_frames == 0 {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }

                let Ok(dst_ptr) = pipeline.render_client.GetBuffer(write_frames as u32) else {
                    break;
                };
                let total_samples = write_frames * out_ch;
                match pipeline.format.sample_kind {
                    SampleKind::Float32 => {
                        let dst = std::slice::from_raw_parts_mut(
                            dst_ptr as *mut f32,
                            total_samples,
                        );
                        for slot in dst.iter_mut() {
                            *slot = queue_f32.pop_front().unwrap_or(0.0);
                        }
                    }
                    SampleKind::Int16 => {
                        let dst = std::slice::from_raw_parts_mut(
                            dst_ptr as *mut i16,
                            total_samples,
                        );
                        for slot in dst.iter_mut() {
                            *slot = queue_i16.pop_front().unwrap_or(0);
                        }
                    }
                }
                let _ = pipeline
                    .render_client
                    .ReleaseBuffer(write_frames as u32, 0);
            }
        }
    }
}
