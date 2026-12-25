use crate::audio::adpcm::decode_adpcm_to_stereo_i16;
use crate::audio::playback::AudioPlayer;
use crate::audio::{pcm_rms_i16_le, AudioChunk};
use crate::auth::compute_auth_response;
use crate::clipboard::{split_clipboard_chunks, ClipboardReassembler, ClipboardSyncState};
use crate::codec::{composite_patch, decode_jpeg_to_rgba, H264Decoder};
use crate::diagnostics;
use crate::protocol::{
    decode_video_frame_payload, norm_to_u16, read_framed_packet, write_framed_packet, AuthKind,
    ClientMessage, ControlCmd, FrameReassembler, InputEvent, MouseRelEntry, StreamConfig,
    UdpPacket, UdpPayload, ACK_CHANNEL_CONTROL, ACK_CHANNEL_INPUT, AUDIO_CODEC_ADPCM,
    FRAME_KIND_DIRTY_RECT, FRAME_KIND_H264_IDR, FRAME_KIND_H264_INTER, FRAME_KIND_KEYFRAME,
    PROTOCOL_VERSION, UDP_FLAG_SUPPORT_H264,
};
use crate::session_log::SessionLogEntry;
use crate::transport::udp::configure_udp_socket_buffers;
use crate::transport::{classify_link_type_with_proto, Endpoint, LinkInfo};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, Notify};

#[derive(Clone)]
pub struct DecodedFrame {
    pub seq: u64,
    pub capture_width: u32,
    pub capture_height: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl DecodedFrame {
    pub fn to_egui_color_image(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgba_unmultiplied(
            [self.width as usize, self.height as usize],
            &self.rgba,
        )
    }

    pub fn copy_to_bgra(&self, out: &mut [u8]) {
        for (src, dst) in self.rgba.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
    }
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
    pub effective_quality: u8,
    pub fec_group_size: u8,
    pub fec_recovered_shards: u64,
    pub dirty_rect_frames: u64,
    pub protocol_label: String,
    pub codec_mode: String,
    pub flicker_event_count: u64,
    pub black_frame_skipped_count: u64,
    pub keyframe_request_count: u64,
    pub keyframe_storm_count: u64,
    pub abandoned_frames: u64,
    pub decode_p95_ms: f32,
    pub render_max_gap_ms: u32,
    pub nack_sent_count: u64,
    pub freeze_hold_count: u64,
    pub clipboard_sync_count: u64,
}

struct PendingVideoFrame {
    seq: u64,
    frame_kind: u8,
    effective_quality: u8,
    capture_width: u32,
    capture_height: u32,
    encoded_width: u32,
    encoded_height: u32,
    rect_x: u16,
    rect_y: u16,
    jpeg_data: Vec<u8>,
}

#[derive(Default)]
struct MouseFastQueue {
    pending_abs: Option<(u16, u16)>,
    pending_rel_dx: i32,
    pending_rel_dy: i32,
    recent_rel: VecDeque<MouseRelEntry>,
    abs_seq: u32,
    rel_seq: u32,
}

pub struct ClientHandle {
    tx: mpsc::Sender<ClientMessage>,
    mouse_fast: Arc<Mutex<MouseFastQueue>>,
    mouse_notify: Arc<Notify>,
    latest_frame: Arc<Mutex<Option<Arc<DecodedFrame>>>>,
    state: Arc<Mutex<ClientState>>,
    stats: Arc<Mutex<ClientStats>>,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    audio_muted: Arc<AtomicBool>,
    clipboard_sync_enabled: Arc<AtomicBool>,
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
        Self::connect_with_simulation(
            endpoint,
            password,
            trust_token,
            client_id,
            client_name,
            initial_config,
            play_audio,
            0,
            egui_ctx,
            rt,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn connect_with_simulation(
        endpoint: Endpoint,
        password: String,
        trust_token: Option<String>,
        client_id: String,
        client_name: String,
        initial_config: StreamConfig,
        play_audio: bool,
        simulated_drop_pct: u8,
        egui_ctx: Option<egui::Context>,
        rt: &tokio::runtime::Handle,
    ) -> Self {
        let cfg = initial_config.sanitized();
        let is_tcp = matches!(endpoint, Endpoint::DirectTcp { .. });
        let (tx, rx) = mpsc::channel::<ClientMessage>(256);
        let mouse_fast = Arc::new(Mutex::new(MouseFastQueue::default()));
        let mouse_notify = Arc::new(Notify::new());
        let latest_frame = Arc::new(Mutex::new(None));
        let state = Arc::new(Mutex::new(ClientState::Connecting));
        let stats = Arc::new(Mutex::new(ClientStats {
            protocol_label: if is_tcp { "TCP v4" } else { "UDP v4" }.to_string(),
            effective_quality: cfg.jpeg_quality,
            ..Default::default()
        }));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_notify = Arc::new(Notify::new());
        let audio_muted = Arc::new(AtomicBool::new(!cfg.audio_enabled));
        let clipboard_sync_enabled = Arc::new(AtomicBool::new(true));
        let player_slot = Arc::new(Mutex::new(None));
        let session_start = Instant::now();
        let started_at = format!("unix:{}", now_millis() / 1000);

        let mf_clone = Arc::clone(&mouse_fast);
        let mn_clone = Arc::clone(&mouse_notify);
        let lf_clone = Arc::clone(&latest_frame);
        let state_clone = Arc::clone(&state);
        let stats_clone = Arc::clone(&stats);
        let stop_clone = Arc::clone(&stop_flag);
        let stop_notify_clone = Arc::clone(&stop_notify);
        let muted_clone = Arc::clone(&audio_muted);
        let clip_en_clone = Arc::clone(&clipboard_sync_enabled);
        let player_clone = Arc::clone(&player_slot);
        let ctx_clone = egui_ctx.clone();

        rt.spawn(async move {
            let res = if is_tcp {
                run_tcp_client(
                    endpoint,
                    password,
                    trust_token,
                    client_id,
                    client_name,
                    cfg,
                    play_audio,
                    session_start,
                    rx,
                    mf_clone,
                    mn_clone,
                    lf_clone,
                    state_clone.clone(),
                    stats_clone,
                    stop_clone,
                    stop_notify_clone,
                    muted_clone,
                    clip_en_clone,
                    player_clone.clone(),
                    ctx_clone.clone(),
                )
                .await
            } else {
                run_udp_client(
                    endpoint,
                    password,
                    trust_token,
                    client_id,
                    client_name,
                    cfg,
                    play_audio,
                    simulated_drop_pct,
                    session_start,
                    rx,
                    mf_clone,
                    mn_clone,
                    lf_clone,
                    state_clone.clone(),
                    stats_clone,
                    stop_clone,
                    stop_notify_clone,
                    muted_clone,
                    clip_en_clone,
                    player_clone.clone(),
                    ctx_clone.clone(),
                )
                .await
            };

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
            mouse_fast,
            mouse_notify,
            latest_frame,
            state,
            stats,
            stop_flag,
            stop_notify,
            audio_muted,
            clipboard_sync_enabled,
            player_slot,
            started_at,
            session_start,
        }
    }

    pub fn send(&self, msg: ClientMessage) {
        if let ClientMessage::Input(ref ev) = msg {
            match ev {
                InputEvent::MouseMove { x, y } => {
                    let mut q = self.mouse_fast.lock().unwrap();
                    q.pending_abs = Some((norm_to_u16(*x), norm_to_u16(*y)));
                    drop(q);
                    self.mouse_notify.notify_one();
                    return;
                }
                InputEvent::MouseMoveRel { dx, dy } => {
                    if *dx != 0 || *dy != 0 {
                        let mut q = self.mouse_fast.lock().unwrap();
                        q.pending_rel_dx = q.pending_rel_dx.saturating_add(*dx);
                        q.pending_rel_dy = q.pending_rel_dy.saturating_add(*dy);
                        drop(q);
                        self.mouse_notify.notify_one();
                    }
                    return;
                }
                _ => {}
            }
        }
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

    pub fn set_clipboard_sync_enabled(&self, enabled: bool) {
        self.clipboard_sync_enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn send_clipboard_text(&self, text: String) {
        self.send(ClientMessage::ClipboardText(text));
    }

    pub fn set_privacy_screen(&self, enabled: bool) {
        self.send(ClientMessage::SetPrivacyScreen(enabled));
    }

    pub fn lock_remote_workstation(&self) {
        self.send(ClientMessage::LockRemoteWorkstation);
    }

    pub fn request_keyframe(&self) {
        self.send(ClientMessage::RequestKeyframe);
    }

    pub fn send_input(&self, ev: InputEvent) {
        self.send(ClientMessage::Input(ev));
    }

    pub fn disconnect(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.tx.try_send(ClientMessage::Disconnect);
        self.stop_notify.notify_waiters();
        self.mouse_notify.notify_one();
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
            codec_mode: st.codec_mode,
            flicker_event_count: st.flicker_event_count,
            black_frame_skipped_count: st.black_frame_skipped_count,
            dxgi_recreate_count: 0,
            gdi_fallback_count: 0,
            keyframe_request_count: st.keyframe_request_count,
            keyframe_storm_count: st.keyframe_storm_count,
            fec_recovered_shards: st.fec_recovered_shards,
            abandoned_frames: st.abandoned_frames,
            decode_p95_ms: st.decode_p95_ms,
            render_max_gap_ms: st.render_max_gap_ms,
            input_reorder_count: 0,
        }
    }

    pub fn latest_frame_if_newer(&self, last_seen_seq: u64) -> Option<Arc<DecodedFrame>> {
        let guard = self.latest_frame.lock().unwrap();
        match &*guard {
            Some(frame) if frame.seq > last_seen_seq => Some(Arc::clone(frame)),
            _ => None,
        }
    }
}

impl Drop for ClientHandle {
    fn drop(&mut self) {
        self.disconnect();
    }
}

struct HandshakeOk {
    socket: Arc<UdpSocket>,
    session_id: u32,
    issued_trust_token: Option<String>,
    rx_bytes: u64,
    tx_bytes: u64,
}

#[allow(clippy::too_many_arguments)]
async fn authenticate_udp(
    endpoint: &Endpoint,
    secret: &str,
    auth_kind: AuthKind,
    client_id: &str,
    client_name: &str,
    initial_config: StreamConfig,
    stats: &Arc<Mutex<ClientStats>>,
) -> anyhow::Result<HandshakeOk> {
    let raw_addr = match endpoint {
        Endpoint::DirectUdp { addr } => addr.trim(),
        _ => anyhow::bail!("UDP 握手需要 DirectUdp endpoint"),
    };
    if raw_addr.is_empty() {
        anyhow::bail!("目标地址不能为空");
    }

    let peer: SocketAddr = tokio::net::lookup_host(raw_addr)
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("无法解析目标地址: {raw_addr}"))?;

    let bind_addr = if peer.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
    let socket = Arc::new(UdpSocket::bind(bind_addr).await?);
    configure_udp_socket_buffers(&socket, 2 * 1024 * 1024);
    socket.connect(peer).await?;

    let local_desc = socket.local_addr().map(|a| a.to_string()).unwrap_or_default();
    let peer_desc = peer.to_string();
    stats.lock().unwrap().link_info = LinkInfo {
        mode_label: classify_link_type_with_proto(&peer_desc, false, "UDP"),
        local_addr: local_desc,
        peer_addr: peer_desc,
    };

    let mut rx_bytes = 0u64;
    let mut tx_bytes = 0u64;
    let mut client_nonce = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut client_nonce);

    let hello = UdpPacket {
        flags: 0,
        session_id: 0,
        seq: 1,
        payload: UdpPayload::AuthHello {
            proto_ver: PROTOCOL_VERSION,
            probe_only: false,
            client_nonce,
        },
    }
    .encode()?;

    let mut buf = [0u8; 2048];
    let hs_deadline = Instant::now() + Duration::from_secs(6);
    let mut saw_conn_reset = false;
    let (session_id, challenge_nonce) = loop {
        if Instant::now() >= hs_deadline {
            if saw_conn_reset {
                anyhow::bail!("目标 UDP 端口无响应（请确认被控端已运行并放行 UDP 33990 端口）");
            }
            anyhow::bail!("UDP 握手超时，被控端无响应");
        }
        if let Err(err) = socket.send(&hello).await {
            if err.kind() == std::io::ErrorKind::ConnectionReset {
                saw_conn_reset = true;
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            return Err(err.into());
        }
        tx_bytes += hello.len() as u64;

        match tokio::time::timeout(Duration::from_millis(350), socket.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                rx_bytes += n as u64;
                if let Ok(pkt) = UdpPacket::decode(&buf[..n]) {
                    match pkt.payload {
                        UdpPayload::AuthChallenge {
                            proto_ver,
                            probe_only: false,
                            nonce,
                            screen_w,
                            screen_h,
                            host_name,
                        } => {
                            if proto_ver != PROTOCOL_VERSION {
                                anyhow::bail!("协议版本不兼容: 对端 v{proto_ver}, 本地 v{PROTOCOL_VERSION}");
                            }
                            let mut st = stats.lock().unwrap();
                            st.host_name = host_name;
                            st.capture_width = screen_w;
                            st.capture_height = screen_h;
                            break (pkt.session_id, nonce);
                        }
                        UdpPayload::AuthResult { ok: false, reason, .. } => {
                            anyhow::bail!("{}", reason.unwrap_or_else(|| "连接被拒绝".into()));
                        }
                        _ => {}
                    }
                }
            }
            Ok(Err(err)) => {
                if err.kind() == std::io::ErrorKind::ConnectionReset {
                    saw_conn_reset = true;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
                anyhow::bail!("UDP 网络错误: {err}");
            }
            Err(_) => continue,
        }
    };

    let response = compute_auth_response(secret, &challenge_nonce);
    let auth_resp = UdpPacket {
        flags: UDP_FLAG_SUPPORT_H264,
        session_id,
        seq: 2,
        payload: UdpPayload::AuthResponse {
            proto_ver: PROTOCOL_VERSION,
            auth_kind,
            initial_config,
            response,
            client_id: client_id.to_string(),
            client_name: client_name.to_string(),
        },
    }
    .encode()?;

    let res_deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if Instant::now() >= res_deadline {
            anyhow::bail!("等待鉴权结果超时");
        }
        socket.send(&auth_resp).await?;
        tx_bytes += auth_resp.len() as u64;

        match tokio::time::timeout(Duration::from_millis(350), socket.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                rx_bytes += n as u64;
                if let Ok(pkt) = UdpPacket::decode(&buf[..n]) {
                    if let UdpPayload::AuthResult {
                        ok,
                        reason,
                        issued_trust_token,
                    } = pkt.payload
                    {
                        if ok {
                            return Ok(HandshakeOk {
                                socket,
                                session_id,
                                issued_trust_token,
                                rx_bytes,
                                tx_bytes,
                            });
                        } else {
                            anyhow::bail!("{}", reason.unwrap_or_else(|| "鉴权被拒绝".into()));
                        }
                    }
                }
            }
            Ok(Err(err)) => {
                if err.kind() == std::io::ErrorKind::ConnectionReset {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    continue;
                }
                anyhow::bail!("UDP 网络错误: {err}");
            }
            Err(_) => continue,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_tcp_client(
    endpoint: Endpoint,
    password: String,
    trust_token: Option<String>,
    client_id: String,
    client_name: String,
    initial_config: StreamConfig,
    play_audio: bool,
    session_start: Instant,
    mut cmd_rx: mpsc::Receiver<ClientMessage>,
    mouse_fast: Arc<Mutex<MouseFastQueue>>,
    mouse_notify: Arc<Notify>,
    latest_frame: Arc<Mutex<Option<Arc<DecodedFrame>>>>,
    state: Arc<Mutex<ClientState>>,
    stats: Arc<Mutex<ClientStats>>,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    audio_muted: Arc<AtomicBool>,
    clipboard_sync_enabled: Arc<AtomicBool>,
    player_slot: Arc<Mutex<Option<AudioPlayer>>>,
    egui_ctx: Option<egui::Context>,
) -> anyhow::Result<()> {
    let raw_addr = match endpoint {
        Endpoint::DirectTcp { addr } => addr.trim().to_string(),
        _ => anyhow::bail!("TCP 客户端需要 DirectTcp endpoint"),
    };
    let stream = tokio::time::timeout(Duration::from_secs(6), TcpStream::connect(&raw_addr)).await??;
    let _ = stream.set_nodelay(true);
    let local_desc = stream.local_addr().map(|a| a.to_string()).unwrap_or_default();
    let peer_desc = stream.peer_addr().map(|a| a.to_string()).unwrap_or_else(|_| raw_addr.clone());
    stats.lock().unwrap().link_info = LinkInfo {
        mode_label: classify_link_type_with_proto(&peer_desc, false, "TCP"),
        local_addr: local_desc,
        peer_addr: peer_desc,
    };

    let (mut reader, mut writer) = stream.into_split();

    // Handshake
    let mut client_nonce = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut client_nonce);
    let hello = UdpPacket {
        flags: 0,
        session_id: 0,
        seq: 1,
        payload: UdpPayload::AuthHello {
            proto_ver: PROTOCOL_VERSION,
            probe_only: false,
            client_nonce,
        },
    };
    write_framed_packet(&mut writer, &hello).await?;

    let challenge = tokio::time::timeout(Duration::from_secs(5), read_framed_packet(&mut reader)).await??;
    let (session_id, nonce) = match challenge.payload {
        UdpPayload::AuthChallenge {
            proto_ver,
            probe_only: false,
            nonce,
            screen_w,
            screen_h,
            host_name,
        } => {
            if proto_ver != PROTOCOL_VERSION {
                anyhow::bail!("协议版本不兼容: 对端 v{proto_ver}, 本地 v{PROTOCOL_VERSION}");
            }
            let mut st = stats.lock().unwrap();
            st.host_name = host_name;
            st.capture_width = screen_w;
            st.capture_height = screen_h;
            (challenge.session_id, nonce)
        }
        UdpPayload::AuthResult { ok: false, reason, .. } => {
            anyhow::bail!("{}", reason.unwrap_or_else(|| "连接被拒绝".into()));
        }
        _ => anyhow::bail!("TCP 握手收到无效响应"),
    };

    let use_tok = trust_token
        .as_deref()
        .filter(|t| !t.is_empty() && !client_id.is_empty());
    let (secret, auth_kind, used_tok) = if let Some(tok) = use_tok {
        (tok, AuthKind::TrustedToken { client_id: client_id.clone() }, true)
    } else {
        (password.as_str(), AuthKind::Password, false)
    };
    let response = compute_auth_response(secret, &nonce);
    let auth_resp = UdpPacket {
        flags: UDP_FLAG_SUPPORT_H264,
        session_id,
        seq: 2,
        payload: UdpPayload::AuthResponse {
            proto_ver: PROTOCOL_VERSION,
            auth_kind,
            initial_config,
            response,
            client_id: client_id.clone(),
            client_name: client_name.clone(),
        },
    };
    write_framed_packet(&mut writer, &auth_resp).await?;

    let result = tokio::time::timeout(Duration::from_secs(6), read_framed_packet(&mut reader)).await??;
    let issued_trust_token = match result.payload {
        UdpPayload::AuthResult {
            ok: true,
            issued_trust_token,
            ..
        } => issued_trust_token,
        UdpPayload::AuthResult { ok: false, reason, .. } => {
            anyhow::bail!("{}", reason.unwrap_or_else(|| "鉴权被拒绝".into()));
        }
        _ => anyhow::bail!("TCP 鉴权收到无效响应"),
    };

    let total_rx_bytes = Arc::new(AtomicU64::new(0));
    let total_tx_bytes = Arc::new(AtomicU64::new(0));
    {
        let mut s = stats.lock().unwrap();
        s.issued_trust_token = issued_trust_token;
        s.used_passwordless_token = used_tok;
        s.protocol_label = "TCP v4".to_string();
    }

    if play_audio {
        *player_slot.lock().unwrap() = Some(AudioPlayer::start(audio_muted.load(Ordering::Relaxed)));
    }
    *state.lock().unwrap() = ClientState::Connected;
    if let Some(ctx) = &egui_ctx {
        ctx.request_repaint();
    }

    let pending_queue = Arc::new((Mutex::new(VecDeque::<PendingVideoFrame>::with_capacity(8)), Condvar::new()));
    let need_keyframe_flag = Arc::new(AtomicBool::new(false));
    let feedback_notify = Arc::new(Notify::new());
    let dec_fps_atomic = Arc::new(AtomicU8::new(0));
    let decoder_thread = std::thread::Builder::new()
        .name("client-tcp-decode".into())
        .spawn({
            let stop = Arc::clone(&stop_flag);
            let q = Arc::clone(&pending_queue);
            let lf = Arc::clone(&latest_frame);
            let st = Arc::clone(&stats);
            let rx_c = Arc::clone(&total_rx_bytes);
            let tx_c = Arc::clone(&total_tx_bytes);
            let fps_a = Arc::clone(&dec_fps_atomic);
            let nkf = Arc::clone(&need_keyframe_flag);
            let fbn = Arc::clone(&feedback_notify);
            let ctx = egui_ctx.clone();
            move || run_decode_loop(stop, q, lf, st, rx_c, tx_c, fps_a, nkf, fbn, session_start, ctx)
        })?;

    let clip_sync = Arc::new(Mutex::new(ClipboardSyncState::new()));
    let latest_rtt_ms = Arc::new(AtomicU32::new(0));
    let w_stop = Arc::clone(&stop_flag);
    let w_tx_c = Arc::clone(&total_tx_bytes);
    let w_rx_c = Arc::clone(&total_rx_bytes);
    let w_stats = Arc::clone(&stats);
    let w_rtt = Arc::clone(&latest_rtt_ms);
    let w_need_kf = Arc::clone(&need_keyframe_flag);
    let w_fb_notify = Arc::clone(&feedback_notify);
    let w_fps = Arc::clone(&dec_fps_atomic);
    let w_clip = Arc::clone(&clip_sync);
    let w_clip_en = Arc::clone(&clipboard_sync_enabled);

    let writer_task = tokio::spawn(async move {
        let mut ping_iv = tokio::time::interval(Duration::from_secs(1));
        let mut fb_iv = tokio::time::interval(Duration::from_millis(250));
        let mut clip_iv = tokio::time::interval(Duration::from_millis(350));
        let mut seq_in = 0u32;
        let mut seq_ctrl = 0u32;
        let mut ping_seq = 0u32;
        let mut fb_seq = 0u32;
        let mut prev_fb_rx = 0u64;
        let mut prev_fb_t = Instant::now();

        async fn tcp_send_pkt(
            writer: &mut tokio::net::tcp::OwnedWriteHalf,
            pkt: UdpPacket,
            tx_c: &Arc<AtomicU64>,
            st_c: &Arc<Mutex<ClientStats>>,
        ) -> bool {
            if let Ok(wire) = pkt.encode() {
                let len = (wire.len() as u32).to_le_bytes();
                use tokio::io::AsyncWriteExt;
                if writer.write_all(&len).await.is_ok() && writer.write_all(&wire).await.is_ok() {
                    let tot = tx_c.fetch_add((4 + wire.len()) as u64, Ordering::Relaxed) + (4 + wire.len()) as u64;
                    st_c.lock().unwrap().total_tx_bytes = tot;
                    return true;
                }
                return false;
            }
            true
        }

        loop {
            tokio::select! {
                biased;
                _ = mouse_notify.notified() => {
                    if w_stop.load(Ordering::Relaxed) { break; }
                    let (abs_opt, rel_opt) = {
                        let mut q = mouse_fast.lock().unwrap();
                        let abs = q.pending_abs.take().map(|(nx, ny)| {
                            q.abs_seq = q.abs_seq.wrapping_add(1).max(1);
                            UdpPacket { flags: 0, session_id, seq: q.abs_seq, payload: UdpPayload::MouseAbs { nx, ny } }
                        });
                        let rel = if q.pending_rel_dx != 0 || q.pending_rel_dy != 0 {
                            let dx = q.pending_rel_dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                            let dy = q.pending_rel_dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                            q.pending_rel_dx -= dx as i32;
                            q.pending_rel_dy -= dy as i32;
                            q.rel_seq = q.rel_seq.wrapping_add(1).max(1);
                            Some(UdpPacket { flags: 0, session_id, seq: q.rel_seq, payload: UdpPayload::MouseRel { deltas: vec![MouseRelEntry { move_seq: q.rel_seq, dx, dy }] } })
                        } else { None };
                        (abs, rel)
                    };
                    if let Some(p) = abs_opt { if !tcp_send_pkt(&mut writer, p, &w_tx_c, &w_stats).await { break; } }
                    if let Some(p) = rel_opt { if !tcp_send_pkt(&mut writer, p, &w_tx_c, &w_stats).await { break; } }
                }
                maybe_msg = cmd_rx.recv() => {
                    let Some(msg) = maybe_msg else { break; };
                    match msg {
                        ClientMessage::Input(ev) => {
                            seq_in = seq_in.wrapping_add(1).max(1);
                            if !tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: seq_in, payload: UdpPayload::InputReliable { event: ev } }, &w_tx_c, &w_stats).await { break; }
                        }
                        ClientMessage::UpdateConfig(cfg) => {
                            seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                            if !tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: seq_ctrl, payload: UdpPayload::Control(ControlCmd::UpdateConfig(cfg.sanitized())) }, &w_tx_c, &w_stats).await { break; }
                        }
                        ClientMessage::SetPrivacyScreen(en) => {
                            seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                            if !tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: seq_ctrl, payload: UdpPayload::Control(ControlCmd::SetPrivacyScreen(en)) }, &w_tx_c, &w_stats).await { break; }
                        }
                        ClientMessage::LockRemoteWorkstation => {
                            seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                            if !tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: seq_ctrl, payload: UdpPayload::Control(ControlCmd::LockRemoteWorkstation) }, &w_tx_c, &w_stats).await { break; }
                        }
                        ClientMessage::RequestKeyframe => {
                            seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                            if !tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: seq_ctrl, payload: UdpPayload::Control(ControlCmd::RequestKeyframe) }, &w_tx_c, &w_stats).await { break; }
                        }
                        ClientMessage::ClipboardText(text) => {
                            let tid = {
                                let mut cs = w_clip.lock().unwrap();
                                cs.mark_sent(&text);
                                cs.next_transfer_id()
                            };
                            for (idx, total, data) in split_clipboard_chunks(&text) {
                                seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                                let p = UdpPacket {
                                    flags: 0,
                                    session_id,
                                    seq: seq_ctrl,
                                    payload: UdpPayload::Control(ControlCmd::ClipboardChunk { transfer_id: tid, chunk_idx: idx, total_chunks: total, data }),
                                };
                                if !tcp_send_pkt(&mut writer, p, &w_tx_c, &w_stats).await { break; }
                            }
                            w_stats.lock().unwrap().clipboard_sync_count += 1;
                        }
                        ClientMessage::Ping { seq, timestamp_ms } => {
                            if !tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: (seq as u32).max(1), payload: UdpPayload::Ping { timestamp_ms } }, &w_tx_c, &w_stats).await { break; }
                        }
                        ClientMessage::Disconnect => {
                            seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                            let _ = tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: seq_ctrl, payload: UdpPayload::Control(ControlCmd::Disconnect) }, &w_tx_c, &w_stats).await;
                            break;
                        }
                    }
                }
                _ = clip_iv.tick() => {
                    if !w_clip_en.load(Ordering::Relaxed) { continue; }
                    let maybe = {
                        let mut cs = w_clip.lock().unwrap();
                        cs.poll_local_change().map(|t| (t, cs.next_transfer_id()))
                    };
                    if let Some((text, tid)) = maybe {
                        for (idx, total, data) in split_clipboard_chunks(&text) {
                            seq_ctrl = seq_ctrl.wrapping_add(1).max(1);
                            let p = UdpPacket {
                                flags: 0,
                                session_id,
                                seq: seq_ctrl,
                                payload: UdpPayload::Control(ControlCmd::ClipboardChunk { transfer_id: tid, chunk_idx: idx, total_chunks: total, data }),
                            };
                            if !tcp_send_pkt(&mut writer, p, &w_tx_c, &w_stats).await { break; }
                        }
                        w_stats.lock().unwrap().clipboard_sync_count += 1;
                    }
                }
                _ = w_fb_notify.notified() => {
                    fb_seq = fb_seq.wrapping_add(1).max(1);
                    let need_kf = w_need_kf.swap(false, Ordering::AcqRel);
                    let _ = tcp_send_pkt(&mut writer, UdpPacket {
                        flags: 0,
                        session_id,
                        seq: fb_seq,
                        payload: UdpPayload::Feedback {
                            rtt_ms: w_rtt.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
                            loss_permille: 0,
                            jitter_ms: 0,
                            recv_kbps: 0,
                            decoded_fps: w_fps.load(Ordering::Relaxed),
                            need_keyframe: need_kf,
                        },
                    }, &w_tx_c, &w_stats).await;
                }
                _ = fb_iv.tick() => {
                    fb_seq = fb_seq.wrapping_add(1).max(1);
                    let now_rx = w_rx_c.load(Ordering::Relaxed);
                    let secs = prev_fb_t.elapsed().as_secs_f32().max(0.01);
                    let recv_kbps = (((now_rx.saturating_sub(prev_fb_rx)) as f32) / 1024.0 / secs).min(u16::MAX as f32) as u16;
                    prev_fb_rx = now_rx;
                    prev_fb_t = Instant::now();
                    let need_kf = w_need_kf.swap(false, Ordering::AcqRel);
                    let _ = tcp_send_pkt(&mut writer, UdpPacket {
                        flags: 0,
                        session_id,
                        seq: fb_seq,
                        payload: UdpPayload::Feedback {
                            rtt_ms: w_rtt.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
                            loss_permille: 0,
                            jitter_ms: 0,
                            recv_kbps,
                            decoded_fps: w_fps.load(Ordering::Relaxed),
                            need_keyframe: need_kf,
                        },
                    }, &w_tx_c, &w_stats).await;
                }
                _ = ping_iv.tick() => {
                    ping_seq = ping_seq.wrapping_add(1).max(1);
                    let _ = tcp_send_pkt(&mut writer, UdpPacket { flags: 0, session_id, seq: ping_seq, payload: UdpPayload::Ping { timestamp_ms: now_millis() } }, &w_tx_c, &w_stats).await;
                }
            }
        }
    });

    let mut reassembler = FrameReassembler::new();
    let mut clip_reasm = ClipboardReassembler::new();
    let mut audio_win_start = Instant::now();
    let mut audio_bytes_win = 0usize;
    let mut rtt_sum_ms = 0u64;
    let mut rtt_samples = 0u64;

    while !stop_flag.load(Ordering::Relaxed) {
        let pkt_res = tokio::select! {
            _ = stop_notify.notified() => break,
            r = tokio::time::timeout(Duration::from_secs(12), read_framed_packet(&mut reader)) => r,
        };
        let pkt = match pkt_res {
            Ok(Ok(p)) => p,
            Ok(Err(err)) => {
                if !stop_flag.load(Ordering::Relaxed) {
                    stop_flag.store(true, Ordering::SeqCst);
                    pending_queue.1.notify_all();
                    writer_task.abort();
                    let _ = decoder_thread.join();
                    return Err(err);
                }
                break;
            }
            Err(_) => {
                stop_flag.store(true, Ordering::SeqCst);
                pending_queue.1.notify_all();
                writer_task.abort();
                let _ = decoder_thread.join();
                anyhow::bail!("TCP 连接已超时（远端无响应）");
            }
        };

        let approx_bytes = match &pkt.payload {
            UdpPayload::VideoShard { data, .. } => data.len() + 22,
            UdpPayload::AudioPacket { payload, .. } => payload.len() + 22,
            _ => 32,
        };
        let rx_total = total_rx_bytes.fetch_add(approx_bytes as u64, Ordering::Relaxed) + approx_bytes as u64;

        match pkt.payload {
            UdpPayload::VideoShard { shard_idx, data_shards, parity_shards, fec_group_size, data } => {
                let (completed, _) = reassembler.push_shard(pkt.seq, shard_idx, data_shards, parity_shards, fec_group_size, data);
                if let Some((frame_seq, full_bytes)) = completed {
                    if let Ok(vp) = decode_video_frame_payload(&full_bytes) {
                        let is_key = vp.frame_kind == FRAME_KIND_KEYFRAME || vp.frame_kind == FRAME_KIND_H264_IDR;
                        let is_h264 = vp.frame_kind == FRAME_KIND_H264_IDR || vp.frame_kind == FRAME_KIND_H264_INTER;
                        {
                            let mut st = stats.lock().unwrap();
                            st.effective_quality = vp.effective_quality;
                            st.codec_mode = if is_h264 { "H264" } else { "JPEG" }.to_string();
                            st.loss_rate_pct = 0.0;
                            st.avg_loss_pct = 0.0;
                        }
                        let item = PendingVideoFrame {
                            seq: frame_seq as u64,
                            frame_kind: vp.frame_kind,
                            effective_quality: vp.effective_quality,
                            capture_width: vp.capture_width,
                            capture_height: vp.capture_height,
                            encoded_width: vp.encoded_width,
                            encoded_height: vp.encoded_height,
                            rect_x: vp.rect_x,
                            rect_y: vp.rect_y,
                            jpeg_data: vp.jpeg_data,
                        };
                        let (lock, cvar) = &*pending_queue;
                        {
                            let mut guard = lock.lock().unwrap();
                            if is_key {
                                guard.clear();
                            }
                            guard.push_back(item);
                        }
                        cvar.notify_one();
                    }
                }
            }
            UdpPayload::AudioPacket { sample_rate, channels, codec, sample_frames, payload } => {
                let pcm_i16_le = if codec == AUDIO_CODEC_ADPCM {
                    decode_adpcm_to_stereo_i16(&payload, sample_frames)
                } else {
                    payload
                };
                if pcm_i16_le.is_empty() { continue; }
                let rms = pcm_rms_i16_le(&pcm_i16_le);
                audio_bytes_win += pcm_i16_le.len();
                if !audio_muted.load(Ordering::Relaxed) {
                    if let Some(player) = &*player_slot.lock().unwrap() {
                        player.push(AudioChunk {
                            sample_rate,
                            channels: if codec == AUDIO_CODEC_ADPCM { 2 } else { channels as u16 },
                            pcm_i16_le,
                        });
                    }
                }
                let mut st = stats.lock().unwrap();
                st.total_rx_bytes = rx_total;
                st.audio_active = true;
                st.audio_frames_received += 1;
                if rms > st.audio_peak_rms { st.audio_peak_rms = rms; }
                let el = audio_win_start.elapsed();
                if el >= Duration::from_secs(1) {
                    st.audio_kbps = (audio_bytes_win as f32) / 1024.0 / el.as_secs_f32().max(0.001);
                    audio_bytes_win = 0;
                    audio_win_start = Instant::now();
                }
            }
            UdpPayload::Pong { timestamp_ms } => {
                let now = now_millis();
                if now >= timestamp_ms {
                    let rtt = now - timestamp_ms;
                    latest_rtt_ms.store(rtt as u32, Ordering::Relaxed);
                    rtt_sum_ms += rtt;
                    rtt_samples += 1;
                    let mut st = stats.lock().unwrap();
                    st.total_rx_bytes = rx_total;
                    st.rtt_ms = Some(rtt);
                    st.avg_rtt_ms = Some((rtt_sum_ms as f32) / (rtt_samples as f32));
                }
            }
            UdpPayload::Control(cmd) => match cmd {
                ControlCmd::PrivacyScreenState(active) => {
                    let mut st = stats.lock().unwrap();
                    st.total_rx_bytes = rx_total;
                    st.privacy_screen_active = active;
                }
                ControlCmd::ClipboardChunk { transfer_id, chunk_idx, total_chunks, data } => {
                    if clipboard_sync_enabled.load(Ordering::Relaxed) {
                        if let Some(full) = clip_reasm.push_chunk(transfer_id, chunk_idx, total_chunks, data) {
                            if clip_sync.lock().unwrap().apply_remote(&full) {
                                stats.lock().unwrap().clipboard_sync_count += 1;
                            }
                        }
                    }
                }
                ControlCmd::Disconnect => break,
                _ => {}
            },
            _ => {}
        }
    }

    stop_flag.store(true, Ordering::SeqCst);
    pending_queue.1.notify_all();
    writer_task.abort();
    let _ = decoder_thread.join();
    Ok(())
}

struct ReliablePendingEntry {
    packet_bytes: Vec<u8>,
    last_sent: Instant,
    retries: u8,
}

#[allow(clippy::too_many_arguments)]
async fn run_udp_client(
    endpoint: Endpoint,
    password: String,
    trust_token: Option<String>,
    client_id: String,
    client_name: String,
    initial_config: StreamConfig,
    play_audio: bool,
    simulated_drop_pct: u8,
    session_start: Instant,
    mut cmd_rx: mpsc::Receiver<ClientMessage>,
    mouse_fast: Arc<Mutex<MouseFastQueue>>,
    mouse_notify: Arc<Notify>,
    latest_frame: Arc<Mutex<Option<Arc<DecodedFrame>>>>,
    state: Arc<Mutex<ClientState>>,
    stats: Arc<Mutex<ClientStats>>,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    audio_muted: Arc<AtomicBool>,
    clipboard_sync_enabled: Arc<AtomicBool>,
    player_slot: Arc<Mutex<Option<AudioPlayer>>>,
    egui_ctx: Option<egui::Context>,
) -> anyhow::Result<()> {
    let (hs, used_tok) =
        if let Some(tok) = trust_token.as_deref().filter(|t| !t.is_empty() && !client_id.is_empty()) {
            match authenticate_udp(&endpoint, tok, AuthKind::TrustedToken { client_id: client_id.clone() }, &client_id, &client_name, initial_config, &stats).await {
                Ok(h) => (h, true),
                Err(err) => {
                    if !password.is_empty() {
                        log::warn!("Trusted token auth failed ({err}), falling back to password");
                        let h = authenticate_udp(&endpoint, &password, AuthKind::Password, &client_id, &client_name, initial_config, &stats).await?;
                        (h, false)
                    } else {
                        return Err(err);
                    }
                }
            }
        } else {
            let h = authenticate_udp(&endpoint, &password, AuthKind::Password, &client_id, &client_name, initial_config, &stats).await?;
            (h, false)
        };

    let socket = hs.socket;
    let session_id = hs.session_id;
    let total_rx_bytes = Arc::new(AtomicU64::new(hs.rx_bytes));
    let total_tx_bytes = Arc::new(AtomicU64::new(hs.tx_bytes));

    {
        let mut s = stats.lock().unwrap();
        s.issued_trust_token = hs.issued_trust_token;
        s.used_passwordless_token = used_tok;
        s.total_rx_bytes = hs.rx_bytes;
        s.total_tx_bytes = hs.tx_bytes;
        s.protocol_label = "UDP v4".to_string();
    }

    if play_audio {
        *player_slot.lock().unwrap() = Some(AudioPlayer::start(audio_muted.load(Ordering::Relaxed)));
    }
    *state.lock().unwrap() = ClientState::Connected;
    if let Some(ctx) = &egui_ctx {
        ctx.request_repaint();
    }

    let pending_queue = Arc::new((Mutex::new(VecDeque::<PendingVideoFrame>::with_capacity(8)), Condvar::new()));
    let need_keyframe_flag = Arc::new(AtomicBool::new(false));
    let feedback_notify = Arc::new(Notify::new());
    let dec_fps_atomic = Arc::new(AtomicU8::new(0));
    let decoder_thread = std::thread::Builder::new()
        .name("client-udp-decode".into())
        .spawn({
            let stop = Arc::clone(&stop_flag);
            let q = Arc::clone(&pending_queue);
            let lf = Arc::clone(&latest_frame);
            let st = Arc::clone(&stats);
            let rx_c = Arc::clone(&total_rx_bytes);
            let tx_c = Arc::clone(&total_tx_bytes);
            let fps_a = Arc::clone(&dec_fps_atomic);
            let nkf = Arc::clone(&need_keyframe_flag);
            let fbn = Arc::clone(&feedback_notify);
            let ctx = egui_ctx.clone();
            move || run_decode_loop(stop, q, lf, st, rx_c, tx_c, fps_a, nkf, fbn, session_start, ctx)
        })?;

    let pending_pings = Arc::new(Mutex::new(HashMap::<u32, Instant>::new()));
    let pending_reliable_input = Arc::new(Mutex::new(BTreeMap::<u32, ReliablePendingEntry>::new()));
    let pending_reliable_ctrl = Arc::new(Mutex::new(BTreeMap::<u32, ReliablePendingEntry>::new()));
    let latest_rtt_ms = Arc::new(AtomicU32::new(0));
    let latest_jitter_ms = Arc::new(AtomicU32::new(0));
    let latest_loss_permille = Arc::new(AtomicU32::new(0));
    let clip_sync = Arc::new(Mutex::new(ClipboardSyncState::new()));
    let (nack_tx, mut nack_rx) = mpsc::unbounded_channel::<(u32, Vec<u16>)>();

    let w_sock = Arc::clone(&socket);
    let w_stop = Arc::clone(&stop_flag);
    let w_tx_counter = Arc::clone(&total_tx_bytes);
    let w_stats = Arc::clone(&stats);
    let w_pings = Arc::clone(&pending_pings);
    let w_rel_in = Arc::clone(&pending_reliable_input);
    let w_rel_ctrl = Arc::clone(&pending_reliable_ctrl);
    let w_rtt = Arc::clone(&latest_rtt_ms);
    let w_jitter = Arc::clone(&latest_jitter_ms);
    let w_loss = Arc::clone(&latest_loss_permille);
    let w_need_kf = Arc::clone(&need_keyframe_flag);
    let w_fb_notify = Arc::clone(&feedback_notify);
    let w_dec_fps = Arc::clone(&dec_fps_atomic);
    let w_rx_counter = Arc::clone(&total_rx_bytes);
    let w_clip = Arc::clone(&clip_sync);
    let w_clip_en = Arc::clone(&clipboard_sync_enabled);

    let writer_task = tokio::spawn(async move {
        let mut ping_interval = tokio::time::interval(Duration::from_secs(1));
        let mut fb_interval = tokio::time::interval(Duration::from_millis(250));
        let mut retry_interval = tokio::time::interval(Duration::from_millis(25));
        let mut clip_interval = tokio::time::interval(Duration::from_millis(350));
        let mut ping_seq = 0u32;
        let mut fb_seq = 0u32;
        let mut nack_seq = 0u32;
        let mut rel_input_seq = 0u32;
        let mut rel_ctrl_seq = 0u32;
        let mut prev_fb_rx = w_rx_counter.load(Ordering::Relaxed);
        let mut prev_fb_time = Instant::now();

        let record_tx = |bytes: usize| {
            let total = w_tx_counter.fetch_add(bytes as u64, Ordering::Relaxed) + bytes as u64;
            w_stats.lock().unwrap().total_tx_bytes = total;
        };

        loop {
            tokio::select! {
                biased;
                _ = mouse_notify.notified() => {
                    if w_stop.load(Ordering::Relaxed) { break; }
                    loop {
                        let (abs_opt, rel_pkt_opt) = {
                            let mut q = mouse_fast.lock().unwrap();
                            let abs = q.pending_abs.take().map(|(nx, ny)| {
                                q.abs_seq = q.abs_seq.wrapping_add(1).max(1);
                                UdpPacket { flags: 0, session_id, seq: q.abs_seq, payload: UdpPayload::MouseAbs { nx, ny } }
                            });
                            let rel = if q.pending_rel_dx != 0 || q.pending_rel_dy != 0 {
                                let dx = q.pending_rel_dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                                let dy = q.pending_rel_dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                                q.pending_rel_dx -= dx as i32;
                                q.pending_rel_dy -= dy as i32;
                                q.rel_seq = q.rel_seq.wrapping_add(1).max(1);
                                let seq = q.rel_seq;
                                q.recent_rel.push_back(MouseRelEntry { move_seq: seq, dx, dy });
                                while q.recent_rel.len() > 4 { q.recent_rel.pop_front(); }
                                Some(UdpPacket { flags: 0, session_id, seq, payload: UdpPayload::MouseRel { deltas: q.recent_rel.iter().cloned().collect() } })
                            } else { None };
                            (abs, rel)
                        };
                        if abs_opt.is_none() && rel_pkt_opt.is_none() { break; }
                        if let Some(pkt) = abs_opt {
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                            }
                        }
                        if let Some(pkt) = rel_pkt_opt {
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                            }
                        }
                    }
                }
                Some((frame_seq, missing_shards)) = nack_rx.recv() => {
                    nack_seq = nack_seq.wrapping_add(1).max(1);
                    let pkt = UdpPacket {
                        flags: 0,
                        session_id,
                        seq: nack_seq,
                        payload: UdpPayload::VideoNack { frame_seq, missing_shards },
                    };
                    if let Ok(wire) = pkt.encode() {
                        if w_sock.send(&wire).await.is_ok() {
                            record_tx(wire.len());
                            w_stats.lock().unwrap().nack_sent_count += 1;
                        }
                    }
                }
                maybe_msg = cmd_rx.recv() => {
                    let Some(msg) = maybe_msg else { break; };
                    match msg {
                        ClientMessage::Input(ev) => match ev {
                            InputEvent::MouseMove { x, y } => {
                                let mut q = mouse_fast.lock().unwrap();
                                q.pending_abs = Some((norm_to_u16(x), norm_to_u16(y)));
                                drop(q);
                                mouse_notify.notify_one();
                            }
                            InputEvent::MouseMoveRel { dx, dy } => {
                                let mut q = mouse_fast.lock().unwrap();
                                q.pending_rel_dx = q.pending_rel_dx.saturating_add(dx);
                                q.pending_rel_dy = q.pending_rel_dy.saturating_add(dy);
                                drop(q);
                                mouse_notify.notify_one();
                            }
                            other => {
                                rel_input_seq = rel_input_seq.wrapping_add(1).max(1);
                                let pkt = UdpPacket { flags: 0, session_id, seq: rel_input_seq, payload: UdpPayload::InputReliable { event: other } };
                                if let Ok(wire) = pkt.encode() {
                                    if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                                    w_rel_in.lock().unwrap().insert(rel_input_seq, ReliablePendingEntry { packet_bytes: wire, last_sent: Instant::now(), retries: 0 });
                                }
                            }
                        },
                        ClientMessage::Ping { seq, timestamp_ms } => {
                            let s32 = (seq as u32).max(1);
                            w_pings.lock().unwrap().insert(s32, Instant::now());
                            let pkt = UdpPacket { flags: 0, session_id, seq: s32, payload: UdpPayload::Ping { timestamp_ms } };
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                            }
                        }
                        ClientMessage::UpdateConfig(cfg) => {
                            rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                            let pkt = UdpPacket { flags: 0, session_id, seq: rel_ctrl_seq, payload: UdpPayload::Control(ControlCmd::UpdateConfig(cfg.sanitized())) };
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                                w_rel_ctrl.lock().unwrap().insert(rel_ctrl_seq, ReliablePendingEntry { packet_bytes: wire, last_sent: Instant::now(), retries: 0 });
                            }
                        }
                        ClientMessage::SetPrivacyScreen(en) => {
                            rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                            let pkt = UdpPacket { flags: 0, session_id, seq: rel_ctrl_seq, payload: UdpPayload::Control(ControlCmd::SetPrivacyScreen(en)) };
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                                w_rel_ctrl.lock().unwrap().insert(rel_ctrl_seq, ReliablePendingEntry { packet_bytes: wire, last_sent: Instant::now(), retries: 0 });
                            }
                        }
                        ClientMessage::LockRemoteWorkstation => {
                            rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                            let pkt = UdpPacket { flags: 0, session_id, seq: rel_ctrl_seq, payload: UdpPayload::Control(ControlCmd::LockRemoteWorkstation) };
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                                w_rel_ctrl.lock().unwrap().insert(rel_ctrl_seq, ReliablePendingEntry { packet_bytes: wire, last_sent: Instant::now(), retries: 0 });
                            }
                        }
                        ClientMessage::RequestKeyframe => {
                            rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                            let pkt = UdpPacket { flags: 0, session_id, seq: rel_ctrl_seq, payload: UdpPayload::Control(ControlCmd::RequestKeyframe) };
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                            }
                        }
                        ClientMessage::ClipboardText(text) => {
                            let tid = {
                                let mut cs = w_clip.lock().unwrap();
                                cs.mark_sent(&text);
                                cs.next_transfer_id()
                            };
                            for (idx, total, data) in split_clipboard_chunks(&text) {
                                rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                                let pkt = UdpPacket {
                                    flags: 0,
                                    session_id,
                                    seq: rel_ctrl_seq,
                                    payload: UdpPayload::Control(ControlCmd::ClipboardChunk { transfer_id: tid, chunk_idx: idx, total_chunks: total, data }),
                                };
                                if let Ok(wire) = pkt.encode() {
                                    if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                                    w_rel_ctrl.lock().unwrap().insert(rel_ctrl_seq, ReliablePendingEntry { packet_bytes: wire, last_sent: Instant::now(), retries: 0 });
                                }
                            }
                            w_stats.lock().unwrap().clipboard_sync_count += 1;
                        }
                        ClientMessage::Disconnect => {
                            rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                            let pkt = UdpPacket { flags: 0, session_id, seq: rel_ctrl_seq, payload: UdpPayload::Control(ControlCmd::Disconnect) };
                            if let Ok(wire) = pkt.encode() {
                                let _ = w_sock.send(&wire).await;
                                record_tx(wire.len());
                            }
                            break;
                        }
                    }
                }
                _ = clip_interval.tick() => {
                    if !w_clip_en.load(Ordering::Relaxed) { continue; }
                    let maybe = {
                        let mut cs = w_clip.lock().unwrap();
                        cs.poll_local_change().map(|t| (t, cs.next_transfer_id()))
                    };
                    if let Some((text, tid)) = maybe {
                        for (idx, total, data) in split_clipboard_chunks(&text) {
                            rel_ctrl_seq = rel_ctrl_seq.wrapping_add(1).max(1);
                            let pkt = UdpPacket {
                                flags: 0,
                                session_id,
                                seq: rel_ctrl_seq,
                                payload: UdpPayload::Control(ControlCmd::ClipboardChunk { transfer_id: tid, chunk_idx: idx, total_chunks: total, data }),
                            };
                            if let Ok(wire) = pkt.encode() {
                                if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                                w_rel_ctrl.lock().unwrap().insert(rel_ctrl_seq, ReliablePendingEntry { packet_bytes: wire, last_sent: Instant::now(), retries: 0 });
                            }
                        }
                        w_stats.lock().unwrap().clipboard_sync_count += 1;
                    }
                }
                _ = retry_interval.tick() => {
                    if w_stop.load(Ordering::Relaxed) { break; }
                    let mut to_resend = Vec::new();
                    for map in [&w_rel_in, &w_rel_ctrl] {
                        let mut guard = map.lock().unwrap();
                        guard.retain(|_, entry| entry.retries < 6);
                        for entry in guard.values_mut() {
                            if entry.last_sent.elapsed() >= Duration::from_millis(25) {
                                entry.last_sent = Instant::now();
                                entry.retries += 1;
                                to_resend.push(entry.packet_bytes.clone());
                            }
                        }
                    }
                    for wire in to_resend {
                        if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                    }
                }
                _ = w_fb_notify.notified() => {
                    if w_stop.load(Ordering::Relaxed) { break; }
                    fb_seq = fb_seq.wrapping_add(1).max(1);
                    let need_kf = w_need_kf.swap(false, Ordering::AcqRel);
                    let pkt = UdpPacket {
                        flags: 0,
                        session_id,
                        seq: fb_seq,
                        payload: UdpPayload::Feedback {
                            rtt_ms: w_rtt.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
                            loss_permille: w_loss.load(Ordering::Relaxed).min(1000) as u16,
                            jitter_ms: w_jitter.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
                            recv_kbps: 0,
                            decoded_fps: w_dec_fps.load(Ordering::Relaxed),
                            need_keyframe: need_kf,
                        },
                    };
                    if let Ok(wire) = pkt.encode() {
                        if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                    }
                }
                _ = fb_interval.tick() => {
                    if w_stop.load(Ordering::Relaxed) { break; }
                    fb_seq = fb_seq.wrapping_add(1).max(1);
                    let now_rx = w_rx_counter.load(Ordering::Relaxed);
                    let secs = prev_fb_time.elapsed().as_secs_f32().max(0.01);
                    let recv_kbps = (((now_rx.saturating_sub(prev_fb_rx)) as f32) / 1024.0 / secs).min(u16::MAX as f32) as u16;
                    prev_fb_rx = now_rx;
                    prev_fb_time = Instant::now();
                    let need_kf = w_need_kf.swap(false, Ordering::AcqRel);
                    let pkt = UdpPacket {
                        flags: 0,
                        session_id,
                        seq: fb_seq,
                        payload: UdpPayload::Feedback {
                            rtt_ms: w_rtt.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
                            loss_permille: w_loss.load(Ordering::Relaxed).min(1000) as u16,
                            jitter_ms: w_jitter.load(Ordering::Relaxed).min(u16::MAX as u32) as u16,
                            recv_kbps,
                            decoded_fps: w_dec_fps.load(Ordering::Relaxed),
                            need_keyframe: need_kf,
                        },
                    };
                    if let Ok(wire) = pkt.encode() {
                        if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                    }
                }
                _ = ping_interval.tick() => {
                    if w_stop.load(Ordering::Relaxed) { break; }
                    ping_seq = ping_seq.wrapping_add(1).max(1);
                    let ts = now_millis();
                    w_pings.lock().unwrap().insert(ping_seq, Instant::now());
                    let pkt = UdpPacket { flags: 0, session_id, seq: ping_seq, payload: UdpPayload::Ping { timestamp_ms: ts } };
                    if let Ok(wire) = pkt.encode() {
                        if w_sock.send(&wire).await.is_ok() { record_tx(wire.len()); }
                    }
                }
            }
        }
    });

    let mut buf = vec![0u8; 4096];
    let mut reassembler = FrameReassembler::new();
    let mut clip_reasm = ClipboardReassembler::new();
    let mut waiting_for_keyframe = true;
    let mut last_kf_req_at = Instant::now() - Duration::from_secs(5);
    let mut audio_win_start = Instant::now();
    let mut audio_bytes_win = 0usize;
    let mut rtt_sum_ms = 0u64;
    let mut rtt_samples = 0u64;
    let mut prev_rtt: Option<u64> = None;
    let mut last_rx_activity = Instant::now();
    let mut sim_rng_state: u32 = 0x1357_9BDF;
    let mut kf_req_times: VecDeque<Instant> = VecDeque::new();
    let mut last_loss_pct = 0.0f32;
    let mut last_loss_burst_log = Instant::now() - Duration::from_secs(10);
    let mut nack_tick = tokio::time::interval(Duration::from_millis(12));

    let record_kf_request = |reason: &str,
                             kf_times: &mut VecDeque<Instant>,
                             last_at: &mut Instant,
                             stats: &Arc<Mutex<ClientStats>>,
                             need_kf: &Arc<AtomicBool>,
                             fb_notify: &Arc<Notify>| {
        let now = Instant::now();
        // 350ms IDR cooldown: hold last good frame instead of spamming IDR requests!
        if now.duration_since(*last_at) < Duration::from_millis(350) {
            return;
        }
        *last_at = now;
        kf_times.push_back(now);
        while kf_times.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(2)) {
            kf_times.pop_front();
        }
        let storm = kf_times.len() >= 3;
        {
            let mut st = stats.lock().unwrap();
            st.keyframe_request_count += 1;
            st.freeze_hold_count += 1;
            if storm {
                st.keyframe_storm_count += 1;
                st.flicker_event_count += 1;
            }
        }
        if storm {
            diagnostics::record_event(
                "loss",
                "warn",
                "keyframe_storm",
                format!("Keyframe storm detected ({} requests in 2s): {reason}", kf_times.len()),
                serde_json::json!({ "requests_in_2s": kf_times.len(), "reason": reason }),
            );
        }
        need_kf.store(true, Ordering::Release);
        fb_notify.notify_one();
    };

    while !stop_flag.load(Ordering::Relaxed) {
        let recv_res = tokio::select! {
            _ = stop_notify.notified() => break,
            _ = nack_tick.tick() => {
                for (fseq, miss) in reassembler.pending_nacks(Instant::now()) {
                    let _ = nack_tx.send((fseq, miss));
                }
                continue;
            }
            r = tokio::time::timeout(Duration::from_secs(2), socket.recv(&mut buf)) => r,
        };
        let n = match recv_res {
            Ok(Ok(n)) => {
                last_rx_activity = Instant::now();
                n
            }
            Ok(Err(err)) => {
                if !stop_flag.load(Ordering::Relaxed) {
                    stop_flag.store(true, Ordering::SeqCst);
                    pending_queue.1.notify_all();
                    writer_task.abort();
                    let _ = decoder_thread.join();
                    return Err(err.into());
                }
                break;
            }
            Err(_) => {
                if last_rx_activity.elapsed() > Duration::from_secs(12) {
                    stop_flag.store(true, Ordering::SeqCst);
                    pending_queue.1.notify_all();
                    writer_task.abort();
                    let _ = decoder_thread.join();
                    anyhow::bail!("UDP 连接已超时（远端无响应）");
                }
                continue;
            }
        };

        let rx_total = total_rx_bytes.fetch_add(n as u64, Ordering::Relaxed) + (n as u64);
        let Ok(pkt) = UdpPacket::decode(&buf[..n]) else { continue; };
        if pkt.session_id != 0 && pkt.session_id != session_id { continue; }

        match pkt.payload {
            UdpPayload::VideoShard { shard_idx, data_shards, parity_shards, fec_group_size, data } => {
                if simulated_drop_pct > 0 {
                    sim_rng_state = sim_rng_state.wrapping_mul(1664525).wrapping_add(1013904223);
                    if (((sim_rng_state >> 24) % 100) as u8) < simulated_drop_pct {
                        continue;
                    }
                }

                let prev_fec_recovered = reassembler.stats.fec_recovered_shards;
                let (completed, had_gap) = reassembler.push_shard(pkt.seq, shard_idx, data_shards, parity_shards, fec_group_size, data);
                let fec_now = reassembler.stats.fec_recovered_shards;
                if fec_now != prev_fec_recovered || had_gap {
                    let mut burst_loss = None;
                    {
                        let mut st = stats.lock().unwrap();
                        st.fec_recovered_shards = fec_now;
                        st.fec_group_size = fec_group_size;
                        st.total_dropped_frames = reassembler.stats.abandoned_frames;
                        st.abandoned_frames = reassembler.stats.abandoned_frames;
                        let total_expected = reassembler.stats.completed_frames + reassembler.stats.abandoned_frames;
                        if total_expected > 0 {
                            let loss = (reassembler.stats.abandoned_frames as f32) * 100.0 / (total_expected as f32);
                            st.loss_rate_pct = loss.clamp(0.0, 100.0);
                            st.avg_loss_pct = st.loss_rate_pct;
                            latest_loss_permille.store((loss * 10.0).round() as u32, Ordering::Relaxed);
                            if loss - last_loss_pct > 5.0 && last_loss_burst_log.elapsed() >= Duration::from_secs(1) {
                                burst_loss = Some((last_loss_pct, loss));
                                last_loss_burst_log = Instant::now();
                            }
                            last_loss_pct = loss;
                        }
                    }
                    if let Some((prev_l, curr_l)) = burst_loss {
                        diagnostics::record_event(
                            "loss",
                            "warn",
                            "packet_loss_burst",
                            format!("Packet loss jumped from {prev_l:.1}% to {curr_l:.1}%"),
                            serde_json::json!({ "prev_loss_pct": prev_l, "loss_pct": curr_l, "abandoned_frames": reassembler.stats.abandoned_frames, "fec_recovered_shards": fec_now }),
                        );
                    }
                }
                if had_gap {
                    // Freeze last valid frame cleanly until a full IDR arrives (no flicker / no corrupt inter frame!).
                    waiting_for_keyframe = true;
                    record_kf_request("frame_gap", &mut kf_req_times, &mut last_kf_req_at, &stats, &need_keyframe_flag, &feedback_notify);
                }

                if let Some((frame_seq, full_bytes)) = completed {
                    if let Ok(vp) = decode_video_frame_payload(&full_bytes) {
                        let is_key = vp.frame_kind == FRAME_KIND_KEYFRAME || vp.frame_kind == FRAME_KIND_H264_IDR;
                        let is_h264 = vp.frame_kind == FRAME_KIND_H264_IDR || vp.frame_kind == FRAME_KIND_H264_INTER;
                        if waiting_for_keyframe && !is_key {
                            record_kf_request("awaiting_idr", &mut kf_req_times, &mut last_kf_req_at, &stats, &need_keyframe_flag, &feedback_notify);
                            continue;
                        }
                        if is_key {
                            waiting_for_keyframe = false;
                        }
                        {
                            let mut st = stats.lock().unwrap();
                            st.effective_quality = vp.effective_quality;
                            st.fec_group_size = fec_group_size;
                            st.codec_mode = if is_h264 { "H264" } else { "JPEG" }.to_string();
                            if vp.frame_kind == FRAME_KIND_DIRTY_RECT { st.dirty_rect_frames += 1; }
                        }
                        let item = PendingVideoFrame {
                            seq: frame_seq as u64,
                            frame_kind: vp.frame_kind,
                            effective_quality: vp.effective_quality,
                            capture_width: vp.capture_width,
                            capture_height: vp.capture_height,
                            encoded_width: vp.encoded_width,
                            encoded_height: vp.encoded_height,
                            rect_x: vp.rect_x,
                            rect_y: vp.rect_y,
                            jpeg_data: vp.jpeg_data,
                        };
                        let (lock, cvar) = &*pending_queue;
                        let mut queue_overflow = false;
                        {
                            let mut guard = lock.lock().unwrap();
                            if is_key {
                                guard.clear();
                                guard.push_back(item);
                            } else if guard.len() >= 6 {
                                guard.clear();
                                waiting_for_keyframe = true;
                                queue_overflow = true;
                            } else {
                                guard.push_back(item);
                            }
                        }
                        if queue_overflow {
                            stats.lock().unwrap().flicker_event_count += 1;
                            diagnostics::record_event(
                                "flicker",
                                "warn",
                                "flicker_suspect",
                                "Decode queue overflowed (6 frames); freezing until next IDR",
                                serde_json::json!({ "frame_seq": frame_seq, "reason": "queue_overflow" }),
                            );
                            record_kf_request("queue_overflow", &mut kf_req_times, &mut last_kf_req_at, &stats, &need_keyframe_flag, &feedback_notify);
                        } else {
                            cvar.notify_one();
                        }
                    }
                }
            }
            UdpPayload::AudioPacket { sample_rate, channels, codec, sample_frames, payload } => {
                let pcm_i16_le = if codec == AUDIO_CODEC_ADPCM { decode_adpcm_to_stereo_i16(&payload, sample_frames) } else { payload };
                if pcm_i16_le.is_empty() { continue; }
                let rms = pcm_rms_i16_le(&pcm_i16_le);
                audio_bytes_win += pcm_i16_le.len();
                if !audio_muted.load(Ordering::Relaxed) {
                    if let Some(player) = &*player_slot.lock().unwrap() {
                        player.push(AudioChunk { sample_rate, channels: if codec == AUDIO_CODEC_ADPCM { 2 } else { channels as u16 }, pcm_i16_le });
                    }
                }
                let mut st = stats.lock().unwrap();
                st.total_rx_bytes = rx_total;
                st.audio_active = true;
                st.audio_frames_received += 1;
                if rms > st.audio_peak_rms { st.audio_peak_rms = rms; }
                let elapsed = audio_win_start.elapsed();
                if elapsed >= Duration::from_secs(1) {
                    st.audio_kbps = (audio_bytes_win as f32) / 1024.0 / elapsed.as_secs_f32().max(0.001);
                    audio_bytes_win = 0;
                    audio_win_start = Instant::now();
                }
            }
            UdpPayload::Pong { timestamp_ms } => {
                pending_pings.lock().unwrap().remove(&pkt.seq);
                let now = now_millis();
                if now >= timestamp_ms {
                    let rtt = now - timestamp_ms;
                    if let Some(prev) = prev_rtt { latest_jitter_ms.store(rtt.abs_diff(prev) as u32, Ordering::Relaxed); }
                    prev_rtt = Some(rtt);
                    latest_rtt_ms.store(rtt as u32, Ordering::Relaxed);
                    rtt_sum_ms += rtt;
                    rtt_samples += 1;
                    let mut st = stats.lock().unwrap();
                    st.total_rx_bytes = rx_total;
                    st.rtt_ms = Some(rtt);
                    st.avg_rtt_ms = Some((rtt_sum_ms as f32) / (rtt_samples as f32));
                    if let Some(ctx) = &egui_ctx { ctx.request_repaint(); }
                }
            }
            UdpPayload::Ack { channel, ack_seq, ack_mask } => {
                let target = if channel == ACK_CHANNEL_INPUT { &pending_reliable_input } else if channel == ACK_CHANNEL_CONTROL { &pending_reliable_ctrl } else { continue; };
                let mut guard = target.lock().unwrap();
                guard.remove(&ack_seq);
                for bit in 0..32u32 {
                    if (ack_mask & (1u32 << bit)) != 0 { guard.remove(&ack_seq.saturating_sub(bit + 1)); }
                }
            }
            UdpPayload::Control(cmd) => match cmd {
                ControlCmd::PrivacyScreenState(active) => {
                    let mut st = stats.lock().unwrap();
                    st.total_rx_bytes = rx_total;
                    st.privacy_screen_active = active;
                    if let Some(ctx) = &egui_ctx { ctx.request_repaint(); }
                }
                ControlCmd::ClipboardChunk { transfer_id, chunk_idx, total_chunks, data } => {
                    if clipboard_sync_enabled.load(Ordering::Relaxed) {
                        if let Some(full) = clip_reasm.push_chunk(transfer_id, chunk_idx, total_chunks, data) {
                            if clip_sync.lock().unwrap().apply_remote(&full) {
                                stats.lock().unwrap().clipboard_sync_count += 1;
                            }
                        }
                    }
                }
                ControlCmd::Notice(note) => {
                    stats.lock().unwrap().total_rx_bytes = rx_total;
                    log::info!("Server notice: {note}");
                }
                ControlCmd::Disconnect => break,
                _ => {}
            },
            _ => {
                stats.lock().unwrap().total_rx_bytes = rx_total;
            }
        }
    }

    stop_flag.store(true, Ordering::SeqCst);
    if let Ok(disc_wire) = (UdpPacket {
        flags: 0,
        session_id,
        seq: u32::MAX,
        payload: UdpPayload::Control(ControlCmd::Disconnect),
    })
    .encode()
    {
        let _ = socket.send(&disc_wire).await;
        let _ = socket.send(&disc_wire).await;
    }
    pending_queue.1.notify_all();
    writer_task.abort();
    let _ = decoder_thread.join();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_decode_loop(
    stop: Arc<AtomicBool>,
    pending_queue: Arc<(Mutex<VecDeque<PendingVideoFrame>>, Condvar)>,
    latest_frame: Arc<Mutex<Option<Arc<DecodedFrame>>>>,
    stats: Arc<Mutex<ClientStats>>,
    total_rx_counter: Arc<AtomicU64>,
    total_tx_counter: Arc<AtomicU64>,
    dec_fps_atomic: Arc<AtomicU8>,
    need_keyframe_flag: Arc<AtomicBool>,
    feedback_notify: Arc<Notify>,
    session_start: Instant,
    egui_ctx: Option<egui::Context>,
) {
    let (lock, cvar) = &*pending_queue;
    let mut win_start = Instant::now();
    let mut frames_in_win = 0u32;
    let mut bytes_in_win = 0usize;
    let mut prev_rx_total = total_rx_counter.load(Ordering::Relaxed);
    let mut prev_tx_total = total_tx_counter.load(Ordering::Relaxed);
    let mut total_decoded = 0u64;
    let mut canvas_rgba: Vec<u8> = Vec::new();
    let mut canvas_w = 0u32;
    let mut canvas_h = 0u32;
    let mut h264_decoder: Option<H264Decoder> = None;
    let mut decode_ms_ring: VecDeque<f32> = VecDeque::with_capacity(120);
    let mut last_frame_out_at: Option<Instant> = None;
    let mut render_max_gap_ms = 0u32;
    let mut last_gap_warn_at = Instant::now() - Duration::from_secs(10);

    loop {
        let frame = {
            let mut guard = lock.lock().unwrap();
            while guard.is_empty() && !stop.load(Ordering::Relaxed) {
                guard = cvar.wait(guard).unwrap();
            }
            if stop.load(Ordering::Relaxed) { break; }
            guard.pop_front()
        };

        let Some(frame) = frame else { continue; };
        let payload_len = frame.jpeg_data.len();
        let decode_start = Instant::now();

        let decoded_res: Option<(u32, u32, Vec<u8>)> = match frame.frame_kind {
            FRAME_KIND_H264_IDR | FRAME_KIND_H264_INTER => {
                if h264_decoder.is_none() {
                    if let Ok(dec) = H264Decoder::new() {
                        h264_decoder = Some(dec);
                    }
                }
                if let Some(dec) = h264_decoder.as_mut() {
                    match dec.decode_to_rgba(&frame.jpeg_data) {
                        Ok(Some((dw, dh, rgba))) => {
                            canvas_w = dw;
                            canvas_h = dh;
                            canvas_rgba = rgba;
                            Some((dw, dh, canvas_rgba.clone()))
                        }
                        Ok(None) => None,
                        Err(err) => {
                            let _ = dec.reset();
                            stats.lock().unwrap().flicker_event_count += 1;
                            diagnostics::record_event(
                                "flicker",
                                "warn",
                                "flicker_suspect",
                                format!("H.264 decode error; holding last good frame and requesting IDR: {err}"),
                                serde_json::json!({ "frame_seq": frame.seq, "reason": "h264_decode_error" }),
                            );
                            need_keyframe_flag.store(true, Ordering::Release);
                            feedback_notify.notify_one();
                            None
                        }
                    }
                } else {
                    None
                }
            }
            FRAME_KIND_KEYFRAME => match decode_jpeg_to_rgba(&frame.jpeg_data) {
                Ok((dw, dh, rgba)) => {
                    canvas_w = dw;
                    canvas_h = dh;
                    canvas_rgba = rgba;
                    Some((dw, dh, canvas_rgba.clone()))
                }
                Err(_) => {
                    need_keyframe_flag.store(true, Ordering::Release);
                    feedback_notify.notify_one();
                    None
                }
            },
            FRAME_KIND_DIRTY_RECT => {
                let expected = (frame.encoded_width as usize) * (frame.encoded_height as usize) * 4;
                if canvas_w != frame.encoded_width || canvas_h != frame.encoded_height || canvas_rgba.len() != expected {
                    stats.lock().unwrap().flicker_event_count += 1;
                    diagnostics::record_event(
                        "flicker",
                        "warn",
                        "flicker_suspect",
                        "Dropped mismatched dirty-rect patch; holding last good frame",
                        serde_json::json!({ "frame_seq": frame.seq, "reason": "dirty_rect_mismatch" }),
                    );
                    need_keyframe_flag.store(true, Ordering::Release);
                    feedback_notify.notify_one();
                    None
                } else if let Ok((dw, dh, patch)) = decode_jpeg_to_rgba(&frame.jpeg_data) {
                    composite_patch(&mut canvas_rgba, canvas_w, canvas_h, &patch, frame.rect_x as u32, frame.rect_y as u32, dw, dh);
                    Some((canvas_w, canvas_h, canvas_rgba.clone()))
                } else {
                    need_keyframe_flag.store(true, Ordering::Release);
                    feedback_notify.notify_one();
                    None
                }
            }
            _ => None,
        };

        let decode_ms = decode_start.elapsed().as_secs_f32() * 1000.0;
        if let Some((out_w, out_h, rgba_out)) = decoded_res {
            let now = Instant::now();
            if let Some(prev_out) = last_frame_out_at {
                let gap_ms = now.duration_since(prev_out).as_millis() as u32;
                if gap_ms <= 2000 {
                    if gap_ms > render_max_gap_ms { render_max_gap_ms = gap_ms; }
                    if gap_ms > 120 && last_gap_warn_at.elapsed() >= Duration::from_millis(500) {
                        last_gap_warn_at = now;
                        stats.lock().unwrap().flicker_event_count += 1;
                        diagnostics::record_event(
                            "flicker",
                            "warn",
                            "flicker_suspect",
                            format!("Large render frame gap detected: {gap_ms}ms"),
                            serde_json::json!({ "render_gap_ms": gap_ms, "decode_ms": decode_ms, "frame_seq": frame.seq, "reason": "render_gap" }),
                        );
                    }
                }
            }
            last_frame_out_at = Some(now);

            if decode_ms_ring.len() >= 120 { decode_ms_ring.pop_front(); }
            decode_ms_ring.push_back(decode_ms);

            let decoded_arc = Arc::new(DecodedFrame {
                seq: frame.seq,
                capture_width: frame.capture_width,
                capture_height: frame.capture_height,
                width: out_w,
                height: out_h,
                rgba: rgba_out,
            });
            *latest_frame.lock().unwrap() = Some(decoded_arc);

            frames_in_win += 1;
            total_decoded += 1;
            bytes_in_win += payload_len;

            let mut perf_sample = None;
            {
                let mut st = stats.lock().unwrap();
                st.capture_width = frame.capture_width;
                st.capture_height = frame.capture_height;
                st.encoded_width = out_w;
                st.encoded_height = out_h;
                st.effective_quality = frame.effective_quality;
                st.total_video_frames = total_decoded;
                st.render_max_gap_ms = render_max_gap_ms;
                let rx_now = total_rx_counter.load(Ordering::Relaxed);
                let tx_now = total_tx_counter.load(Ordering::Relaxed);
                st.total_rx_bytes = rx_now;
                st.total_tx_bytes = tx_now;

                let elapsed = win_start.elapsed();
                if elapsed >= Duration::from_secs(1) {
                    let secs = elapsed.as_secs_f32().max(0.001);
                    let total_secs = session_start.elapsed().as_secs_f32().max(0.1);
                    let fps_now = (frames_in_win as f32) / secs;
                    st.fps = fps_now;
                    dec_fps_atomic.store(fps_now.round().clamp(0.0, 255.0) as u8, Ordering::Relaxed);
                    st.avg_fps = (total_decoded as f32) / total_secs;
                    st.kbps = (bytes_in_win as f32) / 1024.0 / secs;
                    st.rx_kbps = ((rx_now.saturating_sub(prev_rx_total)) as f32) / 1024.0 / secs;
                    st.tx_kbps = ((tx_now.saturating_sub(prev_tx_total)) as f32) / 1024.0 / secs;
                    let p95 = compute_p95(&decode_ms_ring);
                    st.decode_p95_ms = p95;
                    perf_sample = Some(serde_json::json!({
                        "protocol": st.protocol_label,
                        "fps": fps_now,
                        "rtt_ms": st.rtt_ms,
                        "loss_pct": st.loss_rate_pct,
                        "kbps": st.kbps,
                        "decode_p95_ms": p95,
                        "render_max_gap_ms": render_max_gap_ms,
                        "codec_mode": st.codec_mode,
                        "fec_group_size": st.fec_group_size,
                        "nack_sent_count": st.nack_sent_count,
                        "freeze_hold_count": st.freeze_hold_count,
                        "flicker_event_count": st.flicker_event_count,
                    }));
                    prev_rx_total = rx_now;
                    prev_tx_total = tx_now;
                    frames_in_win = 0;
                    bytes_in_win = 0;
                    win_start = Instant::now();
                }
            }
            if let Some(metrics) = perf_sample {
                diagnostics::record_event("perf", "info", "perf_sample", "Periodic 1s client video performance sample", metrics);
            }
            if let Some(ctx) = &egui_ctx { ctx.request_repaint(); }
        }
    }
}

fn compute_p95(samples: &VecDeque<f32>) -> f32 {
    if samples.is_empty() { return 0.0; }
    let mut sorted: Vec<f32> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((sorted.len() as f32 * 0.95).ceil() as usize).saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

fn local_device_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-Client".to_string())
}

fn now_millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}
