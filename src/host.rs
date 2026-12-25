use crate::audio::adpcm::encode_stereo_i16_to_adpcm;
use crate::audio::capture::WasapiLoopbackCapturer;
use crate::audio::{is_near_silent_pcm_i16_le, AudioCapturer, AudioError};
use crate::auth::{generate_nonce, generate_random_hex_token, verify_auth_response};
use crate::capture::{
    AutoCapturer, CaptureEngine, CaptureError, CaptureOutcome, CapturedFrame, ScreenCapturer,
};
use crate::clipboard::{split_clipboard_chunks, ClipboardReassembler, ClipboardSyncState};
use crate::codec::{
    compute_dirty_rect, downscale_bgra, encode_bgra_rect_to_jpeg, encode_scaled_bgra_to_jpeg,
    DirtyRect, H264Encoder,
};
use crate::diagnostics;
use crate::input::InputInjector;
use crate::privacy::{lock_workstation, PrivacyCurtain};
use crate::protocol::{
    encode_video_frame_payload, read_framed_packet, split_video_shards_with_fec, u16_to_norm,
    write_framed_packet, AuthKind, ControlCmd, InputEvent, StreamConfig, UdpPacket, UdpPayload,
    ACK_CHANNEL_CONTROL, ACK_CHANNEL_INPUT, AUDIO_CODEC_ADPCM, FRAME_KIND_DIRTY_RECT,
    FRAME_KIND_H264_IDR, FRAME_KIND_H264_INTER, FRAME_KIND_KEYFRAME, PROTOCOL_VERSION,
    TCP_VIDEO_SHARD_PAYLOAD, UDP_FLAG_SUPPORT_H264, UDP_VIDEO_SHARD_PAYLOAD,
};
use crate::settings::AppSettings;
use crate::transport::udp::configure_udp_socket_buffers;
use crate::transport::{classify_link_type_with_proto, LinkInfo};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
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
    pub transport_proto: String,
    pub active_client: Option<String>,
    pub link_info: Option<LinkInfo>,
    pub capture_engine: Option<CaptureEngine>,
    pub screen_size: (u32, u32),
    pub fps: f32,
    pub kbps: f32,
    pub effective_quality: u8,
    pub fec_group_size: u8,
    pub audio_active: bool,
    pub audio_kbps: f32,
    pub privacy_screen_active: bool,
    pub codec_mode: String,
    pub dxgi_recreate_count: u64,
    pub gdi_fallback_count: u64,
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

struct PendingChallenge {
    nonce: [u8; 32],
    session_id: u32,
    created_at: Instant,
}

struct ActiveSessionSlot {
    peer: SocketAddr,
    session_id: u32,
    is_tcp: bool,
    issued_trust_token: Option<String>,
    pkt_tx: Option<mpsc::Sender<UdpPacket>>,
}

struct SharedSessionGuard {
    active_slot: Arc<Mutex<Option<ActiveSessionSlot>>>,
    session_id: u32,
    status: Arc<Mutex<HostStatus>>,
}

impl Drop for SharedSessionGuard {
    fn drop(&mut self) {
        {
            let mut guard = self.active_slot.lock().unwrap();
            if guard.as_ref().is_some_and(|s| s.session_id == self.session_id) {
                *guard = None;
            }
        }
        let mut st = self.status.lock().unwrap();
        st.active_client = None;
        st.link_info = None;
        st.fps = 0.0;
        st.kbps = 0.0;
        st.effective_quality = 0;
        st.fec_group_size = 0;
        st.audio_active = false;
        st.audio_kbps = 0.0;
        st.privacy_screen_active = false;
    }
}

fn verify_auth_request(
    password: &str,
    memory_trust: &Arc<Mutex<HashMap<String, String>>>,
    persist_trust: bool,
    auth_kind: AuthKind,
    nonce: &[u8; 32],
    response: &[u8; 32],
    client_id: &str,
    client_name: &str,
) -> Result<Option<String>, String> {
    match auth_kind {
        AuthKind::Password => {
            if !verify_auth_response(password, nonce, response) {
                Err("访问密码错误".into())
            } else {
                let issued = if !client_id.trim().is_empty() {
                    let tok = generate_random_hex_token(32);
                    memory_trust
                        .lock()
                        .unwrap()
                        .insert(client_id.to_string(), tok.clone());
                    if persist_trust {
                        let mut s = AppSettings::load();
                        s.upsert_trusted_client(client_id, client_name, &tok);
                        if let Err(err) = s.save() {
                            log::warn!("Failed to persist trusted client token: {err}");
                        }
                    }
                    Some(tok)
                } else {
                    None
                };
                Ok(issued)
            }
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
                .is_some_and(|tok| verify_auth_response(tok, nonce, response));
            if !valid {
                Err("免密信任凭证无效或已撤销，请使用访问密码重新连接".into())
            } else {
                Ok(None)
            }
        }
    }
}

async fn run_host(
    config: HostConfig,
    capturer_factory: CapturerFactory,
    audio_factory: AudioCapturerFactory,
    mut stop_rx: watch::Receiver<bool>,
    status: Arc<Mutex<HostStatus>>,
) -> anyhow::Result<()> {
    let udp_socket = Arc::new(UdpSocket::bind(&config.bind_addr).await?);
    configure_udp_socket_buffers(&udp_socket, 2 * 1024 * 1024);
    let local_addr = udp_socket.local_addr()?;

    // Bind TCP listener on the exact same IP:port (OS keeps TCP and UDP port namespaces separate).
    let tcp_listener = TcpListener::bind(local_addr).await?;

    {
        let mut st = status.lock().unwrap();
        st.running = true;
        st.listening_addr = local_addr.to_string();
        st.transport_proto = "UDP+TCP".to_string();
        st.last_error = None;
    }
    log::info!("Host UDP+TCP v4 listening on {local_addr}");

    let password = Arc::new(config.password);
    let memory_trust = Arc::new(Mutex::new(HashMap::<String, String>::new()));
    let persist_trust = config.persist_trust;
    let active_slot: Arc<Mutex<Option<ActiveSessionSlot>>> = Arc::new(Mutex::new(None));

    // Spawn TCP accept loop
    let tcp_stop = stop_rx.clone();
    let tcp_pw = Arc::clone(&password);
    let tcp_trust = Arc::clone(&memory_trust);
    let tcp_active = Arc::clone(&active_slot);
    let tcp_cap_f = Arc::clone(&capturer_factory);
    let tcp_aud_f = Arc::clone(&audio_factory);
    let tcp_st = Arc::clone(&status);
    let tcp_task = tokio::spawn(async move {
        let mut stop_c = tcp_stop;
        loop {
            tokio::select! {
                _ = stop_c.changed() => {
                    if *stop_c.borrow() {
                        break;
                    }
                }
                accept_res = tcp_listener.accept() => {
                    let Ok((stream, peer)) = accept_res else {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        continue;
                    };
                    let _ = stream.set_nodelay(true);
                    let pw = Arc::clone(&tcp_pw);
                    let mt = Arc::clone(&tcp_trust);
                    let active = Arc::clone(&tcp_active);
                    let cap_f = Arc::clone(&tcp_cap_f);
                    let aud_f = Arc::clone(&tcp_aud_f);
                    let st = Arc::clone(&tcp_st);
                    let stop_s = stop_c.clone();
                    tokio::spawn(async move {
                        if let Err(err) = handle_tcp_client(
                            stream,
                            peer,
                            local_addr,
                            pw,
                            mt,
                            persist_trust,
                            active,
                            cap_f,
                            aud_f,
                            stop_s,
                            st,
                        ).await {
                            log::info!("TCP session {peer} ended: {err}");
                        }
                    });
                }
            }
        }
    });

    // Main UDP loop
    let mut pending_challenges: HashMap<SocketAddr, PendingChallenge> = HashMap::new();
    let mut recv_buf = vec![0u8; 4096];

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            recv_res = udp_socket.recv_from(&mut recv_buf) => {
                let (n, peer) = match recv_res {
                    Ok(v) => v,
                    Err(err) => {
                        log::warn!("Host UDP recv_from error: {err}");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        continue;
                    }
                };
                let Ok(pkt) = UdpPacket::decode(&recv_buf[..n]) else {
                    continue;
                };

                pending_challenges.retain(|_, ch| ch.created_at.elapsed() < Duration::from_secs(20));

                match pkt.payload {
                    UdpPayload::AuthHello { proto_ver: _, probe_only, .. } => {
                        let (screen_w, screen_h) = query_screen_metrics();
                        let host_name = std::env::var("COMPUTERNAME")
                            .unwrap_or_else(|_| "Windows-Host".to_string());

                        if probe_only {
                            let rsp = UdpPacket {
                                flags: 0,
                                session_id: 0,
                                seq: pkt.seq,
                                payload: UdpPayload::AuthChallenge {
                                    proto_ver: PROTOCOL_VERSION,
                                    probe_only: true,
                                    nonce: [0u8; 32],
                                    screen_w,
                                    screen_h,
                                    host_name,
                                },
                            };
                            if let Ok(wire) = rsp.encode() {
                                let _ = udp_socket.send_to(&wire, peer).await;
                            }
                            continue;
                        }

                        let occupied = active_slot.lock().unwrap().as_ref().is_some_and(|s| s.is_tcp || s.peer != peer);
                        if occupied {
                            let reject = UdpPacket {
                                flags: 0,
                                session_id: 0,
                                seq: pkt.seq,
                                payload: UdpPayload::AuthResult {
                                    ok: false,
                                    reason: Some("当前已有控制端连接，仅支持单客户端控制".into()),
                                    issued_trust_token: None,
                                },
                            };
                            if let Ok(wire) = reject.encode() {
                                let _ = udp_socket.send_to(&wire, peer).await;
                            }
                            continue;
                        }

                        let entry = pending_challenges.entry(peer).or_insert_with(|| PendingChallenge {
                            nonce: generate_nonce(),
                            session_id: rand_session_id(),
                            created_at: Instant::now(),
                        });
                        let challenge = UdpPacket {
                            flags: 0,
                            session_id: entry.session_id,
                            seq: pkt.seq,
                            payload: UdpPayload::AuthChallenge {
                                proto_ver: PROTOCOL_VERSION,
                                probe_only: false,
                                nonce: entry.nonce,
                                screen_w,
                                screen_h,
                                host_name,
                            },
                        };
                        if let Ok(wire) = challenge.encode() {
                            let _ = udp_socket.send_to(&wire, peer).await;
                        }
                    }
                    UdpPayload::AuthResponse {
                        proto_ver,
                        auth_kind,
                        initial_config,
                        response,
                        client_id,
                        client_name,
                    } => {
                        let existing_reply = {
                            let guard = active_slot.lock().unwrap();
                            guard.as_ref().map(|active| {
                                if !active.is_tcp
                                    && active.peer == peer
                                    && pkt.session_id == active.session_id
                                {
                                    UdpPacket {
                                        flags: 0,
                                        session_id: active.session_id,
                                        seq: pkt.seq,
                                        payload: UdpPayload::AuthResult {
                                            ok: true,
                                            reason: None,
                                            issued_trust_token: active.issued_trust_token.clone(),
                                        },
                                    }
                                } else {
                                    UdpPacket {
                                        flags: 0,
                                        session_id: pkt.session_id,
                                        seq: pkt.seq,
                                        payload: UdpPayload::AuthResult {
                                            ok: false,
                                            reason: Some(
                                                "当前已有控制端连接，仅支持单客户端控制".into(),
                                            ),
                                            issued_trust_token: None,
                                        },
                                    }
                                }
                            })
                        };
                        if let Some(reply_pkt) = existing_reply {
                            if let Ok(wire) = reply_pkt.encode() {
                                let _ = udp_socket.send_to(&wire, peer).await;
                            }
                            continue;
                        }

                        let Some(ch) = pending_challenges.get(&peer) else {
                            continue;
                        };
                        if pkt.session_id != ch.session_id {
                            continue;
                        }
                        let nonce = ch.nonce;
                        let sid = ch.session_id;

                        if proto_ver != PROTOCOL_VERSION {
                            let fail = UdpPacket {
                                flags: 0,
                                session_id: sid,
                                seq: pkt.seq,
                                payload: UdpPayload::AuthResult {
                                    ok: false,
                                    reason: Some(format!("协议版本不匹配 (期望 v{PROTOCOL_VERSION})")),
                                    issued_trust_token: None,
                                },
                            };
                            if let Ok(wire) = fail.encode() {
                                let _ = udp_socket.send_to(&wire, peer).await;
                            }
                            continue;
                        }

                        match verify_auth_request(
                            &password,
                            &memory_trust,
                            persist_trust,
                            auth_kind,
                            &nonce,
                            &response,
                            &client_id,
                            &client_name,
                        ) {
                            Err(reason) => {
                                let fail = UdpPacket {
                                    flags: 0,
                                    session_id: sid,
                                    seq: pkt.seq,
                                    payload: UdpPayload::AuthResult {
                                        ok: false,
                                        reason: Some(reason),
                                        issued_trust_token: None,
                                    },
                                };
                                if let Ok(wire) = fail.encode() {
                                    let _ = udp_socket.send_to(&wire, peer).await;
                                }
                            }
                            Ok(issued_trust_token) => {
                                pending_challenges.remove(&peer);
                                let ok_pkt = UdpPacket {
                                    flags: 0,
                                    session_id: sid,
                                    seq: pkt.seq,
                                    payload: UdpPayload::AuthResult {
                                        ok: true,
                                        reason: None,
                                        issued_trust_token: issued_trust_token.clone(),
                                    },
                                };
                                if let Ok(wire) = ok_pkt.encode() {
                                    let _ = udp_socket.send_to(&wire, peer).await;
                                }

                                let peer_desc = peer.to_string();
                                let link_info = LinkInfo {
                                    mode_label: classify_link_type_with_proto(&peer_desc, false, "UDP"),
                                    local_addr: local_addr.to_string(),
                                    peer_addr: peer_desc.clone(),
                                };
                                {
                                    let mut st = status.lock().unwrap();
                                    st.active_client = Some(peer_desc.clone());
                                    st.link_info = Some(link_info.clone());
                                    st.last_error = None;
                                }
                                log::info!(
                                    "Authenticated UDP v4 client: {} ({})",
                                    peer_desc,
                                    link_info.mode_label
                                );

                                let supports_h264 = (pkt.flags & UDP_FLAG_SUPPORT_H264) != 0;
                                let (pkt_tx, pkt_rx) = mpsc::channel::<UdpPacket>(512);
                                *active_slot.lock().unwrap() = Some(ActiveSessionSlot {
                                    peer,
                                    session_id: sid,
                                    is_tcp: false,
                                    issued_trust_token,
                                    pkt_tx: Some(pkt_tx),
                                });

                                let sock_c = Arc::clone(&udp_socket);
                                let slot_c = Arc::clone(&active_slot);
                                let st_c = Arc::clone(&status);
                                let cap_f = Arc::clone(&capturer_factory);
                                let aud_f = Arc::clone(&audio_factory);
                                let stop_c = stop_rx.clone();
                                tokio::spawn(async move {
                                    let _guard = SharedSessionGuard {
                                        active_slot: slot_c,
                                        session_id: sid,
                                        status: Arc::clone(&st_c),
                                    };
                                    run_udp_session(
                                        sock_c,
                                        peer,
                                        sid,
                                        initial_config.sanitized(),
                                        supports_h264,
                                        pkt_rx,
                                        cap_f,
                                        aud_f,
                                        stop_c,
                                        st_c,
                                    )
                                    .await;
                                });
                            }
                        }
                    }
                    _ => {
                        let clear_active = {
                            let guard = active_slot.lock().unwrap();
                            if let Some(active) = guard.as_ref() {
                                if !active.is_tcp && active.peer == peer && pkt.session_id == active.session_id {
                                    let is_disc = matches!(
                                        pkt.payload,
                                        UdpPayload::Control(ControlCmd::Disconnect)
                                    );
                                    if let Some(tx) = &active.pkt_tx {
                                        let _ = tx.try_send(pkt);
                                    }
                                    is_disc
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        };
                        if clear_active {
                            *active_slot.lock().unwrap() = None;
                        }
                    }
                }
            }
        }
    }

    tcp_task.abort();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_tcp_client(
    stream: TcpStream,
    peer: SocketAddr,
    local_addr: SocketAddr,
    password: Arc<String>,
    memory_trust: Arc<Mutex<HashMap<String, String>>>,
    persist_trust: bool,
    active_slot: Arc<Mutex<Option<ActiveSessionSlot>>>,
    capturer_factory: CapturerFactory,
    audio_factory: AudioCapturerFactory,
    stop_rx: watch::Receiver<bool>,
    status: Arc<Mutex<HostStatus>>,
) -> anyhow::Result<()> {
    let (mut reader, mut writer) = stream.into_split();

    // 1. Read AuthHello
    let hello = tokio::time::timeout(Duration::from_secs(5), read_framed_packet(&mut reader)).await??;
    let UdpPayload::AuthHello { probe_only, .. } = hello.payload else {
        anyhow::bail!("expected AuthHello");
    };

    let (screen_w, screen_h) = query_screen_metrics();
    let host_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-Host".to_string());

    if probe_only {
        let rsp = UdpPacket {
            flags: 0,
            session_id: 0,
            seq: hello.seq,
            payload: UdpPayload::AuthChallenge {
                proto_ver: PROTOCOL_VERSION,
                probe_only: true,
                nonce: [0u8; 32],
                screen_w,
                screen_h,
                host_name,
            },
        };
        write_framed_packet(&mut writer, &rsp).await?;
        return Ok(());
    }

    if active_slot.lock().unwrap().is_some() {
        let reject = UdpPacket {
            flags: 0,
            session_id: 0,
            seq: hello.seq,
            payload: UdpPayload::AuthResult {
                ok: false,
                reason: Some("当前已有控制端连接，仅支持单客户端控制".into()),
                issued_trust_token: None,
            },
        };
        let _ = write_framed_packet(&mut writer, &reject).await;
        return Ok(());
    }

    let sid = rand_session_id();
    let nonce = generate_nonce();
    let challenge = UdpPacket {
        flags: 0,
        session_id: sid,
        seq: hello.seq,
        payload: UdpPayload::AuthChallenge {
            proto_ver: PROTOCOL_VERSION,
            probe_only: false,
            nonce,
            screen_w,
            screen_h,
            host_name,
        },
    };
    write_framed_packet(&mut writer, &challenge).await?;

    // 2. Read AuthResponse
    let resp = tokio::time::timeout(Duration::from_secs(8), read_framed_packet(&mut reader)).await??;
    let supports_h264 = (resp.flags & UDP_FLAG_SUPPORT_H264) != 0;
    let UdpPayload::AuthResponse {
        proto_ver,
        auth_kind,
        initial_config,
        response,
        client_id,
        client_name,
    } = resp.payload
    else {
        anyhow::bail!("expected AuthResponse");
    };

    if proto_ver != PROTOCOL_VERSION {
        let fail = UdpPacket {
            flags: 0,
            session_id: sid,
            seq: resp.seq,
            payload: UdpPayload::AuthResult {
                ok: false,
                reason: Some(format!("协议版本不匹配 (期望 v{PROTOCOL_VERSION})")),
                issued_trust_token: None,
            },
        };
        let _ = write_framed_packet(&mut writer, &fail).await;
        return Ok(());
    }

    let issued_trust_token = match verify_auth_request(
        &password,
        &memory_trust,
        persist_trust,
        auth_kind,
        &nonce,
        &response,
        &client_id,
        &client_name,
    ) {
        Ok(tok) => tok,
        Err(reason) => {
            let fail = UdpPacket {
                flags: 0,
                session_id: sid,
                seq: resp.seq,
                payload: UdpPayload::AuthResult {
                    ok: false,
                    reason: Some(reason),
                    issued_trust_token: None,
                },
            };
            let _ = write_framed_packet(&mut writer, &fail).await;
            return Ok(());
        }
    };

    // Atomically acquire single active session slot
    let acquired = {
        let mut guard = active_slot.lock().unwrap();
        if guard.is_some() {
            false
        } else {
            *guard = Some(ActiveSessionSlot {
                peer,
                session_id: sid,
                is_tcp: true,
                issued_trust_token: issued_trust_token.clone(),
                pkt_tx: None,
            });
            true
        }
    };
    if !acquired {
        let reject = UdpPacket {
            flags: 0,
            session_id: sid,
            seq: resp.seq,
            payload: UdpPayload::AuthResult {
                ok: false,
                reason: Some("当前已有控制端连接，仅支持单客户端控制".into()),
                issued_trust_token: None,
            },
        };
        let _ = write_framed_packet(&mut writer, &reject).await;
        return Ok(());
    }

    let _guard = SharedSessionGuard {
        active_slot: Arc::clone(&active_slot),
        session_id: sid,
        status: Arc::clone(&status),
    };

    let ok_pkt = UdpPacket {
        flags: 0,
        session_id: sid,
        seq: resp.seq,
        payload: UdpPayload::AuthResult {
            ok: true,
            reason: None,
            issued_trust_token,
        },
    };
    write_framed_packet(&mut writer, &ok_pkt).await?;

    let peer_desc = peer.to_string();
    let link_info = LinkInfo {
        mode_label: classify_link_type_with_proto(&peer_desc, false, "TCP"),
        local_addr: local_addr.to_string(),
        peer_addr: peer_desc.clone(),
    };
    {
        let mut st = status.lock().unwrap();
        st.active_client = Some(peer_desc.clone());
        st.link_info = Some(link_info.clone());
        st.last_error = None;
    }
    log::info!(
        "Authenticated TCP v4 client: {} ({})",
        peer_desc,
        link_info.mode_label
    );

    let (pkt_tx, pkt_rx) = mpsc::channel::<UdpPacket>(512);
    let reader_task = tokio::spawn(async move {
        while let Ok(pkt) = read_framed_packet(&mut reader).await {
            let is_disc = matches!(pkt.payload, UdpPayload::Control(ControlCmd::Disconnect));
            if pkt_tx.send(pkt).await.is_err() || is_disc {
                break;
            }
        }
    });

    let (frame_tx, frame_rx) = mpsc::channel::<(u32, Vec<UdpPacket>)>(1);
    let (audio_tx, audio_rx) = mpsc::channel::<UdpPacket>(8);
    let (ctrl_tx, ctrl_rx) = mpsc::channel::<UdpPacket>(128);
    let session_stop = Arc::new(AtomicBool::new(false));
    let w_stop = Arc::clone(&session_stop);

    let writer_task = tokio::spawn(async move {
        run_tcp_writer(writer, w_stop, ctrl_rx, audio_rx, frame_rx).await;
    });

    run_session_core(
        sid,
        initial_config.sanitized(),
        supports_h264,
        true, // is_tcp
        pkt_rx,
        frame_tx,
        audio_tx,
        ctrl_tx,
        None, // no VideoNack on TCP
        session_stop,
        capturer_factory,
        audio_factory,
        stop_rx,
        status,
    )
    .await;

    reader_task.abort();
    writer_task.abort();
    Ok(())
}

async fn run_tcp_writer(
    mut writer: OwnedWriteHalf,
    stop: Arc<AtomicBool>,
    mut ctrl_rx: mpsc::Receiver<UdpPacket>,
    mut audio_rx: mpsc::Receiver<UdpPacket>,
    mut frame_rx: mpsc::Receiver<(u32, Vec<UdpPacket>)>,
) {
    loop {
        tokio::select! {
            biased;
            Some(ctrl) = ctrl_rx.recv() => {
                if write_framed_packet(&mut writer, &ctrl).await.is_err() {
                    break;
                }
            }
            Some(aud) = audio_rx.recv() => {
                if write_framed_packet(&mut writer, &aud).await.is_err() {
                    break;
                }
            }
            maybe_frame = frame_rx.recv() => {
                let Some((_fseq, shards)) = maybe_frame else { break; };
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                for shard in shards {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    while let Ok(ctrl) = ctrl_rx.try_recv() {
                        if write_framed_packet(&mut writer, &ctrl).await.is_err() {
                            return;
                        }
                    }
                    if write_framed_packet(&mut writer, &shard).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

/// Adaptive Moonlight-style bitrate, quality, FPS, and XOR FEC controller.
/// In UDP mode, keeps light FEC (`fec_group_size = 8`) always enabled to absorb single-packet Wi-Fi drops.
struct AdaptiveController {
    user_config: StreamConfig,
    effective_quality: u8,
    effective_fps: u8,
    fec_group_size: u8,
    baseline_rtt_ms: Option<u16>,
    good_streak_since: Instant,
    is_tcp: bool,
}

impl AdaptiveController {
    fn new(cfg: StreamConfig, is_tcp: bool) -> Self {
        let c = cfg.sanitized();
        Self {
            user_config: c,
            effective_quality: c.jpeg_quality,
            effective_fps: c.target_fps,
            fec_group_size: if is_tcp { 0 } else { 8 },
            baseline_rtt_ms: None,
            good_streak_since: Instant::now(),
            is_tcp,
        }
    }

    fn update_user_config(&mut self, cfg: StreamConfig) {
        let c = cfg.sanitized();
        self.user_config = c;
        self.effective_quality = c.jpeg_quality;
        self.effective_fps = c.target_fps;
    }

    fn on_feedback(&mut self, rtt_ms: u16, loss_permille: u16) {
        if rtt_ms > 0 {
            self.baseline_rtt_ms = Some(match self.baseline_rtt_ms {
                Some(b) => b.min(rtt_ms),
                None => rtt_ms,
            });
        }
        let baseline = self.baseline_rtt_ms.unwrap_or(rtt_ms);
        let rtt_spiking = rtt_ms > baseline.saturating_mul(2).saturating_add(45);

        self.fec_group_size = if self.is_tcp {
            0
        } else if loss_permille < 30 {
            8 // always-on light FEC (12.5% overhead) eliminates single-packet Wi-Fi flicker
        } else if loss_permille < 100 {
            4
        } else {
            2
        };

        if loss_permille >= 30 || rtt_spiking {
            self.good_streak_since = Instant::now();
            self.effective_quality = self.effective_quality.saturating_sub(10).max(28);
            if loss_permille >= 100 {
                self.effective_fps = self.user_config.target_fps.min(20).max(10);
            }
        } else if loss_permille < 10 && self.good_streak_since.elapsed() >= Duration::from_secs(1) {
            self.effective_quality = self
                .effective_quality
                .saturating_add(8)
                .min(self.user_config.jpeg_quality);
            self.effective_fps = self.user_config.target_fps;
        }
    }
}

struct ReliableDeduper {
    seen_set: HashSet<u32>,
    order: VecDeque<u32>,
    max_seq: u32,
}

impl ReliableDeduper {
    fn new() -> Self {
        Self {
            seen_set: HashSet::new(),
            order: VecDeque::new(),
            max_seq: 0,
        }
    }

    fn accept(&mut self, seq: u32) -> (bool, u32) {
        self.max_seq = self.max_seq.max(seq);
        if self.seen_set.contains(&seq) {
            return (false, self.build_mask());
        }
        self.seen_set.insert(seq);
        self.order.push_back(seq);
        while self.order.len() > 128 {
            if let Some(old) = self.order.pop_front() {
                self.seen_set.remove(&old);
            }
        }
        (true, self.build_mask())
    }

    fn build_mask(&self) -> u32 {
        let mut mask = 0u32;
        for bit in 0..32u32 {
            let s = self.max_seq.saturating_sub(bit + 1);
            if s > 0 && self.seen_set.contains(&s) {
                mask |= 1u32 << bit;
            }
        }
        mask
    }
}

/// Short-window ordered buffer for reliable input events (`ACK_CHANNEL_INPUT`).
pub struct OrderedInputBuffer {
    next_seq: u32,
    seen_set: HashSet<u32>,
    order: VecDeque<u32>,
    max_seq: u32,
    pending: BTreeMap<u32, (InputEvent, Instant)>,
    pub reorder_count: u64,
}

impl Default for OrderedInputBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl OrderedInputBuffer {
    pub fn new() -> Self {
        Self {
            next_seq: 1,
            seen_set: HashSet::new(),
            order: VecDeque::new(),
            max_seq: 0,
            pending: BTreeMap::new(),
            reorder_count: 0,
        }
    }

    pub fn push(&mut self, seq: u32, event: InputEvent, now: Instant) -> (Vec<InputEvent>, u32) {
        self.max_seq = self.max_seq.max(seq);
        if seq == 0 || self.seen_set.contains(&seq) {
            return (Vec::new(), self.build_mask());
        }
        self.seen_set.insert(seq);
        self.order.push_back(seq);
        while self.order.len() > 128 {
            if let Some(old) = self.order.pop_front() {
                self.seen_set.remove(&old);
            }
        }
        let mask = self.build_mask();

        if seq < self.next_seq {
            return (Vec::new(), mask);
        }

        let mut ready = Vec::new();
        if seq == self.next_seq {
            ready.push(event);
            self.next_seq = self.next_seq.wrapping_add(1).max(1);
            while let Some((ev, _)) = self.pending.remove(&self.next_seq) {
                ready.push(ev);
                self.next_seq = self.next_seq.wrapping_add(1).max(1);
            }
        } else {
            self.reorder_count += 1;
            self.pending.insert(seq, (event, now));
        }
        (ready, mask)
    }

    pub fn flush_timed_out(&mut self, max_wait: Duration, now: Instant) -> Vec<InputEvent> {
        let mut ready = Vec::new();
        loop {
            let Some((&first_seq, &(_, ts))) = self.pending.iter().next() else {
                break;
            };
            if now.duration_since(ts) < max_wait {
                break;
            }
            let skipped_from = self.next_seq;
            self.next_seq = first_seq;
            diagnostics::record_event(
                "input",
                "warn",
                "input_reorder",
                format!("Skipped missing input seq gap {skipped_from}..{first_seq} after timeout"),
                serde_json::json!({
                    "expected_seq": skipped_from,
                    "jumped_to_seq": first_seq,
                    "reorder_count": self.reorder_count,
                }),
            );
            while let Some((ev, _)) = self.pending.remove(&self.next_seq) {
                ready.push(ev);
                self.next_seq = self.next_seq.wrapping_add(1).max(1);
            }
        }
        ready
    }

    fn build_mask(&self) -> u32 {
        let mut mask = 0u32;
        for bit in 0..32u32 {
            let s = self.max_seq.saturating_sub(bit + 1);
            if s > 0 && self.seen_set.contains(&s) {
                mask |= 1u32 << bit;
            }
        }
        mask
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_udp_session(
    socket: Arc<UdpSocket>,
    peer: SocketAddr,
    session_id: u32,
    initial_config: StreamConfig,
    supports_h264: bool,
    pkt_rx: mpsc::Receiver<UdpPacket>,
    capturer_factory: CapturerFactory,
    audio_factory: AudioCapturerFactory,
    stop_rx: watch::Receiver<bool>,
    status: Arc<Mutex<HostStatus>>,
) {
    let (frame_tx, mut frame_rx) = mpsc::channel::<(u32, Vec<UdpPacket>)>(1);
    let (audio_tx, mut audio_rx) = mpsc::channel::<UdpPacket>(8);
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<UdpPacket>(128);
    let (nack_tx, mut nack_rx) = mpsc::unbounded_channel::<(u32, Vec<u16>)>();
    let session_stop = Arc::new(AtomicBool::new(false));
    let effective_fps = Arc::new(AtomicU8::new(initial_config.target_fps));

    let writer_sock = Arc::clone(&socket);
    let writer_stop = Arc::clone(&session_stop);
    let writer_fps = Arc::clone(&effective_fps);
    let writer_task = tokio::spawn(async move {
        let mut frame_history: VecDeque<(u32, Vec<UdpPacket>)> = VecDeque::with_capacity(8);

        let send_pkt = |pkt: &UdpPacket| {
            let sock = Arc::clone(&writer_sock);
            let encoded = pkt.encode();
            async move {
                if let Ok(wire) = encoded {
                    let _ = sock.send_to(&wire, peer).await;
                }
            }
        };

        loop {
            tokio::select! {
                biased;
                Some(ctrl) = ctrl_rx.recv() => {
                    send_pkt(&ctrl).await;
                }
                Some((nack_seq, missing)) = nack_rx.recv() => {
                    if let Some((_, cached_shards)) = frame_history.iter().find(|(s, _)| *s == nack_seq) {
                        for idx in missing {
                            if let Some(shard) = cached_shards.get(idx as usize) {
                                send_pkt(shard).await;
                            }
                        }
                    }
                }
                Some(aud) = audio_rx.recv() => {
                    send_pkt(&aud).await;
                }
                maybe_frame = frame_rx.recv() => {
                    let Some((fseq, shards)) = maybe_frame else { break; };
                    if writer_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let total_shards = shards.len();
                    let fps = writer_fps.load(Ordering::Relaxed).clamp(5, 60) as u64;
                    let frame_interval_us = 1_000_000u64 / fps;
                    let spread_us = (frame_interval_us / 2).clamp(1000, 8000);
                    let batches = total_shards.div_ceil(2) as u64;
                    let batch_pace_us = if total_shards > 4 && batches > 1 {
                        spread_us / batches
                    } else {
                        0
                    };
                    let frame_start = Instant::now();

                    for (idx, shard) in shards.iter().enumerate() {
                        if writer_stop.load(Ordering::Relaxed) {
                            break;
                        }
                        while let Ok(ctrl) = ctrl_rx.try_recv() {
                            send_pkt(&ctrl).await;
                        }
                        while let Ok((ns, miss)) = nack_rx.try_recv() {
                            if let Some((_, cached)) = frame_history.iter().find(|(s, _)| *s == ns) {
                                for m in miss {
                                    if let Some(sh) = cached.get(m as usize) {
                                        send_pkt(sh).await;
                                    }
                                }
                            }
                        }
                        while let Ok(aud) = audio_rx.try_recv() {
                            send_pkt(&aud).await;
                        }
                        send_pkt(shard).await;

                        if batch_pace_us > 0 && (idx + 1) % 2 == 0 && idx + 1 < total_shards {
                            let batch_idx = ((idx + 1) / 2) as u64;
                            let target = frame_start + Duration::from_micros(batch_idx * batch_pace_us);
                            while Instant::now() < target {
                                while let Ok(ctrl) = ctrl_rx.try_recv() {
                                    send_pkt(&ctrl).await;
                                }
                                while let Ok(aud) = audio_rx.try_recv() {
                                    send_pkt(&aud).await;
                                }
                                tokio::task::yield_now().await;
                            }
                        }
                    }

                    frame_history.push_back((fseq, shards));
                    while frame_history.len() > 8 {
                        frame_history.pop_front();
                    }
                }
            }
        }
    });

    run_session_core(
        session_id,
        initial_config,
        supports_h264,
        false,
        pkt_rx,
        frame_tx,
        audio_tx,
        ctrl_tx,
        Some(nack_tx),
        session_stop,
        capturer_factory,
        audio_factory,
        stop_rx,
        status,
    )
    .await;

    writer_task.abort();
}

#[allow(clippy::too_many_arguments)]
async fn run_session_core(
    session_id: u32,
    initial_config: StreamConfig,
    supports_h264: bool,
    is_tcp: bool,
    mut pkt_rx: mpsc::Receiver<UdpPacket>,
    frame_tx: mpsc::Sender<(u32, Vec<UdpPacket>)>,
    audio_tx: mpsc::Sender<UdpPacket>,
    ctrl_tx: mpsc::Sender<UdpPacket>,
    nack_tx: Option<mpsc::UnboundedSender<(u32, Vec<u16>)>>,
    session_stop: Arc<AtomicBool>,
    capturer_factory: CapturerFactory,
    audio_factory: AudioCapturerFactory,
    mut stop_rx: watch::Receiver<bool>,
    status: Arc<Mutex<HostStatus>>,
) {
    let runtime_cfg = Arc::new(Mutex::new(initial_config));
    let effective_quality = Arc::new(AtomicU8::new(initial_config.jpeg_quality));
    let effective_fps = Arc::new(AtomicU8::new(initial_config.target_fps));
    let init_fec = if is_tcp { 0 } else { 8 };
    let fec_group_size = Arc::new(AtomicU8::new(init_fec));
    let force_keyframe = Arc::new(AtomicBool::new(true));
    let codec_label = if supports_h264 { "H264" } else { "JPEG" };

    {
        let mut st = status.lock().unwrap();
        st.effective_quality = initial_config.jpeg_quality;
        st.fec_group_size = init_fec;
        st.codec_mode = codec_label.to_string();
    }

    let cap_stop = Arc::clone(&session_stop);
    let cap_cfg = Arc::clone(&runtime_cfg);
    let cap_q = Arc::clone(&effective_quality);
    let cap_fps = Arc::clone(&effective_fps);
    let cap_fec = Arc::clone(&fec_group_size);
    let cap_kf = Arc::clone(&force_keyframe);
    let cap_st = Arc::clone(&status);
    let cap_thread = std::thread::Builder::new()
        .name("host-capture".into())
        .spawn(move || {
            run_capture_loop(
                cap_stop,
                session_id,
                supports_h264,
                is_tcp,
                cap_cfg,
                cap_q,
                cap_fps,
                cap_fec,
                cap_kf,
                frame_tx,
                cap_st,
                capturer_factory,
            );
        })
        .ok();

    let aud_stop = Arc::clone(&session_stop);
    let aud_cfg = Arc::clone(&runtime_cfg);
    let aud_st = Arc::clone(&status);
    let aud_thread = std::thread::Builder::new()
        .name("host-audio".into())
        .spawn(move || {
            run_audio_loop(
                aud_stop,
                session_id,
                aud_cfg,
                audio_tx,
                aud_st,
                audio_factory,
            );
        })
        .ok();

    let mut injector = InputInjector::new();
    let mut privacy_curtain = PrivacyCurtain::new();
    let mut adaptive = AdaptiveController::new(initial_config, is_tcp);
    let mut input_order = OrderedInputBuffer::new();
    let mut ctrl_dedup = ReliableDeduper::new();
    let mut clip_sync = ClipboardSyncState::new();
    let mut clip_reasm = ClipboardReassembler::new();
    let mut last_abs_seq = 0u32;
    let mut last_rel_seq = 0u32;
    let mut ctrl_out_seq = 0u32;
    let mut last_client_activity = Instant::now();
    let mut idle_tick = tokio::time::interval(Duration::from_secs(1));
    let mut input_flush_tick = tokio::time::interval(Duration::from_millis(15));
    let mut clip_tick = tokio::time::interval(Duration::from_millis(350));

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            _ = input_flush_tick.tick() => {
                for ev in input_order.flush_timed_out(Duration::from_millis(40), Instant::now()) {
                    injector.apply(&ev);
                }
            }
            _ = clip_tick.tick() => {
                if let Some(text) = clip_sync.poll_local_change() {
                    let tid = clip_sync.next_transfer_id();
                    for (idx, total, data) in split_clipboard_chunks(&text) {
                        ctrl_out_seq = ctrl_out_seq.wrapping_add(1).max(1);
                        let _ = ctrl_tx.try_send(UdpPacket {
                            flags: 0,
                            session_id,
                            seq: ctrl_out_seq,
                            payload: UdpPayload::Control(ControlCmd::ClipboardChunk {
                                transfer_id: tid,
                                chunk_idx: idx,
                                total_chunks: total,
                                data,
                            }),
                        });
                    }
                }
            }
            _ = idle_tick.tick() => {
                if last_client_activity.elapsed() > Duration::from_secs(12) {
                    log::info!("Host session timed out after 12s inactivity");
                    break;
                }
            }
            maybe_pkt = pkt_rx.recv() => {
                let Some(pkt) = maybe_pkt else {
                    break;
                };
                last_client_activity = Instant::now();
                match pkt.payload {
                    UdpPayload::MouseAbs { nx, ny } => {
                        if pkt.seq >= last_abs_seq || last_abs_seq.saturating_sub(pkt.seq) > 1000 {
                            last_abs_seq = pkt.seq;
                            injector.apply(&InputEvent::MouseMove {
                                x: u16_to_norm(nx),
                                y: u16_to_norm(ny),
                            });
                        }
                    }
                    UdpPayload::MouseRel { mut deltas } => {
                        deltas.sort_by_key(|d| d.move_seq);
                        for entry in deltas {
                            if entry.move_seq > last_rel_seq
                                || last_rel_seq.saturating_sub(entry.move_seq) > 10_000
                            {
                                last_rel_seq = entry.move_seq;
                                injector.apply(&InputEvent::MouseMoveRel {
                                    dx: entry.dx as i32,
                                    dy: entry.dy as i32,
                                });
                            }
                        }
                    }
                    UdpPayload::InputReliable { event } => {
                        let (ready, mask) = input_order.push(pkt.seq, event, Instant::now());
                        for ev in ready {
                            injector.apply(&ev);
                        }
                        if !is_tcp {
                            let _ = ctrl_tx.try_send(UdpPacket {
                                flags: 0,
                                session_id,
                                seq: pkt.seq,
                                payload: UdpPayload::Ack {
                                    channel: ACK_CHANNEL_INPUT,
                                    ack_seq: pkt.seq,
                                    ack_mask: mask,
                                },
                            });
                        }
                    }
                    UdpPayload::VideoNack { frame_seq, missing_shards } => {
                        if let Some(tx) = &nack_tx {
                            let _ = tx.send((frame_seq, missing_shards));
                        }
                    }
                    UdpPayload::Control(cmd) => {
                        let (is_new, mask) = ctrl_dedup.accept(pkt.seq);
                        if !is_tcp {
                            let ack = UdpPacket {
                                flags: 0,
                                session_id,
                                seq: pkt.seq,
                                payload: UdpPayload::Ack {
                                    channel: ACK_CHANNEL_CONTROL,
                                    ack_seq: pkt.seq,
                                    ack_mask: mask,
                                },
                            };
                            let _ = ctrl_tx.try_send(ack);
                        }

                        if is_new {
                            match cmd {
                                ControlCmd::UpdateConfig(cfg) => {
                                    let c = cfg.sanitized();
                                    *runtime_cfg.lock().unwrap() = c;
                                    adaptive.update_user_config(c);
                                    effective_quality.store(adaptive.effective_quality, Ordering::Relaxed);
                                    effective_fps.store(adaptive.effective_fps, Ordering::Relaxed);
                                    force_keyframe.store(true, Ordering::Release);
                                }
                                ControlCmd::SetPrivacyScreen(enable) => {
                                    let actual = privacy_curtain.set_enabled(enable);
                                    status.lock().unwrap().privacy_screen_active = actual;
                                    ctrl_out_seq = ctrl_out_seq.wrapping_add(1).max(1);
                                    let _ = ctrl_tx.try_send(UdpPacket {
                                        flags: 0,
                                        session_id,
                                        seq: ctrl_out_seq,
                                        payload: UdpPayload::Control(ControlCmd::PrivacyScreenState(actual)),
                                    });
                                }
                                ControlCmd::LockRemoteWorkstation => {
                                    let ok = lock_workstation();
                                    let note = if ok {
                                        "已锁定远端 Windows 工作站".to_string()
                                    } else {
                                        "锁定远端工作站失败（可能无交互会话权限）".to_string()
                                    };
                                    ctrl_out_seq = ctrl_out_seq.wrapping_add(1).max(1);
                                    let _ = ctrl_tx.try_send(UdpPacket {
                                        flags: 0,
                                        session_id,
                                        seq: ctrl_out_seq,
                                        payload: UdpPayload::Control(ControlCmd::Notice(note)),
                                    });
                                }
                                ControlCmd::RequestKeyframe => {
                                    force_keyframe.store(true, Ordering::Release);
                                }
                                ControlCmd::ClipboardChunk {
                                    transfer_id,
                                    chunk_idx,
                                    total_chunks,
                                    data,
                                } => {
                                    if let Some(full_text) = clip_reasm.push_chunk(transfer_id, chunk_idx, total_chunks, data) {
                                        clip_sync.apply_remote(&full_text);
                                    }
                                }
                                ControlCmd::Disconnect => {
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    UdpPayload::Ping { timestamp_ms } => {
                        let _ = ctrl_tx.try_send(UdpPacket {
                            flags: 0,
                            session_id,
                            seq: pkt.seq,
                            payload: UdpPayload::Pong { timestamp_ms },
                        });
                    }
                    UdpPayload::Feedback {
                        rtt_ms,
                        loss_permille,
                        need_keyframe,
                        ..
                    } => {
                        adaptive.on_feedback(rtt_ms, loss_permille);
                        effective_quality.store(adaptive.effective_quality, Ordering::Relaxed);
                        effective_fps.store(adaptive.effective_fps, Ordering::Relaxed);
                        fec_group_size.store(adaptive.fec_group_size, Ordering::Relaxed);
                        {
                            let mut st = status.lock().unwrap();
                            st.effective_quality = adaptive.effective_quality;
                            st.fec_group_size = adaptive.fec_group_size;
                        }
                        if need_keyframe {
                            force_keyframe.store(true, Ordering::Release);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    drop(privacy_curtain);
    session_stop.store(true, Ordering::SeqCst);
    injector.release_all();
    if let Some(t) = cap_thread {
        let _ = t.join();
    }
    if let Some(t) = aud_thread {
        let _ = t.join();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_capture_loop(
    stop: Arc<AtomicBool>,
    session_id: u32,
    supports_h264: bool,
    is_tcp: bool,
    runtime_cfg: Arc<Mutex<StreamConfig>>,
    effective_quality: Arc<AtomicU8>,
    effective_fps: Arc<AtomicU8>,
    fec_group_size: Arc<AtomicU8>,
    force_keyframe: Arc<AtomicBool>,
    frame_tx: mpsc::Sender<(u32, Vec<UdpPacket>)>,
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

    let mut h264_encoder = if supports_h264 {
        Some(H264Encoder::new())
    } else {
        None
    };

    {
        let mut st = status.lock().unwrap();
        st.capture_engine = Some(capturer.engine());
        st.screen_size = capturer.dimensions();
        st.codec_mode = if supports_h264 { "H264" } else { "JPEG" }.to_string();
    }

    let mut frame_seq = 0u32;
    let mut window_start = Instant::now();
    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0usize;
    let mut last_raw_frame: Option<CapturedFrame> = None;
    let mut prev_scaled_bgra: Option<(u32, u32, Vec<u8>)> = None;
    let mut frames_since_keyframe = 0u32;
    let mut last_scale = runtime_cfg.lock().unwrap().scale_percent;
    let mut last_quality = effective_quality.load(Ordering::Relaxed);
    let mut active_force_idr = true;
    let shard_cap = if is_tcp {
        TCP_VIDEO_SHARD_PAYLOAD
    } else {
        UDP_VIDEO_SHARD_PAYLOAD
    };

    while !stop.load(Ordering::Relaxed) {
        let tick_start = Instant::now();
        let cfg = *runtime_cfg.lock().unwrap();
        let eff_q = effective_quality.load(Ordering::Relaxed).clamp(20, 95);
        let eff_fps = effective_fps.load(Ordering::Relaxed).clamp(5, 60);
        let fec_gsz = if is_tcp {
            0
        } else {
            fec_group_size.load(Ordering::Relaxed)
        };

        let scale_changed = cfg.scale_percent != last_scale;
        let quality_changed = eff_q != last_quality;
        last_scale = cfg.scale_percent;
        last_quality = eff_q;

        let interval = Duration::from_secs_f64(1.0 / (eff_fps.max(1) as f64));
        let wait_ms = interval.as_millis().clamp(10, 100) as u32;

        if force_keyframe.swap(false, Ordering::AcqRel) || scale_changed {
            active_force_idr = true;
        }

        if frame_tx.capacity() == 0 {
            if frame_tx.is_closed() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }

        let mut raw_to_process: Option<CapturedFrame> = None;
        match capturer.capture(wait_ms) {
            Ok(CaptureOutcome::Frame(frame)) => {
                last_raw_frame = Some(frame.clone());
                raw_to_process = Some(frame);
            }
            Ok(CaptureOutcome::NoChange) => {
                if active_force_idr || quality_changed {
                    raw_to_process = last_raw_frame.clone();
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

        if let Some(frame) = raw_to_process {
            let (ew, eh, scaled_bgra) = if cfg.scale_percent >= 100 {
                (frame.width, frame.height, frame.bgra)
            } else {
                downscale_bgra(&frame.bgra, frame.width, frame.height, cfg.scale_percent)
            };

            let prev_dims_match = prev_scaled_bgra
                .as_ref()
                .is_some_and(|(pw, ph, _)| *pw == ew && *ph == eh);

            let has_change = if !prev_dims_match || active_force_idr || quality_changed {
                true
            } else if let Some((_, _, ref prev_buf)) = prev_scaled_bgra {
                compute_dirty_rect(prev_buf, &scaled_bgra, ew, eh).is_some()
            } else {
                true
            };

            if has_change {
                let encoded_opt = if let Some(enc) = h264_encoder.as_mut() {
                    let need_idr =
                        !prev_dims_match || active_force_idr || frames_since_keyframe >= 180;
                    match enc.encode_bgra(&scaled_bgra, ew, eh, eff_q, eff_fps, need_idr) {
                        Ok((is_idr, bytes, enc_w, enc_h)) => {
                            active_force_idr = false;
                            let fk = if is_idr {
                                FRAME_KIND_H264_IDR
                            } else {
                                FRAME_KIND_H264_INTER
                            };
                            Some((
                                fk,
                                enc_w,
                                enc_h,
                                DirtyRect {
                                    x: 0,
                                    y: 0,
                                    w: enc_w as u16,
                                    h: enc_h as u16,
                                },
                                bytes,
                            ))
                        }
                        Err(err) => {
                            log::warn!("H.264 encode error: {err}");
                            diagnostics::record_event(
                                "codec",
                                "error",
                                "h264_encode_error",
                                format!("H.264 encode failed: {err}"),
                                serde_json::json!({ "width": ew, "height": eh }),
                            );
                            None
                        }
                    }
                } else {
                    let dirty_opt =
                        if !prev_dims_match || active_force_idr || frames_since_keyframe >= 120 {
                            Some((
                                FRAME_KIND_KEYFRAME,
                                DirtyRect {
                                    x: 0,
                                    y: 0,
                                    w: ew as u16,
                                    h: eh as u16,
                                },
                            ))
                        } else if let Some((_, _, ref prev_buf)) = prev_scaled_bgra {
                            if let Some(rect) = compute_dirty_rect(prev_buf, &scaled_bgra, ew, eh) {
                                let full_area = (ew as u64) * (eh as u64);
                                if rect.area() * 100 >= full_area * 55 {
                                    Some((
                                        FRAME_KIND_KEYFRAME,
                                        DirtyRect {
                                            x: 0,
                                            y: 0,
                                            w: ew as u16,
                                            h: eh as u16,
                                        },
                                    ))
                                } else {
                                    Some((FRAME_KIND_DIRTY_RECT, rect))
                                }
                            } else if quality_changed {
                                Some((
                                    FRAME_KIND_KEYFRAME,
                                    DirtyRect {
                                        x: 0,
                                        y: 0,
                                        w: ew as u16,
                                        h: eh as u16,
                                    },
                                ))
                            } else {
                                None
                            }
                        } else {
                            Some((
                                FRAME_KIND_KEYFRAME,
                                DirtyRect {
                                    x: 0,
                                    y: 0,
                                    w: ew as u16,
                                    h: eh as u16,
                                },
                            ))
                        };

                    if let Some((fk, rect)) = dirty_opt {
                        let jpeg_res = if fk == FRAME_KIND_KEYFRAME {
                            encode_scaled_bgra_to_jpeg(&scaled_bgra, ew, eh, eff_q)
                        } else {
                            encode_bgra_rect_to_jpeg(&scaled_bgra, ew, eh, rect, eff_q)
                        };
                        match jpeg_res {
                            Ok(jpeg_data) => {
                                active_force_idr = false;
                                Some((fk, ew, eh, rect, jpeg_data))
                            }
                            Err(err) => {
                                log::warn!("JPEG encode error: {err}");
                                None
                            }
                        }
                    } else {
                        None
                    }
                };

                if let Some((frame_kind, out_w, out_h, rect, bitstream)) = encoded_opt {
                    let next_seq = frame_seq.wrapping_add(1).max(1);
                    let payload = encode_video_frame_payload(
                        frame_kind,
                        eff_q,
                        frame.width,
                        frame.height,
                        out_w,
                        out_h,
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h,
                        &bitstream,
                    );
                    let shard_tuples = split_video_shards_with_fec(&payload, shard_cap, fec_gsz);
                    let wire_bytes: usize = shard_tuples.iter().map(|t| t.4.len() + 18).sum();
                    let shards: Vec<UdpPacket> = shard_tuples
                        .into_iter()
                        .map(|(shard_idx, data_shards, parity_shards, gsz, data)| UdpPacket {
                            flags: 0,
                            session_id,
                            seq: next_seq,
                            payload: UdpPayload::VideoShard {
                                shard_idx,
                                data_shards,
                                parity_shards,
                                fec_group_size: gsz,
                                data,
                            },
                        })
                        .collect();

                    match frame_tx.try_send((next_seq, shards)) {
                        Ok(()) => {
                            frame_seq = next_seq;
                            if frame_kind == FRAME_KIND_KEYFRAME || frame_kind == FRAME_KIND_H264_IDR
                            {
                                frames_since_keyframe = 0;
                            } else {
                                frames_since_keyframe += 1;
                            }
                            prev_scaled_bgra = Some((ew, eh, scaled_bgra));
                            status.lock().unwrap().last_error = None;
                            frames_in_window += 1;
                            bytes_in_window += wire_bytes;
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => break,
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            if frame_kind == FRAME_KIND_KEYFRAME || frame_kind == FRAME_KIND_H264_IDR
                            {
                                active_force_idr = true;
                            }
                        }
                    }
                }
            }
        }

        let elapsed_win = window_start.elapsed();
        if elapsed_win >= Duration::from_secs(1) {
            let secs = elapsed_win.as_secs_f32().max(0.001);
            let (dxgi_rec, gdi_fb) = capturer.capture_stats();
            let mut st = status.lock().unwrap();
            st.capture_engine = Some(capturer.engine());
            st.screen_size = capturer.dimensions();
            st.fps = (frames_in_window as f32) / secs;
            st.kbps = (bytes_in_window as f32) / 1024.0 / secs;
            st.dxgi_recreate_count = dxgi_rec;
            st.gdi_fallback_count = gdi_fb;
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
    session_id: u32,
    runtime_cfg: Arc<Mutex<StreamConfig>>,
    audio_tx: mpsc::Sender<UdpPacket>,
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
    let mut seq = 0u32;
    let mut win_start = Instant::now();
    let mut bytes_in_win = 0usize;

    while !stop.load(Ordering::Relaxed) {
        let enabled = runtime_cfg.lock().unwrap().audio_enabled;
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
                if is_near_silent_pcm_i16_le(&chunk.pcm_i16_le) {
                    continue;
                }
                let (adpcm, sample_frames) = encode_stereo_i16_to_adpcm(&chunk.pcm_i16_le);
                if adpcm.is_empty() {
                    continue;
                }
                seq = seq.wrapping_add(1).max(1);
                let byte_len = adpcm.len();
                let pkt = UdpPacket {
                    flags: 0,
                    session_id,
                    seq,
                    payload: UdpPayload::AudioPacket {
                        sample_rate: chunk.sample_rate,
                        channels: chunk.channels.min(u8::MAX as u16) as u8,
                        codec: AUDIO_CODEC_ADPCM,
                        sample_frames,
                        payload: adpcm,
                    },
                };
                match audio_tx.try_send(pkt) {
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

fn rand_session_id() -> u32 {
    let mut buf = [0u8; 4];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut buf);
    u32::from_le_bytes(buf).max(1)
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
