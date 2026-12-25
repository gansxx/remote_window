//! Protocol v4: Moonlight-inspired low-latency UDP wire protocol.
//!
//! Features:
//! - Compact 10-byte binary UDP header (`ver_type`, `flags`, `session_id`, `seq`)
//! - Strict priority classes (`MouseAbs`/`MouseRel` P0 -> `Ack`/`Control` P1 -> `Audio` P2 -> `VideoShard` P3)
//! - Redundant recent relative mouse deltas (`MouseRel`) for 0-RTT loss recovery
//! - Adaptive XOR block FEC for `VideoShard` recovery without TCP head-of-line blocking
//! - Frame abandonment & `Feedback` loop for AIMD quality/FPS adaptation
//! - Dirty-Rect payload header & IMA-ADPCM 4:1 audio framing to cut relay/WAN traffic

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const PROTOCOL_VERSION: u16 = 4;
pub const DEFAULT_PORT: u16 = 33990;
pub const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;
/// Maximum payload bytes inside a `VideoShard` so total UDP datagram stays <= 1200 bytes
/// (MTU-safe even over VPN/PPPoE/Tailscale tunnels).
pub const UDP_VIDEO_SHARD_PAYLOAD: usize = 1140;
/// Larger video shard size used over TCP (no MTU fragmentation risk, zero FEC overhead).
pub const TCP_VIDEO_SHARD_PAYLOAD: usize = 32768;
pub const MAX_TCP_FRAME_BYTES: usize = 2 * 1024 * 1024;

pub const AUDIO_CODEC_PCM16: u8 = 0;
pub const AUDIO_CODEC_ADPCM: u8 = 1;

pub const FRAME_KIND_KEYFRAME: u8 = 0;
pub const FRAME_KIND_DIRTY_RECT: u8 = 1;
pub const FRAME_KIND_H264_IDR: u8 = 2;
pub const FRAME_KIND_H264_INTER: u8 = 3;

pub const UDP_FLAG_SUPPORT_H264: u8 = 0x01;

pub const ACK_CHANNEL_INPUT: u8 = 0;
pub const ACK_CHANNEL_CONTROL: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamConfig {
    pub jpeg_quality: u8,
    pub target_fps: u8,
    pub scale_percent: u8,
    pub audio_enabled: bool,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            jpeg_quality: 70,
            target_fps: 30,
            scale_percent: 100,
            audio_enabled: true,
        }
    }
}

impl StreamConfig {
    /// Clamps configuration values to safe runtime bounds.
    pub fn sanitized(self) -> Self {
        let jpeg_quality = self.jpeg_quality.clamp(20, 95);
        let target_fps = self.target_fps.clamp(5, 60);
        let scale_percent = match self.scale_percent {
            0..=62 => 50,
            63..=87 => 75,
            _ => 100,
        };
        Self {
            jpeg_quality,
            target_fps,
            scale_percent,
            audio_enabled: self.audio_enabled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

impl MouseBtn {
    pub fn to_wire(self) -> u8 {
        match self {
            MouseBtn::Left => 0,
            MouseBtn::Right => 1,
            MouseBtn::Middle => 2,
        }
    }

    pub fn from_wire(v: u8) -> Option<Self> {
        match v {
            0 => Some(MouseBtn::Left),
            1 => Some(MouseBtn::Right),
            2 => Some(MouseBtn::Middle),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Normalized coordinates in `[0.0, 1.0]`.
    MouseMove { x: f32, y: f32 },
    /// Relative mouse delta in hardware mickeys/counts (for fullscreen game capture).
    MouseMoveRel { dx: i32, dy: i32 },
    MouseButton { button: MouseBtn, pressed: bool },
    /// Wheel deltas expressed in notch units (e.g. `1.0` = 120 Win32 wheel units).
    MouseWheel { delta_x: f32, delta_y: f32 },
    Key { vk: u16, pressed: bool },
    ReleaseAllKeys,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthKind {
    Password,
    TrustedToken { client_id: String },
}

/// High-level client command enum used across Rust UI, FFI, and E2E tests.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientMessage {
    UpdateConfig(StreamConfig),
    Input(InputEvent),
    Ping { seq: u64, timestamp_ms: u64 },
    Disconnect,
    SetPrivacyScreen(bool),
    LockRemoteWorkstation,
    RequestKeyframe,
    ClipboardText(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlCmd {
    UpdateConfig(StreamConfig),
    SetPrivacyScreen(bool),
    LockRemoteWorkstation,
    Disconnect,
    PrivacyScreenState(bool),
    Notice(String),
    RequestKeyframe,
    ClipboardChunk {
        transfer_id: u32,
        chunk_idx: u16,
        total_chunks: u16,
        data: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseRelEntry {
    pub move_seq: u32,
    pub dx: i16,
    pub dy: i16,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UdpPayload {
    AuthHello {
        proto_ver: u16,
        probe_only: bool,
        client_nonce: [u8; 8],
    },
    AuthChallenge {
        proto_ver: u16,
        probe_only: bool,
        nonce: [u8; 32],
        screen_w: u32,
        screen_h: u32,
        host_name: String,
    },
    AuthResponse {
        proto_ver: u16,
        auth_kind: AuthKind,
        initial_config: StreamConfig,
        response: [u8; 32],
        client_id: String,
        client_name: String,
    },
    AuthResult {
        ok: bool,
        reason: Option<String>,
        issued_trust_token: Option<String>,
    },
    MouseAbs {
        nx: u16,
        ny: u16,
    },
    MouseRel {
        deltas: Vec<MouseRelEntry>,
    },
    InputReliable {
        event: InputEvent,
    },
    Ack {
        channel: u8,
        ack_seq: u32,
        ack_mask: u32,
    },
    Control(ControlCmd),
    Ping {
        timestamp_ms: u64,
    },
    Pong {
        timestamp_ms: u64,
    },
    Feedback {
        rtt_ms: u16,
        loss_permille: u16,
        jitter_ms: u16,
        recv_kbps: u16,
        decoded_fps: u8,
        need_keyframe: bool,
    },
    AudioPacket {
        sample_rate: u32,
        channels: u8,
        codec: u8,
        sample_frames: u16,
        payload: Vec<u8>,
    },
    VideoShard {
        shard_idx: u16,
        data_shards: u16,
        parity_shards: u8,
        fec_group_size: u8,
        data: Vec<u8>,
    },
    VideoNack {
        frame_seq: u32,
        missing_shards: Vec<u16>,
    },
}

impl UdpPayload {
    pub fn type_id(&self) -> u8 {
        match self {
            UdpPayload::AuthHello { .. } => 0x0,
            UdpPayload::AuthChallenge { .. } => 0x1,
            UdpPayload::AuthResponse { .. } => 0x2,
            UdpPayload::AuthResult { .. } => 0x3,
            UdpPayload::MouseAbs { .. } => 0x4,
            UdpPayload::MouseRel { .. } => 0x5,
            UdpPayload::InputReliable { .. } => 0x6,
            UdpPayload::Ack { .. } => 0x7,
            UdpPayload::Control(_) => 0x8,
            UdpPayload::Ping { .. } => 0x9,
            UdpPayload::Pong { .. } => 0xA,
            UdpPayload::Feedback { .. } => 0xB,
            UdpPayload::AudioPacket { .. } => 0xC,
            UdpPayload::VideoShard { .. } => 0xD,
            UdpPayload::VideoNack { .. } => 0xE,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UdpPacket {
    pub flags: u8,
    pub session_id: u32,
    pub seq: u32,
    pub payload: UdpPayload,
}

impl UdpPacket {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(64);
        let ver_type = ((PROTOCOL_VERSION as u8 & 0x0F) << 4) | (self.payload.type_id() & 0x0F);
        out.push(ver_type);
        out.push(self.flags);
        out.extend_from_slice(&self.session_id.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());

        match &self.payload {
            UdpPayload::AuthHello {
                proto_ver,
                probe_only,
                client_nonce,
            } => {
                out.extend_from_slice(&proto_ver.to_le_bytes());
                out.push(u8::from(*probe_only));
                out.extend_from_slice(client_nonce);
            }
            UdpPayload::AuthChallenge {
                proto_ver,
                probe_only,
                nonce,
                screen_w,
                screen_h,
                host_name,
            } => {
                out.extend_from_slice(&proto_ver.to_le_bytes());
                out.push(u8::from(*probe_only));
                out.extend_from_slice(nonce);
                out.extend_from_slice(&screen_w.to_le_bytes());
                out.extend_from_slice(&screen_h.to_le_bytes());
                write_str_u16(&mut out, host_name)?;
            }
            UdpPayload::AuthResponse {
                proto_ver,
                auth_kind,
                initial_config,
                response,
                client_id,
                client_name,
            } => {
                out.extend_from_slice(&proto_ver.to_le_bytes());
                match auth_kind {
                    AuthKind::Password => out.push(0),
                    AuthKind::TrustedToken { client_id: cid } => {
                        out.push(1);
                        write_str_u16(&mut out, cid)?;
                    }
                }
                let cfg = initial_config.sanitized();
                out.push(cfg.jpeg_quality);
                out.push(cfg.target_fps);
                out.push(cfg.scale_percent);
                out.push(u8::from(cfg.audio_enabled));
                out.extend_from_slice(response);
                write_str_u16(&mut out, client_id)?;
                write_str_u16(&mut out, client_name)?;
            }
            UdpPayload::AuthResult {
                ok,
                reason,
                issued_trust_token,
            } => {
                out.push(u8::from(*ok));
                write_opt_str_u16(&mut out, reason.as_deref())?;
                write_opt_str_u16(&mut out, issued_trust_token.as_deref())?;
            }
            UdpPayload::MouseAbs { nx, ny } => {
                out.extend_from_slice(&nx.to_le_bytes());
                out.extend_from_slice(&ny.to_le_bytes());
            }
            UdpPayload::MouseRel { deltas } => {
                let count = deltas.len().min(4) as u8;
                out.push(count);
                for entry in deltas.iter().take(4) {
                    out.extend_from_slice(&entry.move_seq.to_le_bytes());
                    out.extend_from_slice(&entry.dx.to_le_bytes());
                    out.extend_from_slice(&entry.dy.to_le_bytes());
                }
            }
            UdpPayload::InputReliable { event } => match event {
                InputEvent::MouseButton { button, pressed } => {
                    out.push(0);
                    out.push(button.to_wire());
                    out.push(u8::from(*pressed));
                }
                InputEvent::MouseWheel { delta_x, delta_y } => {
                    out.push(1);
                    let dx_q = (delta_x * 120.0).round().clamp(-32767.0, 32767.0) as i16;
                    let dy_q = (delta_y * 120.0).round().clamp(-32767.0, 32767.0) as i16;
                    out.extend_from_slice(&dx_q.to_le_bytes());
                    out.extend_from_slice(&dy_q.to_le_bytes());
                }
                InputEvent::Key { vk, pressed } => {
                    out.push(2);
                    out.extend_from_slice(&vk.to_le_bytes());
                    out.push(u8::from(*pressed));
                }
                InputEvent::ReleaseAllKeys => {
                    out.push(3);
                }
                other => {
                    bail!("InputReliable does not wrap {other:?}");
                }
            },
            UdpPayload::Ack {
                channel,
                ack_seq,
                ack_mask,
            } => {
                out.push(*channel);
                out.extend_from_slice(&ack_seq.to_le_bytes());
                out.extend_from_slice(&ack_mask.to_le_bytes());
            }
            UdpPayload::Control(cmd) => match cmd {
                ControlCmd::UpdateConfig(cfg) => {
                    let c = cfg.sanitized();
                    out.push(0);
                    out.push(c.jpeg_quality);
                    out.push(c.target_fps);
                    out.push(c.scale_percent);
                    out.push(u8::from(c.audio_enabled));
                }
                ControlCmd::SetPrivacyScreen(en) => {
                    out.push(1);
                    out.push(u8::from(*en));
                }
                ControlCmd::LockRemoteWorkstation => out.push(2),
                ControlCmd::Disconnect => out.push(3),
                ControlCmd::PrivacyScreenState(en) => {
                    out.push(4);
                    out.push(u8::from(*en));
                }
                ControlCmd::Notice(text) => {
                    out.push(5);
                    write_str_u16(&mut out, text)?;
                }
                ControlCmd::RequestKeyframe => out.push(6),
                ControlCmd::ClipboardChunk {
                    transfer_id,
                    chunk_idx,
                    total_chunks,
                    data,
                } => {
                    if data.len() > u16::MAX as usize {
                        bail!("clipboard chunk too large: {}", data.len());
                    }
                    out.push(7);
                    out.extend_from_slice(&transfer_id.to_le_bytes());
                    out.extend_from_slice(&chunk_idx.to_le_bytes());
                    out.extend_from_slice(&total_chunks.to_le_bytes());
                    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
                    out.extend_from_slice(data);
                }
            },
            UdpPayload::Ping { timestamp_ms } => {
                out.extend_from_slice(&timestamp_ms.to_le_bytes());
            }
            UdpPayload::Pong { timestamp_ms } => {
                out.extend_from_slice(&timestamp_ms.to_le_bytes());
            }
            UdpPayload::Feedback {
                rtt_ms,
                loss_permille,
                jitter_ms,
                recv_kbps,
                decoded_fps,
                need_keyframe,
            } => {
                out.extend_from_slice(&rtt_ms.to_le_bytes());
                out.extend_from_slice(&loss_permille.to_le_bytes());
                out.extend_from_slice(&jitter_ms.to_le_bytes());
                out.extend_from_slice(&recv_kbps.to_le_bytes());
                out.push(*decoded_fps);
                out.push(u8::from(*need_keyframe));
            }
            UdpPayload::AudioPacket {
                sample_rate,
                channels,
                codec,
                sample_frames,
                payload,
            } => {
                if payload.len() > u16::MAX as usize {
                    bail!("audio packet too large: {}", payload.len());
                }
                out.extend_from_slice(&sample_rate.to_le_bytes());
                out.push(*channels);
                out.push(*codec);
                out.extend_from_slice(&sample_frames.to_le_bytes());
                out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
                out.extend_from_slice(payload);
            }
            UdpPayload::VideoShard {
                shard_idx,
                data_shards,
                parity_shards,
                fec_group_size,
                data,
            } => {
                if data.len() > u16::MAX as usize {
                    bail!("video shard too large: {}", data.len());
                }
                out.extend_from_slice(&shard_idx.to_le_bytes());
                out.extend_from_slice(&data_shards.to_le_bytes());
                out.push(*parity_shards);
                out.push(*fec_group_size);
                out.extend_from_slice(&(data.len() as u16).to_le_bytes());
                out.extend_from_slice(data);
            }
            UdpPayload::VideoNack {
                frame_seq,
                missing_shards,
            } => {
                out.extend_from_slice(&frame_seq.to_le_bytes());
                let count = missing_shards.len().min(32) as u8;
                out.push(count);
                for &idx in missing_shards.iter().take(32) {
                    out.extend_from_slice(&idx.to_le_bytes());
                }
            }
        }

        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut r = WireReader::new(bytes);
        let ver_type = r.u8()?;
        let ver = (ver_type >> 4) & 0x0F;
        if ver != (PROTOCOL_VERSION as u8 & 0x0F) {
            bail!("unsupported UDP packet header version: {ver}");
        }
        let pkt_type = ver_type & 0x0F;
        let flags = r.u8()?;
        let session_id = r.u32()?;
        let seq = r.u32()?;

        let payload = match pkt_type {
            0x0 => UdpPayload::AuthHello {
                proto_ver: r.u16()?,
                probe_only: r.u8()? != 0,
                client_nonce: r.fixed::<8>()?,
            },
            0x1 => UdpPayload::AuthChallenge {
                proto_ver: r.u16()?,
                probe_only: r.u8()? != 0,
                nonce: r.fixed::<32>()?,
                screen_w: r.u32()?,
                screen_h: r.u32()?,
                host_name: r.str_u16()?,
            },
            0x2 => {
                let proto_ver = r.u16()?;
                let kind_tag = r.u8()?;
                let auth_kind = match kind_tag {
                    0 => AuthKind::Password,
                    1 => AuthKind::TrustedToken {
                        client_id: r.str_u16()?,
                    },
                    _ => bail!("invalid AuthKind tag {kind_tag}"),
                };
                let initial_config = StreamConfig {
                    jpeg_quality: r.u8()?,
                    target_fps: r.u8()?,
                    scale_percent: r.u8()?,
                    audio_enabled: r.u8()? != 0,
                }
                .sanitized();
                let response = r.fixed::<32>()?;
                let client_id = r.str_u16()?;
                let client_name = r.str_u16()?;
                UdpPayload::AuthResponse {
                    proto_ver,
                    auth_kind,
                    initial_config,
                    response,
                    client_id,
                    client_name,
                }
            }
            0x3 => UdpPayload::AuthResult {
                ok: r.u8()? != 0,
                reason: r.opt_str_u16()?,
                issued_trust_token: r.opt_str_u16()?,
            },
            0x4 => UdpPayload::MouseAbs {
                nx: r.u16()?,
                ny: r.u16()?,
            },
            0x5 => {
                let count = (r.u8()? as usize).min(4);
                let mut deltas = Vec::with_capacity(count);
                for _ in 0..count {
                    deltas.push(MouseRelEntry {
                        move_seq: r.u32()?,
                        dx: r.i16()?,
                        dy: r.i16()?,
                    });
                }
                UdpPayload::MouseRel { deltas }
            }
            0x6 => {
                let tag = r.u8()?;
                let event = match tag {
                    0 => {
                        let btn = MouseBtn::from_wire(r.u8()?)
                            .ok_or_else(|| anyhow::anyhow!("invalid mouse button wire id"))?;
                        let pressed = r.u8()? != 0;
                        InputEvent::MouseButton {
                            button: btn,
                            pressed,
                        }
                    }
                    1 => {
                        let dx = (r.i16()? as f32) / 120.0;
                        let dy = (r.i16()? as f32) / 120.0;
                        InputEvent::MouseWheel {
                            delta_x: dx,
                            delta_y: dy,
                        }
                    }
                    2 => InputEvent::Key {
                        vk: r.u16()?,
                        pressed: r.u8()? != 0,
                    },
                    3 => InputEvent::ReleaseAllKeys,
                    _ => bail!("invalid InputReliable tag {tag}"),
                };
                UdpPayload::InputReliable { event }
            }
            0x7 => UdpPayload::Ack {
                channel: r.u8()?,
                ack_seq: r.u32()?,
                ack_mask: r.u32()?,
            },
            0x8 => {
                let cmd_tag = r.u8()?;
                let cmd = match cmd_tag {
                    0 => ControlCmd::UpdateConfig(
                        StreamConfig {
                            jpeg_quality: r.u8()?,
                            target_fps: r.u8()?,
                            scale_percent: r.u8()?,
                            audio_enabled: r.u8()? != 0,
                        }
                        .sanitized(),
                    ),
                    1 => ControlCmd::SetPrivacyScreen(r.u8()? != 0),
                    2 => ControlCmd::LockRemoteWorkstation,
                    3 => ControlCmd::Disconnect,
                    4 => ControlCmd::PrivacyScreenState(r.u8()? != 0),
                    5 => ControlCmd::Notice(r.str_u16()?),
                    6 => ControlCmd::RequestKeyframe,
                    7 => {
                        let transfer_id = r.u32()?;
                        let chunk_idx = r.u16()?;
                        let total_chunks = r.u16()?;
                        let len = r.u16()? as usize;
                        let data = r.bytes(len)?.to_vec();
                        ControlCmd::ClipboardChunk {
                            transfer_id,
                            chunk_idx,
                            total_chunks,
                            data,
                        }
                    }
                    _ => bail!("invalid ControlCmd tag {cmd_tag}"),
                };
                UdpPayload::Control(cmd)
            }
            0x9 => UdpPayload::Ping {
                timestamp_ms: r.u64()?,
            },
            0xA => UdpPayload::Pong {
                timestamp_ms: r.u64()?,
            },
            0xB => UdpPayload::Feedback {
                rtt_ms: r.u16()?,
                loss_permille: r.u16()?,
                jitter_ms: r.u16()?,
                recv_kbps: r.u16()?,
                decoded_fps: r.u8()?,
                need_keyframe: r.u8()? != 0,
            },
            0xC => {
                let sample_rate = r.u32()?;
                let channels = r.u8()?;
                let codec = r.u8()?;
                let sample_frames = r.u16()?;
                let len = r.u16()? as usize;
                let payload = r.bytes(len)?.to_vec();
                UdpPayload::AudioPacket {
                    sample_rate,
                    channels,
                    codec,
                    sample_frames,
                    payload,
                }
            }
            0xD => {
                let shard_idx = r.u16()?;
                let data_shards = r.u16()?;
                let parity_shards = r.u8()?;
                let fec_group_size = r.u8()?;
                let len = r.u16()? as usize;
                let data = r.bytes(len)?.to_vec();
                UdpPayload::VideoShard {
                    shard_idx,
                    data_shards,
                    parity_shards,
                    fec_group_size,
                    data,
                }
            }
            0xE => {
                let frame_seq = r.u32()?;
                let count = (r.u8()? as usize).min(32);
                let mut missing_shards = Vec::with_capacity(count);
                for _ in 0..count {
                    missing_shards.push(r.u16()?);
                }
                UdpPayload::VideoNack {
                    frame_seq,
                    missing_shards,
                }
            }
            _ => bail!("unknown UDP packet type 0x{pkt_type:X}"),
        };

        Ok(Self {
            flags,
            session_id,
            seq,
            payload,
        })
    }
}

/// Metadata + compressed video bytes inside a reassembled video frame payload.
/// For `FRAME_KIND_KEYFRAME` / `FRAME_KIND_DIRTY_RECT`, `jpeg_data` holds JPEG bytes.
/// For `FRAME_KIND_H264_IDR` / `FRAME_KIND_H264_INTER`, `jpeg_data` holds Annex-B H.264 bitstream bytes.
#[derive(Debug, Clone)]
pub struct DecodedVideoPayload {
    pub frame_kind: u8,
    pub effective_quality: u8,
    pub capture_width: u32,
    pub capture_height: u32,
    pub encoded_width: u32,
    pub encoded_height: u32,
    pub rect_x: u16,
    pub rect_y: u16,
    pub rect_w: u16,
    pub rect_h: u16,
    pub jpeg_data: Vec<u8>,
}

pub fn encode_video_frame_payload(
    frame_kind: u8,
    effective_quality: u8,
    capture_width: u32,
    capture_height: u32,
    encoded_width: u32,
    encoded_height: u32,
    rect_x: u16,
    rect_y: u16,
    rect_w: u16,
    rect_h: u16,
    jpeg_data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(22 + jpeg_data.len());
    out.push(frame_kind);
    out.push(effective_quality);
    out.extend_from_slice(&(capture_width as u16).to_le_bytes());
    out.extend_from_slice(&(capture_height as u16).to_le_bytes());
    out.extend_from_slice(&(encoded_width as u16).to_le_bytes());
    out.extend_from_slice(&(encoded_height as u16).to_le_bytes());
    out.extend_from_slice(&rect_x.to_le_bytes());
    out.extend_from_slice(&rect_y.to_le_bytes());
    out.extend_from_slice(&rect_w.to_le_bytes());
    out.extend_from_slice(&rect_h.to_le_bytes());
    out.extend_from_slice(&(jpeg_data.len() as u32).to_le_bytes());
    out.extend_from_slice(jpeg_data);
    out
}

pub fn decode_video_frame_payload(bytes: &[u8]) -> Result<DecodedVideoPayload> {
    let mut r = WireReader::new(bytes);
    let frame_kind = r.u8()?;
    let effective_quality = r.u8()?;
    let capture_width = r.u16()? as u32;
    let capture_height = r.u16()? as u32;
    let encoded_width = r.u16()? as u32;
    let encoded_height = r.u16()? as u32;
    let rect_x = r.u16()?;
    let rect_y = r.u16()?;
    let rect_w = r.u16()?;
    let rect_h = r.u16()?;
    let jpeg_len = r.u32()? as usize;
    if jpeg_len == 0 || jpeg_len > MAX_MESSAGE_SIZE {
        bail!("invalid reassembled JPEG length: {jpeg_len}");
    }
    let jpeg_data = r.bytes(jpeg_len)?.to_vec();
    Ok(DecodedVideoPayload {
        frame_kind,
        effective_quality,
        capture_width,
        capture_height,
        encoded_width,
        encoded_height,
        rect_x,
        rect_y,
        rect_w,
        rect_h,
        jpeg_data,
    })
}

/// Splits a serialized video frame payload into MTU-safe `VideoShard` packets plus XOR FEC parity shards.
///
/// When `fec_group_size == 0`, no parity shards are generated.
/// Otherwise, every group of up to `fec_group_size` equal-sized data shards emits 1 XOR parity shard,
/// allowing single-packet loss recovery per group with 0 round-trip delay!
pub fn split_video_shards_with_fec(
    frame_bytes: &[u8],
    max_shard_bytes: usize,
    fec_group_size: u8,
) -> Vec<(u16, u16, u8, u8, Vec<u8>)> {
    let chunk_cap = max_shard_bytes.max(64);
    let data_chunks: Vec<&[u8]> = if frame_bytes.is_empty() {
        vec![&[]]
    } else {
        frame_bytes.chunks(chunk_cap).collect()
    };
    let data_shards = data_chunks.len() as u16;
    let group_sz = if fec_group_size >= 2 {
        (fec_group_size as usize)
            .max(data_chunks.len().div_ceil(u8::MAX as usize))
            .min(u8::MAX as usize)
    } else {
        0
    };
    let effective_group_u8 = group_sz as u8;

    let parity_shards: u8 = if group_sz >= 2 && !data_chunks.is_empty() {
        data_chunks.len().div_ceil(group_sz).min(u8::MAX as usize) as u8
    } else {
        0
    };

    let mut result = Vec::with_capacity(data_chunks.len() + parity_shards as usize);
    for (idx, chunk) in data_chunks.iter().enumerate() {
        result.push((
            idx as u16,
            data_shards,
            parity_shards,
            effective_group_u8,
            chunk.to_vec(),
        ));
    }

    if parity_shards > 0 {
        for g in 0..(parity_shards as usize) {
            let start = g * group_sz;
            let end = (start + group_sz).min(data_chunks.len());
            // Last data shard may be shorter than `chunk_cap`; XOR into a fixed `chunk_cap` parity
            // buffer so recovery only needs to slice the recovered last shard cleanly.
            let max_len = data_chunks[start..end]
                .iter()
                .map(|c| c.len())
                .max()
                .unwrap_or(0);
            let mut parity = vec![0u8; max_len];
            for shard in &data_chunks[start..end] {
                for (i, &b) in shard.iter().enumerate() {
                    parity[i] ^= b;
                }
            }
            result.push((
                data_shards + (g as u16),
                data_shards,
                parity_shards,
                effective_group_u8,
                parity,
            ));
        }
    }

    result
}

struct FrameAssemblySlot {
    data_shards: u16,
    fec_group_size: u8,
    received: Vec<Option<Vec<u8>>>,
    received_data_count: usize,
    parity: Vec<Option<Vec<u8>>>,
    first_seen: Instant,
    last_nack_at: Option<Instant>,
    nack_count: u8,
    completed: bool,
}

#[derive(Debug, Default)]
pub struct ReassembleStats {
    pub completed_frames: u64,
    pub abandoned_frames: u64,
    pub fec_recovered_shards: u64,
}

/// Client-side jitter-tolerant UDP video frame reassembler with XOR FEC recovery,
/// selective VideoNack fast retransmission, and 60ms grace window to favor brief pause over flicker.
pub struct FrameReassembler {
    slots: BTreeMap<u32, FrameAssemblySlot>,
    last_completed_seq: u32,
    pub stats: ReassembleStats,
}

impl Default for FrameReassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameReassembler {
    pub fn new() -> Self {
        Self {
            slots: BTreeMap::new(),
            last_completed_seq: 0,
            stats: ReassembleStats::default(),
        }
    }

    /// Returns `(frame_seq, missing_data_shard_indices)` for incomplete frames eligible for VideoNack.
    /// Triggers after 12ms (or immediately when a newer frame has arrived), retries every 20ms, max 2 NACKs.
    pub fn pending_nacks(&mut self, now: Instant) -> Vec<(u32, Vec<u16>)> {
        let newest_seq = self
            .slots
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .max(self.last_completed_seq);
        let mut out = Vec::new();
        for (&seq, slot) in self.slots.iter_mut() {
            if slot.completed || slot.received_data_count >= slot.data_shards as usize || slot.nack_count >= 2 {
                continue;
            }
            let age = now.duration_since(slot.first_seen);
            let newer_exists = seq < newest_seq;
            let first_due = slot.nack_count == 0 && (age >= Duration::from_millis(12) || newer_exists);
            let retry_due = slot.nack_count == 1
                && slot
                    .last_nack_at
                    .is_some_and(|t| now.duration_since(t) >= Duration::from_millis(20));
            if first_due || retry_due {
                let mut missing = Vec::new();
                for (i, item) in slot.received.iter().enumerate() {
                    if item.is_none() {
                        missing.push(i as u16);
                        if missing.len() >= 32 {
                            break;
                        }
                    }
                }
                if !missing.is_empty() {
                    slot.nack_count += 1;
                    slot.last_nack_at = Some(now);
                    out.push((seq, missing));
                }
            }
        }
        out
    }

    /// Inserts an incoming `VideoShard`.
    /// Returns `(Some((frame_seq, reassembled_bytes)), had_frame_gap)` when a frame finishes.
    pub fn push_shard(
        &mut self,
        frame_seq: u32,
        shard_idx: u16,
        data_shards: u16,
        parity_shards: u8,
        fec_group_size: u8,
        data: Vec<u8>,
    ) -> (Option<(u32, Vec<u8>)>, bool) {
        self.push_shard_at(
            frame_seq,
            shard_idx,
            data_shards,
            parity_shards,
            fec_group_size,
            data,
            Instant::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_shard_at(
        &mut self,
        frame_seq: u32,
        shard_idx: u16,
        data_shards: u16,
        parity_shards: u8,
        fec_group_size: u8,
        data: Vec<u8>,
        now: Instant,
    ) -> (Option<(u32, Vec<u8>)>, bool) {
        if (frame_seq <= self.last_completed_seq && !self.slots.contains_key(&frame_seq))
            || data_shards == 0
        {
            return (None, false);
        }

        let slot = self.slots.entry(frame_seq).or_insert_with(|| FrameAssemblySlot {
            data_shards,
            fec_group_size,
            received: vec![None; data_shards as usize],
            received_data_count: 0,
            parity: vec![None; parity_shards as usize],
            first_seen: now,
            last_nack_at: None,
            nack_count: 0,
            completed: false,
        });

        if slot.completed || slot.data_shards != data_shards {
            return (None, false);
        }

        if shard_idx < data_shards {
            let idx = shard_idx as usize;
            if slot.received[idx].is_none() {
                slot.received[idx] = Some(data);
                slot.received_data_count += 1;
            }
        } else {
            let p_idx = (shard_idx - data_shards) as usize;
            if p_idx < slot.parity.len() && slot.parity[p_idx].is_none() {
                slot.parity[p_idx] = Some(data);
            }
        }

        // Try XOR FEC recovery if any group is missing exactly 1 data shard.
        if slot.received_data_count < data_shards as usize && slot.fec_group_size >= 2 {
            let gsz = slot.fec_group_size as usize;
            for g in 0..(slot.parity.len()) {
                let Some(parity_buf) = slot.parity[g].as_ref() else {
                    continue;
                };
                let start = g * gsz;
                let end = (start + gsz).min(data_shards as usize);
                let mut missing_idx: Option<usize> = None;
                let mut missing_count = 0usize;
                for idx in start..end {
                    if slot.received[idx].is_none() {
                        missing_idx = Some(idx);
                        missing_count += 1;
                        if missing_count > 1 {
                            break;
                        }
                    }
                }
                if missing_count == 1 {
                    if let Some(target_idx) = missing_idx {
                        let mut recovered = parity_buf.clone();
                        for idx in start..end {
                            if idx == target_idx {
                                continue;
                            }
                            if let Some(other) = slot.received[idx].as_ref() {
                                for (i, &b) in other.iter().enumerate() {
                                    if i < recovered.len() {
                                        recovered[i] ^= b;
                                    }
                                }
                            }
                        }
                        slot.received[target_idx] = Some(recovered);
                        slot.received_data_count += 1;
                        self.stats.fec_recovered_shards += 1;
                    }
                }
            }
        }

        if slot.received_data_count == data_shards as usize {
            slot.completed = true;
            let total_bytes: usize = slot
                .received
                .iter()
                .map(|s| s.as_ref().map(|v| v.len()).unwrap_or(0))
                .sum();
            let mut full = Vec::with_capacity(total_bytes);
            for chunk in slot.received.iter().flatten() {
                full.extend_from_slice(chunk);
            }
            let expected_next = self.last_completed_seq + 1;
            let mut gap = self.last_completed_seq > 0 && frame_seq > expected_next;

            // Remove completed frame and older frames ONLY if they exceeded the 60ms grace period
            // (prevents false abandonment during brief Wi-Fi jitter / NACK recovery).
            self.slots.remove(&frame_seq);
            let old_keys: Vec<u32> = self
                .slots
                .iter()
                .filter_map(|(&k, s)| {
                    if k < frame_seq && now.duration_since(s.first_seen) >= Duration::from_millis(60) {
                        Some(k)
                    } else {
                        None
                    }
                })
                .collect();
            for k in old_keys {
                if let Some(removed) = self.slots.remove(&k) {
                    if !removed.completed {
                        self.stats.abandoned_frames += 1;
                        gap = true;
                    }
                }
            }
            // If an older frame is still within its 60ms grace window, do NOT raise a false gap yet.
            let still_waiting_older = self.slots.keys().any(|&k| k < frame_seq);
            if still_waiting_older {
                gap = false;
            }
            self.last_completed_seq = self.last_completed_seq.max(frame_seq);
            self.stats.completed_frames += 1;
            return (Some((frame_seq, full)), gap);
        }

        // Prune very stale incomplete frames (> 400ms) even if nothing newer completed yet.
        let stale: Vec<u32> = self
            .slots
            .iter()
            .filter_map(|(&seq, s)| {
                if seq != frame_seq && now.duration_since(s.first_seen) > Duration::from_millis(400) {
                    Some(seq)
                } else {
                    None
                }
            })
            .collect();
        let mut had_stale = false;
        for k in stale {
            self.slots.remove(&k);
            self.stats.abandoned_frames += 1;
            had_stale = true;
        }

        (None, had_stale)
    }
}

/// Writes a length-prefixed `UdpPacket` over a TCP stream (`[u32 LE len][packet bytes]`).
pub async fn write_framed_packet<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    pkt: &UdpPacket,
) -> Result<()> {
    let wire = pkt.encode()?;
    if wire.len() > MAX_TCP_FRAME_BYTES {
        bail!("TCP framed packet exceeds limit: {} bytes", wire.len());
    }
    let len = (wire.len() as u32).to_le_bytes();
    writer.write_all(&len).await?;
    writer.write_all(&wire).await?;
    Ok(())
}

/// Reads a length-prefixed `UdpPacket` from a TCP stream (`[u32 LE len][packet bytes]`).
pub async fn read_framed_packet<R: AsyncReadExt + Unpin>(reader: &mut R) -> Result<UdpPacket> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_TCP_FRAME_BYTES {
        bail!("invalid TCP framed packet length: {len}");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    UdpPacket::decode(&buf)
}

pub fn norm_to_u16(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65535.0).round() as u16
}

pub fn u16_to_norm(v: u16) -> f32 {
    (v as f32) / 65535.0
}

struct WireReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.buf.len() {
            bail!(
                "unexpected EOF in UDP packet at {}/{} (need {n})",
                self.pos,
                self.buf.len()
            );
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        let s = self.bytes(N)?;
        let mut arr = [0u8; N];
        arr.copy_from_slice(s);
        Ok(arr)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.fixed::<2>()?))
    }

    fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.fixed::<2>()?))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.fixed::<4>()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.fixed::<8>()?))
    }

    fn str_u16(&mut self) -> Result<String> {
        let len = self.u16()? as usize;
        let raw = self.bytes(len)?;
        Ok(String::from_utf8_lossy(raw).into_owned())
    }

    fn opt_str_u16(&mut self) -> Result<Option<String>> {
        if self.u8()? == 0 {
            Ok(None)
        } else {
            Ok(Some(self.str_u16()?))
        }
    }
}

fn write_str_u16(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let bytes = s.as_bytes();
    if bytes.len() > u16::MAX as usize {
        bail!("string exceeds u16 length: {}", bytes.len());
    }
    out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_opt_str_u16(out: &mut Vec<u8>, s: Option<&str>) -> Result<()> {
    match s {
        Some(v) => {
            out.push(1);
            write_str_u16(out, v)?;
        }
        None => out.push(0),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_config_sanitizes_bounds() {
        let cfg = StreamConfig {
            jpeg_quality: 1,
            target_fps: 200,
            scale_percent: 60,
            audio_enabled: true,
        }
        .sanitized();
        assert_eq!(cfg.jpeg_quality, 20);
        assert_eq!(cfg.target_fps, 60);
        assert_eq!(cfg.scale_percent, 50);

        let cfg2 = StreamConfig {
            jpeg_quality: 99,
            target_fps: 1,
            scale_percent: 72,
            audio_enabled: false,
        }
        .sanitized();
        assert_eq!(cfg2.jpeg_quality, 95);
        assert_eq!(cfg2.target_fps, 5);
        assert_eq!(cfg2.scale_percent, 75);
    }

    #[test]
    fn udp_compact_wire_golden_vectors_and_roundtrip() {
        let mouse_abs = UdpPacket {
            flags: 0,
            session_id: 0x1122_3344,
            seq: 7,
            payload: UdpPayload::MouseAbs {
                nx: 32768,
                ny: 16384,
            },
        };
        let encoded = mouse_abs.encode().unwrap();
        assert_eq!(encoded.len(), 14);
        assert_eq!(
            encoded,
            vec![
                0x44, 0x00, // ver=4, type=4, flags=0
                0x44, 0x33, 0x22, 0x11, // session_id LE
                0x07, 0x00, 0x00, 0x00, // seq LE
                0x00, 0x80, // nx=32768
                0x00, 0x40, // ny=16384
            ]
        );
        assert_eq!(UdpPacket::decode(&encoded).unwrap(), mouse_abs);

        let rel = UdpPacket {
            flags: 0,
            session_id: 42,
            seq: 99,
            payload: UdpPayload::MouseRel {
                deltas: vec![
                    MouseRelEntry {
                        move_seq: 98,
                        dx: -12,
                        dy: 5,
                    },
                    MouseRelEntry {
                        move_seq: 99,
                        dx: 24,
                        dy: -10,
                    },
                ],
            },
        };
        let rel_bytes = rel.encode().unwrap();
        assert_eq!(rel_bytes.len(), 10 + 1 + 2 * 8);
        assert_eq!(UdpPacket::decode(&rel_bytes).unwrap(), rel);

        let fb = UdpPacket {
            flags: 0,
            session_id: 42,
            seq: 10,
            payload: UdpPayload::Feedback {
                rtt_ms: 15,
                loss_permille: 25,
                jitter_ms: 3,
                recv_kbps: 2400,
                decoded_fps: 30,
                need_keyframe: true,
            },
        };
        let fb_bytes = fb.encode().unwrap();
        assert_eq!(fb_bytes.len(), 20);
        assert_eq!(UdpPacket::decode(&fb_bytes).unwrap(), fb);
    }

    #[test]
    fn xor_fec_recovers_missing_data_shard_per_group_and_handles_last_short_shard() {
        let mut payload = vec![0u8; 4123];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i * 131 + 17) & 0xFF) as u8;
        }
        // 4123 bytes with 512B shards = 9 data shards; fec_group_size=4 -> 3 parity shards (groups [0..4], [4..8], [8..9])
        let shards = split_video_shards_with_fec(&payload, 512, 4);
        assert_eq!(shards.len(), 9 + 3);

        // Drop shard 2 (from group 0) and shard 6 (from group 1), and deliver out of order!
        let mut reassembler = FrameReassembler::new();
        let mut recovered_bytes = None;
        for (idx, d_cnt, p_cnt, g_sz, data) in shards.into_iter().rev() {
            if idx == 2 || idx == 6 {
                continue;
            }
            if let (Some((seq, bytes)), _) = reassembler.push_shard(1, idx, d_cnt, p_cnt, g_sz, data)
            {
                assert_eq!(seq, 1);
                recovered_bytes = Some(bytes);
                break;
            }
        }
        let full = recovered_bytes.expect("FEC should have recovered both dropped shards");
        assert_eq!(&full[..payload.len()], &payload[..]);
        assert!(reassembler.stats.fec_recovered_shards >= 2);
    }

    #[test]
    fn video_frame_payload_header_roundtrip() {
        let jpeg = vec![0xFF, 0xD8, 0xAA, 0xBB, 0xFF, 0xD9];
        let packed = encode_video_frame_payload(
            FRAME_KIND_DIRTY_RECT,
            62,
            1920,
            1080,
            1920,
            1080,
            128,
            64,
            320,
            240,
            &jpeg,
        );
        let decoded = decode_video_frame_payload(&packed).unwrap();
        assert_eq!(decoded.frame_kind, FRAME_KIND_DIRTY_RECT);
        assert_eq!(decoded.effective_quality, 62);
        assert_eq!(decoded.rect_x, 128);
        assert_eq!(decoded.rect_w, 320);
        assert_eq!(decoded.jpeg_data, jpeg);
    }

    #[test]
    fn video_nack_and_clipboard_chunk_roundtrip() {
        let nack = UdpPacket {
            flags: 0,
            session_id: 9,
            seq: 3,
            payload: UdpPayload::VideoNack {
                frame_seq: 55,
                missing_shards: vec![1, 4, 7],
            },
        };
        let bytes = nack.encode().unwrap();
        assert_eq!(UdpPacket::decode(&bytes).unwrap(), nack);

        let chunk = UdpPacket {
            flags: 0,
            session_id: 9,
            seq: 4,
            payload: UdpPayload::Control(ControlCmd::ClipboardChunk {
                transfer_id: 12,
                chunk_idx: 0,
                total_chunks: 2,
                data: b"hello".to_vec(),
            }),
        };
        let cbytes = chunk.encode().unwrap();
        assert_eq!(UdpPacket::decode(&cbytes).unwrap(), chunk);
    }

    #[test]
    fn reassembler_grace_period_and_nack_avoid_abandonment() {
        let mut r = FrameReassembler::new();
        let t0 = Instant::now();
        // Frame 1 arrives with shard 0 only (missing shard 1)
        let (done1, gap1) = r.push_shard_at(1, 0, 2, 0, 0, vec![1, 2], t0);
        assert!(done1.is_none() && !gap1);

        // Frame 2 completes 5ms later (within 60ms grace period)
        let (done2, gap2) = r.push_shard_at(2, 0, 1, 0, 0, vec![9], t0 + Duration::from_millis(5));
        assert!(done2.is_some());
        assert!(!gap2, "must not flag gap while frame 1 is within 60ms grace period");
        assert_eq!(r.stats.abandoned_frames, 0);

        let nacks = r.pending_nacks(t0 + Duration::from_millis(6));
        assert_eq!(nacks, vec![(1, vec![1])]);
    }
}
