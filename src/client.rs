use crate::audio::playback::AudioPlayer;
use crate::audio::{pcm_rms_i16_le, AudioChunk};
use crate::auth::compute_auth_response;
use crate::codec::decode_jpeg_to_rgba;
use crate::protocol::{
    read_message_counted, write_message_counted, AuthKind, ClientMessage, InputEvent,
    ServerMessage, StreamConfig, PROTOCOL_VERSION,
};
use crate::session_log::SessionLogEntry;
use crate::transport::{connect_endpoint, Endpoint, LinkInfo};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

#[derive(Clone)]
pub struct DecodedFrame {
    pub seq: u64,
    pub capture_width: u32,
    pub capture_height: u32,
    pub image: egui::ColorImage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientState {
    Connecting,
    Connected,
    Disconnected(Option<String>),
}

#[derive(Debug, Clone, Default)]
pub struct ClientStats {
    pub fps: f32,
    pub rtt_ms: Option<u64>,
    pub kbps: f32,
    pub rx_kbps: f32,
    pub tx_kbps: f32,
    pub loss_rate_pct: f32,
    pub link_info: LinkInfo,
    pub audio_active: bool,
    pub audio_kbps: f32,
    pub audio_frames_received: u64,
    pub audio_peak_rms: f32,
    pub capture_width: u32,
    pub capture_height: u32,
    pub encoded_width: u32,
    pub encoded_height: u32,
    pub host_name: String,
    pub total_rx_bytes: u64,
    pub total_tx_bytes: u64,
    pub total_video_frames: u64,
    pub total_dropped_frames: u64,
    pub avg_fps: f32,
    pub avg_loss_pct: f32,
    pub avg_rtt_ms: Option<f32>,
    pub duration_secs: f32,
    pub privacy_screen_active: bool,
    pub issued_trust_token: Option<String>,
    pub used_passwordless_token: bool,
}

struct PendingVideoFrame {
    seq: u64,
    capture_width: u32,
    capture_height: u32,
    encoded_width: u32,
    encoded_height: u32,
    jpeg_data: Vec<u8>,
}

pub struct ClientHandle {
    tx: mpsc::Sender<ClientMessage>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    state: Arc<Mutex<ClientState>>,
    stats: Arc<Mutex<ClientStats>>,
    stop_flag: Arc<AtomicBool>,
    audio_muted: Arc<AtomicBool>,
    player_slot: Arc<Mutex<Option<AudioPlayer>>>,
    started_at: String,
    session_start: Instant,
}

impl ClientHandle {
    pub fn connect(
        endpoint: Endpoint,
        password: String,
        initial_config: StreamConfig,
        egui_ctx: Option<egui::Context>,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        Self::connect_with_options(endpoint, password, initial_config, true, egui_ctx, rt)
    }

    pub fn connect_with_options(
        endpoint: Endpoint,
        password: String,
        initial_config: StreamConfig,
        play_audio: bool,
        egui_ctx: Option<egui::Context>,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        Self::connect_ex(
            endpoint,
            password,
            None,
            String::new(),
            local_device_name(),
            initial_config,
            play_audio,
            egui_ctx,
            rt,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn connect_ex(
        endpoint: Endpoint,
        password: String,
        trust_token: Option<String>,
        client_id: String,
        client_name: String,
        initial_config: StreamConfig,
        play_audio: bool,
        egui_ctx: Option<egui::Context>,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        let cfg = initial_config.sanitized();
        let (tx, rx) = mpsc::channel::<ClientMessage>(128);
        let latest_frame = Arc::new(Mutex::new(None));
        let state = Arc::new(Mutex::new(ClientState::Connecting));
        let stats = Arc::new(Mutex::new(ClientStats::default()));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let audio_muted = Arc::new(AtomicBool::new(!cfg.audio_enabled));
        let player_slot = Arc::new(Mutex::new(None));
        let session_start = Instant::now();
        let started_at = format!("unix:{}", now_millis() / 1000);

        let lf_clone = Arc::clone(&latest_frame);
        let state_clone = Arc::clone(&state);
        let stats_clone = Arc::clone(&stats);
        let stop_clone = Arc::clone(&stop_flag);
        let muted_clone = Arc::clone(&audio_muted);
        let player_clone = Arc::clone(&player_slot);
        let ctx_clone = egui_ctx.clone();

        rt.spawn(async move {
            let res = run_client(
                endpoint,
                password,
                trust_token,
                client_id,
                client_name,
                cfg,
                play_audio,
                session_start,
                rx,
                lf_clone,
                state_clone.clone(),
                stats_clone,
                stop_clone,
                muted_clone,
                player_clone.clone(),
                ctx_clone.clone(),
            )
            .await;

            *player_clone.lock().unwrap() = None;

            let reason = match res {
                Ok(()) => None,
                Err(err) => Some(err.to_string()),
            };
            let mut st = state_clone.lock().unwrap();
            if !matches!(*st, ClientState::Disconnected(_)) {
                *st = ClientState::Disconnected(reason);
            }
            if let Some(ctx) = ctx_clone {
                ctx.request_repaint();
            }
        });

        Self {
            tx,
            latest_frame,
            state,
            stats,
            stop_flag,
            audio_muted,
            player_slot,
            started_at,
            session_start,
        }
    }

    pub fn send(&self, msg: ClientMessage) {
        let _ = self.tx.try_send(msg);
    }

    pub fn update_config(&self, cfg: StreamConfig) {
        self.set_audio_muted(!cfg.audio_enabled);
        self.send(ClientMessage::UpdateConfig(cfg.sanitized()));
    }

    pub fn set_audio_muted(&self, muted: bool) {
        self.audio_muted.store(muted, Ordering::SeqCst);
        if let Some(player) = &*self.player_slot.lock().unwrap() {
            player.set_muted(muted);
        }
    }

    pub fn set_privacy_screen(&self, enabled: bool) {
        self.send(ClientMessage::SetPrivacyScreen(enabled));
    }

    pub fn lock_remote_workstation(&self) {
        self.send(ClientMessage::LockRemoteWorkstation);
    }

    pub fn send_input(&self, ev: InputEvent) {
        self.send(ClientMessage::Input(ev));
    }

    pub fn disconnect(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.tx.try_send(ClientMessage::Disconnect);
        *self.player_slot.lock().unwrap() = None;
        let mut st = self.state.lock().unwrap();
        if !matches!(*st, ClientState::Disconnected(_)) {
            *st = ClientState::Disconnected(None);
        }
    }

    pub fn state(&self) -> ClientState {
        self.state.lock().unwrap().clone()
    }

    pub fn stats(&self) -> ClientStats {
        let mut st = self.stats.lock().unwrap().clone();
        st.duration_secs = self.session_start.elapsed().as_secs_f32();
        st
    }

    pub fn build_session_log_entry(&self, peer_addr: &str) -> SessionLogEntry {
        let st = self.stats();
        let dur = st.duration_secs.max(0.1);
        SessionLogEntry {
            started_at: self.started_at.clone(),
            ended_at: format!("unix:{}", now_millis() / 1000),
            duration_secs: dur,
            host_name: st.host_name,
            peer_addr: if !st.link_info.peer_addr.is_empty() {
                st.link_info.peer_addr
            } else {
                peer_addr.to_string()
            },
            link_mode: st.link_info.mode_label,
            avg_fps: (st.total_video_frames as f32) / dur,
            avg_loss_pct: st.avg_loss_pct,
            avg_rx_kbps: (st.total_rx_bytes as f32) / 1024.0 / dur,
            avg_tx_kbps: (st.total_tx_bytes as f32) / 1024.0 / dur,
            total_rx_bytes: st.total_rx_bytes,
            total_tx_bytes: st.total_tx_bytes,
            avg_rtt_ms: st.avg_rtt_ms,
        }
    }

    /// Returns the newest decoded frame if its sequence number is newer than `last_seen_seq`.
    pub fn latest_frame_if_newer(&self, last_seen_seq: u64) -> Option<DecodedFrame> {
        let guard = self.latest_frame.lock().unwrap();
        match &*guard {
            Some(frame) if frame.seq > last_seen_seq => Some(frame.clone()),
            _ => None,
        }
    }
}

impl Drop for ClientHandle {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[allow(clippy::too_many_arguments)]
async fn authenticate_session(
    endpoint: &Endpoint,
    secret: &str,
    auth_kind: AuthKind,
    client_id: &str,
    client_name: &str,
    initial_config: StreamConfig,
    stats: &Arc<Mutex<ClientStats>>,
) -> anyhow::Result<(
    crate::transport::SessionStream,
    Option<String>,
    u64,
    u64,
)> {
    let mut session = connect_endpoint(endpoint).await?;
    stats.lock().unwrap().link_info = session.link_info.clone();

    let (first_msg, rx0): (ServerMessage, usize) = tokio::time::timeout(
        Duration::from_secs(10),
        read_message_counted(&mut session.stream),
    )
    .await
    .map_err(|_| anyhow::anyhow!("等待被控端握手超时"))??;

    let mut rx_bytes = rx0 as u64;
    let mut tx_bytes = 0u64;

    match first_msg {
        ServerMessage::AuthChallenge {
            protocol_version,
            nonce,
            host_name,
            screen_width,
            screen_height,
        } => {
            if protocol_version != PROTOCOL_VERSION {
                anyhow::bail!("协议版本不兼容: 对端 v{protocol_version}, 本地 v{PROTOCOL_VERSION}");
            }
            {
                let mut s = stats.lock().unwrap();
                s.host_name = host_name;
                s.capture_width = screen_width;
                s.capture_height = screen_height;
            }
            let response = compute_auth_response(secret, &nonce);
            tx_bytes += write_message_counted(
                &mut session.stream,
                &ClientMessage::AuthResponse {
                    protocol_version: PROTOCOL_VERSION,
                    auth_kind,
                    client_id: client_id.to_string(),
                    client_name: client_name.to_string(),
                    response,
                    initial_config,
                },
            )
            .await? as u64;

            let (auth_res, rx1): (ServerMessage, usize) = tokio::time::timeout(
                Duration::from_secs(10),
                read_message_counted(&mut session.stream),
            )
            .await
            .map_err(|_| anyhow::anyhow!("等待密码验证结果超时"))??;
            rx_bytes += rx1 as u64;

            match auth_res {
                ServerMessage::AuthResult {
                    ok: true,
                    issued_trust_token,
                    ..
                } => Ok((session, issued_trust_token, rx_bytes, tx_bytes)),
                ServerMessage::AuthResult {
                    ok: false, reason, ..
                } => {
                    anyhow::bail!("{}", reason.unwrap_or_else(|| "鉴权被拒绝".into()));
                }
                other => {
                    anyhow::bail!("意外的鉴权响应: {other:?}");
                }
            }
        }
        ServerMessage::AuthResult {
            ok: false, reason, ..
        } => {
            anyhow::bail!("{}", reason.unwrap_or_else(|| "连接被拒绝".into()));
        }
        other => {
            anyhow::bail!("意外的初始消息: {other:?}");
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_client(
    endpoint: Endpoint,
    password: String,
    trust_token: Option<String>,
    client_id: String,
    client_name: String,
    initial_config: StreamConfig,
    play_audio: bool,
    session_start: Instant,
    mut cmd_rx: mpsc::Receiver<ClientMessage>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    state: Arc<Mutex<ClientState>>,
    stats: Arc<Mutex<ClientStats>>,
    stop_flag: Arc<AtomicBool>,
    audio_muted: Arc<AtomicBool>,
    player_slot: Arc<Mutex<Option<AudioPlayer>>>,
    egui_ctx: Option<egui::Context>,
) -> anyhow::Result<()> {
    let (session, issued_trust_token, hs_rx, hs_tx, used_tok) =
        if let Some(tok) = trust_token.as_deref().filter(|t| !t.is_empty() && !client_id.is_empty())
        {
            match authenticate_session(
                &endpoint,
                tok,
                AuthKind::TrustedToken {
                    client_id: client_id.clone(),
                },
                &client_id,
                &client_name,
                initial_config,
                &stats,
            )
            .await
            {
                Ok((s, issued, rx, tx)) => (s, issued, rx, tx, true),
                Err(err) => {
                    if !password.is_empty() {
                        log::warn!("Trusted token auth failed ({err}), falling back to password");
                        let (s, issued, rx, tx) = authenticate_session(
                            &endpoint,
                            &password,
                            AuthKind::Password,
                            &client_id,
                            &client_name,
                            initial_config,
                            &stats,
                        )
                        .await?;
                        (s, issued, rx, tx, false)
                    } else {
                        return Err(err);
                    }
                }
            }
        } else {
            let (s, issued, rx, tx) = authenticate_session(
                &endpoint,
                &password,
                AuthKind::Password,
                &client_id,
                &client_name,
                initial_config,
                &stats,
            )
            .await?;
            (s, issued, rx, tx, false)
        };

    let total_rx_bytes = Arc::new(AtomicU64::new(hs_rx));
    let total_tx_bytes = Arc::new(AtomicU64::new(hs_tx));

    {
        let mut s = stats.lock().unwrap();
        s.issued_trust_token = issued_trust_token;
        s.used_passwordless_token = used_tok;
        s.total_rx_bytes = hs_rx;
        s.total_tx_bytes = hs_tx;
    }

    if play_audio {
        *player_slot.lock().unwrap() =
            Some(AudioPlayer::start(audio_muted.load(Ordering::Relaxed)));
    }

    *state.lock().unwrap() = ClientState::Connected;
    if let Some(ctx) = &egui_ctx {
        ctx.request_repaint();
    }

    let pending_slot = Arc::new((Mutex::new(None::<PendingVideoFrame>), Condvar::new()));
    let dec_stop = Arc::clone(&stop_flag);
    let dec_slot = Arc::clone(&pending_slot);
    let dec_latest = Arc::clone(&latest_frame);
    let dec_stats = Arc::clone(&stats);
    let dec_rx_counter = Arc::clone(&total_rx_bytes);
    let dec_tx_counter = Arc::clone(&total_tx_bytes);
    let dec_ctx = egui_ctx.clone();
    let decoder_thread = std::thread::Builder::new()
        .name("client-jpeg-decode".into())
        .spawn(move || {
            run_decode_loop(
                dec_stop,
                dec_slot,
                dec_latest,
                dec_stats,
                dec_rx_counter,
                dec_tx_counter,
                session_start,
                dec_ctx,
            );
        })?;

    let pending_pings = Arc::new(Mutex::new(HashMap::<u64, Instant>::new()));
    let (mut reader, mut writer) = tokio::io::split(session.stream);
    let writer_stop = Arc::clone(&stop_flag);
    let writer_pings = Arc::clone(&pending_pings);
    let writer_tx_counter = Arc::clone(&total_tx_bytes);
    let writer_stats = Arc::clone(&stats);
    let writer_task = tokio::spawn(async move {
        let mut ping_interval = tokio::time::interval(Duration::from_secs(2));
        let mut ping_seq = 0u64;
        loop {
            tokio::select! {
                _ = ping_interval.tick() => {
                    if writer_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    ping_seq += 1;
                    let ts = now_millis();
                    writer_pings.lock().unwrap().insert(ping_seq, Instant::now());
                    match write_message_counted(&mut writer, &ClientMessage::Ping { seq: ping_seq, timestamp_ms: ts }).await {
                        Ok(n) => {
                            let total = writer_tx_counter.fetch_add(n as u64, Ordering::Relaxed) + (n as u64);
                            writer_stats.lock().unwrap().total_tx_bytes = total;
                        }
                        Err(_) => break,
                    }
                }
                maybe_msg = cmd_rx.recv() => {
                    match maybe_msg {
                        Some(msg) => {
                            let is_disconnect = matches!(msg, ClientMessage::Disconnect);
                            if let ClientMessage::Ping { seq, .. } = &msg {
                                writer_pings.lock().unwrap().insert(*seq, Instant::now());
                            }
                            match write_message_counted(&mut writer, &msg).await {
                                Ok(n) => {
                                    let total = writer_tx_counter.fetch_add(n as u64, Ordering::Relaxed) + (n as u64);
                                    writer_stats.lock().unwrap().total_tx_bytes = total;
                                    if is_disconnect {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    });

    let mut audio_win_start = Instant::now();
    let mut audio_bytes_win = 0usize;
    let mut ping_lost_count = 0u32;
    let mut ping_ack_count = 0u32;
    let mut rtt_sum_ms = 0u64;
    let mut rtt_samples = 0u64;

    while !stop_flag.load(Ordering::Relaxed) {
        match read_message_counted::<_, ServerMessage>(&mut reader).await {
            Ok((msg, wire_bytes)) => {
                let rx_total =
                    total_rx_bytes.fetch_add(wire_bytes as u64, Ordering::Relaxed) + (wire_bytes as u64);
                match msg {
                    ServerMessage::VideoFrame {
                        seq,
                        capture_width,
                        capture_height,
                        encoded_width,
                        encoded_height,
                        jpeg_data,
                    } => {
                        let (lock, cvar) = &*pending_slot;
                        let mut guard = lock.lock().unwrap();
                        *guard = Some(PendingVideoFrame {
                            seq,
                            capture_width,
                            capture_height,
                            encoded_width,
                            encoded_height,
                            jpeg_data,
                        });
                        cvar.notify_one();
                    }
                    ServerMessage::AudioFrame {
                        seq: _,
                        sample_rate,
                        channels,
                        pcm_i16_le,
                    } => {
                        let rms = pcm_rms_i16_le(&pcm_i16_le);
                        let byte_len = pcm_i16_le.len();
                        audio_bytes_win += byte_len;

                        if !audio_muted.load(Ordering::Relaxed) {
                            if let Some(player) = &*player_slot.lock().unwrap() {
                                player.push(AudioChunk {
                                    sample_rate,
                                    channels,
                                    pcm_i16_le,
                                });
                            }
                        }

                        let mut st = stats.lock().unwrap();
                        st.total_rx_bytes = rx_total;
                        st.audio_active = true;
                        st.audio_frames_received += 1;
                        if rms > st.audio_peak_rms {
                            st.audio_peak_rms = rms;
                        }
                        let elapsed = audio_win_start.elapsed();
                        if elapsed >= Duration::from_secs(1) {
                            let secs = elapsed.as_secs_f32().max(0.001);
                            st.audio_kbps = (audio_bytes_win as f32) / 1024.0 / secs;
                            audio_bytes_win = 0;
                            audio_win_start = Instant::now();
                        }
                    }
                    ServerMessage::Pong { seq, timestamp_ms } => {
                        let now = now_millis();
                        {
                            let mut map = pending_pings.lock().unwrap();
                            map.remove(&seq);
                            ping_ack_count += 1;
                            let before = map.len();
                            map.retain(|_, sent_at| sent_at.elapsed() <= Duration::from_secs(3));
                            ping_lost_count += (before - map.len()) as u32;
                        }
                        if now >= timestamp_ms {
                            let rtt = now - timestamp_ms;
                            rtt_sum_ms += rtt;
                            rtt_samples += 1;
                            let mut st = stats.lock().unwrap();
                            st.total_rx_bytes = rx_total;
                            st.rtt_ms = Some(rtt);
                            st.avg_rtt_ms = Some((rtt_sum_ms as f32) / (rtt_samples as f32));
                            let total_pings = ping_ack_count + ping_lost_count;
                            if ping_lost_count > 0 && total_pings > 0 {
                                let ping_loss =
                                    (ping_lost_count as f32) * 100.0 / (total_pings as f32);
                                st.loss_rate_pct = st.loss_rate_pct.max(ping_loss);
                            }
                            if let Some(ctx) = &egui_ctx {
                                ctx.request_repaint();
                            }
                        }
                    }
                    ServerMessage::PrivacyScreenState(active) => {
                        let mut st = stats.lock().unwrap();
                        st.total_rx_bytes = rx_total;
                        st.privacy_screen_active = active;
                        if let Some(ctx) = &egui_ctx {
                            ctx.request_repaint();
                        }
                    }
                    ServerMessage::Notice(note) => {
                        stats.lock().unwrap().total_rx_bytes = rx_total;
                        log::info!("Server notice: {note}");
                    }
                    _ => {
                        stats.lock().unwrap().total_rx_bytes = rx_total;
                    }
                }
            }
            Err(err) => {
                if !stop_flag.load(Ordering::Relaxed) {
                    stop_flag.store(true, Ordering::SeqCst);
                    pending_slot.1.notify_all();
                    writer_task.abort();
                    let _ = decoder_thread.join();
                    return Err(err);
                }
                break;
            }
        }
    }

    stop_flag.store(true, Ordering::SeqCst);
    pending_slot.1.notify_all();
    writer_task.abort();
    let _ = decoder_thread.join();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_decode_loop(
    stop: Arc<AtomicBool>,
    pending_slot: Arc<(Mutex<Option<PendingVideoFrame>>, Condvar)>,
    latest_frame: Arc<Mutex<Option<DecodedFrame>>>,
    stats: Arc<Mutex<ClientStats>>,
    total_rx_counter: Arc<AtomicU64>,
    total_tx_counter: Arc<AtomicU64>,
    session_start: Instant,
    egui_ctx: Option<egui::Context>,
) {
    let (lock, cvar) = &*pending_slot;
    let mut win_start = Instant::now();
    let mut frames_in_win = 0u32;
    let mut bytes_in_win = 0usize;
    let mut prev_win_last_seq = 0u64;
    let mut win_max_seq = 0u64;
    let mut prev_rx_total = 0u64;
    let mut prev_tx_total = 0u64;
    let mut total_decoded = 0u64;
    let mut total_dropped = 0u64;

    loop {
        let frame = {
            let mut guard = lock.lock().unwrap();
            while guard.is_none() && !stop.load(Ordering::Relaxed) {
                guard = cvar.wait(guard).unwrap();
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
            guard.take()
        };

        let Some(frame) = frame else {
            continue;
        };

        let payload_len = frame.jpeg_data.len();
        match decode_jpeg_to_rgba(&frame.jpeg_data) {
            Ok((dw, dh, rgba)) => {
                let image =
                    egui::ColorImage::from_rgba_unmultiplied([dw as usize, dh as usize], &rgba);
                *latest_frame.lock().unwrap() = Some(DecodedFrame {
                    seq: frame.seq,
                    capture_width: frame.capture_width,
                    capture_height: frame.capture_height,
                    image,
                });

                frames_in_win += 1;
                total_decoded += 1;
                bytes_in_win += payload_len;
                win_max_seq = win_max_seq.max(frame.seq);

                {
                    let mut st = stats.lock().unwrap();
                    st.capture_width = frame.capture_width;
                    st.capture_height = frame.capture_height;
                    st.encoded_width = frame.encoded_width;
                    st.encoded_height = frame.encoded_height;
                    st.total_video_frames = total_decoded;
                    let rx_now = total_rx_counter.load(Ordering::Relaxed);
                    let tx_now = total_tx_counter.load(Ordering::Relaxed);
                    st.total_rx_bytes = rx_now;
                    st.total_tx_bytes = tx_now;
                    let elapsed = win_start.elapsed();
                    if elapsed >= Duration::from_secs(1) {
                        let secs = elapsed.as_secs_f32().max(0.001);
                        let total_secs = session_start.elapsed().as_secs_f32().max(0.1);
                        st.fps = (frames_in_win as f32) / secs;
                        st.avg_fps = (total_decoded as f32) / total_secs;
                        st.kbps = (bytes_in_win as f32) / 1024.0 / secs;
                        st.rx_kbps = ((rx_now.saturating_sub(prev_rx_total)) as f32) / 1024.0 / secs;
                        st.tx_kbps = ((tx_now.saturating_sub(prev_tx_total)) as f32) / 1024.0 / secs;
                        prev_rx_total = rx_now;
                        prev_tx_total = tx_now;

                        let expected_delta = win_max_seq.saturating_sub(prev_win_last_seq);
                        if expected_delta > 0 {
                            let dropped = expected_delta.saturating_sub(frames_in_win as u64);
                            total_dropped += dropped;
                            st.total_dropped_frames = total_dropped;
                            st.loss_rate_pct =
                                ((dropped as f32) * 100.0 / (expected_delta as f32)).clamp(0.0, 100.0);
                        }
                        let total_expected = total_decoded + total_dropped;
                        if total_expected > 0 {
                            st.avg_loss_pct =
                                ((total_dropped as f32) * 100.0 / (total_expected as f32))
                                    .clamp(0.0, 100.0);
                        }
                        prev_win_last_seq = win_max_seq;
                        frames_in_win = 0;
                        bytes_in_win = 0;
                        win_start = Instant::now();
                    }
                }

                if let Some(ctx) = &egui_ctx {
                    ctx.request_repaint();
                }
            }
            Err(err) => {
                log::warn!("Client JPEG decode failed: {err}");
            }
        }
    }
}

fn local_device_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-Client".to_string())
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
