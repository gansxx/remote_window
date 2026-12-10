use crate::audio::capture::WasapiLoopbackCapturer;
use crate::audio::{AudioCapturer, AudioError};
use crate::auth::{generate_nonce, generate_random_hex_token, verify_auth_response};
use crate::capture::{
    AutoCapturer, CaptureEngine, CaptureError, CaptureOutcome, CapturedFrame, ScreenCapturer,
};
use crate::codec::encode_bgra_to_jpeg;
use crate::input::InputInjector;
use crate::privacy::{lock_workstation, PrivacyCurtain};
use crate::protocol::{
    read_message, write_message, AuthKind, ClientMessage, ServerMessage, StreamConfig,
    PROTOCOL_VERSION,
};
use crate::settings::AppSettings;
use crate::transport::{bind_listener, LinkInfo, ListenMode, SessionStream};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub bind_addr: String,
    pub password: String,
    pub persist_trust: bool,
}

impl HostConfig {
    pub fn lan(port: u16, password: String) -> Self {
        Self {
            bind_addr: format!("0.0.0.0:{port}"),
            password,
            persist_trust: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HostStatus {
    pub running: bool,
    pub listening_addr: String,
    pub active_client: Option<String>,
    pub link_info: Option<LinkInfo>,
    pub capture_engine: Option<CaptureEngine>,
    pub screen_size: (u32, u32),
    pub fps: f32,
    pub kbps: f32,
    pub audio_active: bool,
    pub audio_kbps: f32,
    pub privacy_screen_active: bool,
    pub last_error: Option<String>,
}

pub type CapturerFactory =
    Arc<dyn Fn() -> Result<Box<dyn ScreenCapturer>, CaptureError> + Send + Sync>;

pub type AudioCapturerFactory =
    Arc<dyn Fn() -> Result<Box<dyn AudioCapturer>, AudioError> + Send + Sync>;

pub struct HostHandle {
    stop_tx: Option<watch::Sender<bool>>,
    status: Arc<Mutex<HostStatus>>,
}

impl HostHandle {
    pub fn start(config: HostConfig, rt: &tokio::runtime::Handle) -> Self {
        let video_factory: CapturerFactory = Arc::new(|| Ok(Box::new(AutoCapturer::new()?)));
        let audio_factory: AudioCapturerFactory =
            Arc::new(|| Ok(Box::new(WasapiLoopbackCapturer::new()?)));
        Self::start_with_factories(config, video_factory, audio_factory, rt)
    }

    pub fn start_with_capturer(
        config: HostConfig,
        capturer_factory: CapturerFactory,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        let audio_factory: AudioCapturerFactory =
            Arc::new(|| Ok(Box::new(WasapiLoopbackCapturer::new()?)));
        Self::start_with_factories(config, capturer_factory, audio_factory, rt)
    }

    pub fn start_with_factories(
        config: HostConfig,
        capturer_factory: CapturerFactory,
        audio_factory: AudioCapturerFactory,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        let (stop_tx, stop_rx) = watch::channel(false);
        let status = Arc::new(Mutex::new(HostStatus {
            running: true,
            ..Default::default()
        }));

        let status_clone = Arc::clone(&status);
        rt.spawn(async move {
            if let Err(err) = run_host(
                config,
                capturer_factory,
                audio_factory,
                stop_rx,
                status_clone.clone(),
            )
            .await
            {
                let mut st = status_clone.lock().unwrap();
                st.running = false;
                st.active_client = None;
                st.link_info = None;
                st.audio_active = false;
                st.audio_kbps = 0.0;
                st.last_error = Some(err.to_string());
            } else {
                let mut st = status_clone.lock().unwrap();
                st.running = false;
                st.active_client = None;
                st.link_info = None;
                st.audio_active = false;
                st.audio_kbps = 0.0;
            }
        });

        Self {
            stop_tx: Some(stop_tx),
            status,
        }
    }

    pub fn status(&self) -> HostStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
        }
    }
}

impl Drop for HostHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

struct ActiveSessionGuard {
    flag: Arc<AtomicBool>,
    status: Arc<Mutex<HostStatus>>,
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
        let mut st = self.status.lock().unwrap();
        st.active_client = None;
        st.link_info = None;
        st.fps = 0.0;
        st.kbps = 0.0;
        st.audio_active = false;
        st.audio_kbps = 0.0;
        st.privacy_screen_active = false;
    }
}

async fn run_host(
    config: HostConfig,
    capturer_factory: CapturerFactory,
    audio_factory: AudioCapturerFactory,
    mut stop_rx: watch::Receiver<bool>,
    status: Arc<Mutex<HostStatus>>,
) -> anyhow::Result<()> {
    let listener = bind_listener(ListenMode::DirectTcp {
        bind_addr: config.bind_addr.clone(),
    })
    .await?;

    {
        let mut st = status.lock().unwrap();
        st.running = true;
        st.listening_addr = listener.local_desc();
        st.last_error = None;
    }
    log::info!("Host listening on {}", listener.local_desc());

    let session_active = Arc::new(AtomicBool::new(false));
    let password = Arc::new(config.password);
    let memory_trust = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let persist_trust = config.persist_trust;

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            accept_res = listener.accept() => {
                match accept_res {
                    Ok(session_stream) => {
                        if session_active
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_err()
                        {
                            tokio::spawn(async move {
                                let _ = reject_busy_client(session_stream).await;
                            });
                            continue;
                        }

                        let guard_flag = Arc::clone(&session_active);
                        let st_clone = Arc::clone(&status);
                        let pw_clone = Arc::clone(&password);
                        let trust_clone = Arc::clone(&memory_trust);
                        let factory_clone = Arc::clone(&capturer_factory);
                        let audio_clone = Arc::clone(&audio_factory);
                        let stop_clone = stop_rx.clone();
                        tokio::spawn(async move {
                            let _guard = ActiveSessionGuard {
                                flag: guard_flag,
                                status: st_clone.clone(),
                            };
                            if let Err(err) = handle_session(
                                session_stream,
                                &pw_clone,
                                persist_trust,
                                trust_clone,
                                factory_clone,
                                audio_clone,
                                stop_clone,
                                st_clone.clone(),
                            )
                            .await
                            {
                                log::warn!("Host session ended: {err}");
                                st_clone.lock().unwrap().last_error = Some(err.to_string());
                            }
                        });
                    }
                    Err(err) => {
                        log::warn!("Host accept error: {err}");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        }
    }

    Ok(())
}

async fn reject_busy_client(mut session: SessionStream) -> anyhow::Result<()> {
    let msg = ServerMessage::AuthResult {
        ok: false,
        reason: Some("当前已有控制端连接，仅支持单客户端控制".into()),
        issued_trust_token: None,
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(3),
        write_message(&mut session.stream, &msg),
    )
    .await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_session(
    mut session: SessionStream,
    password: &str,
    persist_trust: bool,
    memory_trust: Arc<Mutex<HashMap<String, String>>>,
    capturer_factory: CapturerFactory,
    audio_factory: AudioCapturerFactory,
    mut stop_rx: watch::Receiver<bool>,
    status: Arc<Mutex<HostStatus>>,
) -> anyhow::Result<()> {
    let nonce = generate_nonce();
    let (screen_w, screen_h) = query_screen_metrics();
    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-Host".to_string());

    let challenge = ServerMessage::AuthChallenge {
        protocol_version: PROTOCOL_VERSION,
        nonce,
        host_name,
        screen_width: screen_w,
        screen_height: screen_h,
    };
    write_message(&mut session.stream, &challenge).await?;

    let auth_msg: ClientMessage = tokio::time::timeout(
        Duration::from_secs(10),
        read_message(&mut session.stream),
    )
    .await
    .map_err(|_| anyhow::anyhow!("客户端鉴权超时"))??;

    let (initial_config, issued_trust_token) = match auth_msg {
        ClientMessage::AuthResponse {
            protocol_version,
            auth_kind,
            client_id,
            client_name,
            response,
            initial_config,
        } => {
            if protocol_version != PROTOCOL_VERSION {
                let fail = ServerMessage::AuthResult {
                    ok: false,
                    reason: Some(format!("协议版本不匹配 (期望 v{PROTOCOL_VERSION})")),
                    issued_trust_token: None,
                };
                let _ = write_message(&mut session.stream, &fail).await;
                return Ok(());
            }

            match auth_kind {
                AuthKind::Password => {
                    if !verify_auth_response(password, &nonce, &response) {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let fail = ServerMessage::AuthResult {
                            ok: false,
                            reason: Some("访问密码错误".into()),
                            issued_trust_token: None,
                        };
                        let _ = write_message(&mut session.stream, &fail).await;
                        return Ok(());
                    }
                    let issued = if !client_id.trim().is_empty() {
                        let tok = generate_random_hex_token(32);
                        memory_trust
                            .lock()
                            .unwrap()
                            .insert(client_id.clone(), tok.clone());
                        if persist_trust {
                            let mut s = AppSettings::load();
                            s.upsert_trusted_client(&client_id, &client_name, &tok);
                            if let Err(err) = s.save() {
                                log::warn!("Failed to persist trusted client token: {err}");
                            }
                        }
                        Some(tok)
                    } else {
                        None
                    };
                    (initial_config.sanitized(), issued)
                }
                AuthKind::TrustedToken { client_id: cid } => {
                    let stored_tok = if persist_trust {
                        AppSettings::load()
                            .find_trusted_token(&cid)
                            .map(|s| s.to_string())
                    } else {
                        None
                    }
                    .or_else(|| memory_trust.lock().unwrap().get(&cid).cloned());

                    let valid = stored_tok
                        .as_deref()
                        .is_some_and(|tok| verify_auth_response(tok, &nonce, &response));
                    if !valid {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        let fail = ServerMessage::AuthResult {
                            ok: false,
                            reason: Some("免密信任凭证无效或已撤销，请使用访问密码重新连接".into()),
                            issued_trust_token: None,
                        };
                        let _ = write_message(&mut session.stream, &fail).await;
                        return Ok(());
                    }
                    (initial_config.sanitized(), None)
                }
            }
        }
        _ => {
            let fail = ServerMessage::AuthResult {
                ok: false,
                reason: Some("无效的握手消息".into()),
                issued_trust_token: None,
            };
            let _ = write_message(&mut session.stream, &fail).await;
            return Ok(());
        }
    };

    write_message(
        &mut session.stream,
        &ServerMessage::AuthResult {
            ok: true,
            reason: None,
            issued_trust_token,
        },
    )
    .await?;

    {
        let mut st = status.lock().unwrap();
        st.active_client = Some(session.peer_desc.clone());
        st.link_info = Some(session.link_info.clone());
        st.last_error = None;
    }
    log::info!(
        "Authenticated remote client: {} ({})",
        session.peer_desc,
        session.link_info.mode_label
    );

    let (mut reader, mut writer) = tokio::io::split(session.stream);
    let stream_config = Arc::new(Mutex::new(initial_config));
    let session_stop = Arc::new(AtomicBool::new(false));
    let (frame_tx, mut frame_rx) = watch::channel::<Option<Arc<ServerMessage>>>(None);
    let (audio_tx, mut audio_rx) = mpsc::channel::<ServerMessage>(8);
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<ServerMessage>(32);

    // Spawn dedicated capture + JPEG encode thread.
    let cap_stop = Arc::clone(&session_stop);
    let cap_cfg = Arc::clone(&stream_config);
    let cap_status = Arc::clone(&status);
    let cap_thread = std::thread::Builder::new()
        .name("host-capture-encode".into())
        .spawn(move || {
            run_capture_loop(cap_stop, cap_cfg, frame_tx, cap_status, capturer_factory);
        })?;

    // Spawn dedicated WASAPI loopback audio capture thread.
    let aud_stop = Arc::clone(&session_stop);
    let aud_cfg = Arc::clone(&stream_config);
    let aud_status = Arc::clone(&status);
    let aud_thread = std::thread::Builder::new()
        .name("host-audio-capture".into())
        .spawn(move || {
            run_audio_loop(aud_stop, aud_cfg, audio_tx, aud_status, audio_factory);
        })?;

    // Spawn network writer task giving control messages and audio priority over video frames.
    let writer_stop = Arc::clone(&session_stop);
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                ctrl = ctrl_rx.recv() => {
                    match ctrl {
                        Some(msg) => {
                            if write_message(&mut writer, &msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                aud = audio_rx.recv() => {
                    match aud {
                        Some(msg) => {
                            if write_message(&mut writer, &msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                changed = frame_rx.changed() => {
                    if changed.is_err() || writer_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let maybe_frame = frame_rx.borrow_and_update().clone();
                    if let Some(frame_msg) = maybe_frame {
                        if write_message(&mut writer, frame_msg.as_ref()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    });

    // Reader & input injection loop.
    let mut injector = InputInjector::new();
    let mut privacy_curtain = PrivacyCurtain::new();
    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            msg_res = read_message::<_, ClientMessage>(&mut reader) => {
                match msg_res {
                    Ok(ClientMessage::UpdateConfig(cfg)) => {
                        *stream_config.lock().unwrap() = cfg.sanitized();
                    }
                    Ok(ClientMessage::Input(ev)) => {
                        injector.apply(&ev);
                    }
                    Ok(ClientMessage::Ping { seq, timestamp_ms }) => {
                        let _ = ctrl_tx.try_send(ServerMessage::Pong { seq, timestamp_ms });
                    }
                    Ok(ClientMessage::SetPrivacyScreen(enable)) => {
                        let actual = privacy_curtain.set_enabled(enable);
                        status.lock().unwrap().privacy_screen_active = actual;
                        let _ = ctrl_tx.try_send(ServerMessage::PrivacyScreenState(actual));
                    }
                    Ok(ClientMessage::LockRemoteWorkstation) => {
                        let ok = lock_workstation();
                        let note = if ok {
                            "已锁定远端 Windows 工作站".to_string()
                        } else {
                            "锁定远端工作站失败（可能无交互会话权限）".to_string()
                        };
                        let _ = ctrl_tx.try_send(ServerMessage::Notice(note));
                    }
                    Ok(ClientMessage::Disconnect) => {
                        break;
                    }
                    Ok(ClientMessage::AuthResponse { .. }) => {}
                    Err(_) => {
                        break;
                    }
                }
            }
        }
    }

    drop(privacy_curtain);
    session_stop.store(true, Ordering::SeqCst);
    injector.release_all();
    writer_task.abort();
    let _ = cap_thread.join();
    let _ = aud_thread.join();

    Ok(())
}

fn run_capture_loop(
    stop: Arc<AtomicBool>,
    stream_config: Arc<Mutex<StreamConfig>>,
    frame_tx: watch::Sender<Option<Arc<ServerMessage>>>,
    status: Arc<Mutex<HostStatus>>,
    capturer_factory: CapturerFactory,
) {
    let mut capturer = match capturer_factory() {
        Ok(c) => c,
        Err(err) => {
            log::error!("Failed to initialize screen capturer: {err}");
            status.lock().unwrap().last_error = Some(err.to_string());
            return;
        }
    };

    {
        let mut st = status.lock().unwrap();
        st.capture_engine = Some(capturer.engine());
        st.screen_size = capturer.dimensions();
    }

    let mut seq = 0u64;
    let mut window_start = Instant::now();
    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0usize;
    let mut last_frame: Option<CapturedFrame> = None;
    let mut last_cfg = *stream_config.lock().unwrap();

    while !stop.load(Ordering::Relaxed) {
        let tick_start = Instant::now();
        let cfg = *stream_config.lock().unwrap();
        let config_visual_changed =
            cfg.jpeg_quality != last_cfg.jpeg_quality || cfg.scale_percent != last_cfg.scale_percent;
        last_cfg = cfg;
        let interval = Duration::from_secs_f64(1.0 / (cfg.target_fps.max(1) as f64));
        let wait_ms = interval.as_millis().clamp(10, 100) as u32;

        let mut frame_to_encode: Option<CapturedFrame> = None;
        match capturer.capture(wait_ms) {
            Ok(CaptureOutcome::Frame(frame)) => {
                last_frame = Some(frame.clone());
                frame_to_encode = Some(frame);
            }
            Ok(CaptureOutcome::NoChange) => {
                if config_visual_changed {
                    frame_to_encode = last_frame.clone();
                }
            }
            Err(CaptureError::AccessDenied(msg)) => {
                status.lock().unwrap().last_error = Some(msg);
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(err) => {
                log::error!("Capture loop error: {err}");
                status.lock().unwrap().last_error = Some(err.to_string());
                std::thread::sleep(Duration::from_millis(200));
            }
        }

        if let Some(frame) = frame_to_encode {
            match encode_bgra_to_jpeg(
                &frame.bgra,
                frame.width,
                frame.height,
                cfg.scale_percent,
                cfg.jpeg_quality,
            ) {
                Ok((ew, eh, jpeg_data)) => {
                    seq += 1;
                    let payload_len = jpeg_data.len();
                    let msg = Arc::new(ServerMessage::VideoFrame {
                        seq,
                        capture_width: frame.width,
                        capture_height: frame.height,
                        encoded_width: ew,
                        encoded_height: eh,
                        jpeg_data,
                    });
                    if frame_tx.send(Some(msg)).is_err() {
                        break;
                    }
                    status.lock().unwrap().last_error = None;
                    frames_in_window += 1;
                    bytes_in_window += payload_len;
                }
                Err(err) => {
                    log::warn!("JPEG encode error: {err}");
                }
            }
        }

        let elapsed_win = window_start.elapsed();
        if elapsed_win >= Duration::from_secs(1) {
            let secs = elapsed_win.as_secs_f32().max(0.001);
            let mut st = status.lock().unwrap();
            st.capture_engine = Some(capturer.engine());
            st.screen_size = capturer.dimensions();
            st.fps = (frames_in_window as f32) / secs;
            st.kbps = (bytes_in_window as f32) / 1024.0 / secs;
            frames_in_window = 0;
            bytes_in_window = 0;
            window_start = Instant::now();
        }

        let tick_elapsed = tick_start.elapsed();
        if tick_elapsed < interval {
            std::thread::sleep(interval - tick_elapsed);
        }
    }
}

fn run_audio_loop(
    stop: Arc<AtomicBool>,
    stream_config: Arc<Mutex<StreamConfig>>,
    audio_tx: mpsc::Sender<ServerMessage>,
    status: Arc<Mutex<HostStatus>>,
    audio_factory: AudioCapturerFactory,
) {
    let mut capturer = match audio_factory() {
        Ok(c) => c,
        Err(err) => {
            log::warn!("Audio loopback capture unavailable, continuing video-only: {err}");
            status.lock().unwrap().audio_active = false;
            return;
        }
    };

    status.lock().unwrap().audio_active = true;
    let mut seq = 0u64;
    let mut win_start = Instant::now();
    let mut bytes_in_win = 0usize;

    while !stop.load(Ordering::Relaxed) {
        let enabled = stream_config.lock().unwrap().audio_enabled;
        if !enabled {
            std::thread::sleep(Duration::from_millis(50));
            if win_start.elapsed() >= Duration::from_secs(1) {
                status.lock().unwrap().audio_kbps = 0.0;
                bytes_in_win = 0;
                win_start = Instant::now();
            }
            continue;
        }

        match capturer.capture_chunk(20) {
            Ok(Some(chunk)) => {
                seq += 1;
                let byte_len = chunk.pcm_i16_le.len();
                let msg = ServerMessage::AudioFrame {
                    seq,
                    sample_rate: chunk.sample_rate,
                    channels: chunk.channels,
                    pcm_i16_le: chunk.pcm_i16_le,
                };
                match audio_tx.try_send(msg) {
                    Ok(()) => {
                        bytes_in_win += byte_len;
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => break,
                    Err(mpsc::error::TrySendError::Full(_)) => {}
                }
            }
            Ok(None) => {}
            Err(err) => {
                log::warn!("Audio capture error: {err}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }

        let elapsed = win_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let secs = elapsed.as_secs_f32().max(0.001);
            status.lock().unwrap().audio_kbps = (bytes_in_win as f32) / 1024.0 / secs;
            bytes_in_win = 0;
            win_start = Instant::now();
        }
    }
}

#[cfg(windows)]
fn query_screen_metrics() -> (u32, u32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN).max(1) as u32,
            GetSystemMetrics(SM_CYSCREEN).max(1) as u32,
        )
    }
}

#[cfg(not(windows))]
fn query_screen_metrics() -> (u32, u32) {
    (1920, 1080)
}
