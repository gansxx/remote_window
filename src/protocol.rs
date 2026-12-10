use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTOCOL_VERSION: u16 = 3;
pub const DEFAULT_PORT: u16 = 33990;
pub const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Normalized coordinates in `[0.0, 1.0]`.
    MouseMove { x: f32, y: f32 },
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientMessage {
    AuthResponse {
        protocol_version: u16,
        auth_kind: AuthKind,
        client_id: String,
        client_name: String,
        response: [u8; 32],
        initial_config: StreamConfig,
    },
    UpdateConfig(StreamConfig),
    Input(InputEvent),
    Ping {
        seq: u64,
        timestamp_ms: u64,
    },
    Disconnect,
    SetPrivacyScreen(bool),
    LockRemoteWorkstation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerMessage {
    AuthChallenge {
        protocol_version: u16,
        nonce: [u8; 32],
        host_name: String,
        screen_width: u32,
        screen_height: u32,
    },
    AuthResult {
        ok: bool,
        reason: Option<String>,
        issued_trust_token: Option<String>,
    },
    VideoFrame {
        seq: u64,
        capture_width: u32,
        capture_height: u32,
        encoded_width: u32,
        encoded_height: u32,
        jpeg_data: Vec<u8>,
    },
    AudioFrame {
        seq: u64,
        sample_rate: u32,
        channels: u16,
        pcm_i16_le: Vec<u8>,
    },
    Pong {
        seq: u64,
        timestamp_ms: u64,
    },
    Notice(String),
    PrivacyScreenState(bool),
}

/// Serializes and writes a length-prefixed (`u32` big-endian) bincode message,
/// returning the total number of framed wire bytes written (`4 + payload.len()`).
pub async fn write_message_counted<W, T>(writer: &mut W, msg: &T) -> Result<usize>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = bincode::serialize(msg).context("serialize protocol message")?;
    if payload.is_empty() || payload.len() > MAX_MESSAGE_SIZE {
        bail!("message length {} out of bounds", payload.len());
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    writer
        .write_all(&len_bytes)
        .await
        .context("write frame length")?;
    writer
        .write_all(&payload)
        .await
        .context("write frame payload")?;
    writer.flush().await.context("flush frame")?;
    Ok(4 + payload.len())
}

pub async fn write_message<W, T>(writer: &mut W, msg: &T) -> Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let _ = write_message_counted(writer, msg).await?;
    Ok(())
}

/// Reads and deserializes a length-prefixed (`u32` big-endian) bincode message,
/// returning `(message, total_wire_bytes)`.
pub async fn read_message_counted<R, T>(reader: &mut R) -> Result<(T, usize)>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .await
        .context("read frame length")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_MESSAGE_SIZE {
        bail!("invalid incoming frame length: {len}");
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .await
        .context("read frame payload")?;
    let msg = bincode::deserialize(&payload).context("deserialize protocol message")?;
    Ok((msg, 4 + len))
}

pub async fn read_message<R, T>(reader: &mut R) -> Result<T>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let (msg, _) = read_message_counted(reader).await?;
    Ok(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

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

    #[tokio::test]
    async fn framing_roundtrip_client_and_server() {
        let (mut tx, mut rx) = duplex(8192);
        let msg = ClientMessage::Input(InputEvent::MouseMove { x: 0.25, y: 0.75 });
        let written = write_message_counted(&mut tx, &msg).await.unwrap();
        let (decoded, read_bytes): (ClientMessage, usize) =
            read_message_counted(&mut rx).await.unwrap();
        assert_eq!(written, read_bytes);
        match decoded {
            ClientMessage::Input(InputEvent::MouseMove { x, y }) => {
                assert!((x - 0.25).abs() < 1e-6);
                assert!((y - 0.75).abs() < 1e-6);
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[tokio::test]
    async fn framing_rejects_oversized_or_zero_length() {
        let (mut tx, mut rx) = duplex(64);
        tx.write_all(&0u32.to_be_bytes()).await.unwrap();
        assert!(read_message::<_, ClientMessage>(&mut rx).await.is_err());

        let (mut tx2, mut rx2) = duplex(64);
        let too_big = (MAX_MESSAGE_SIZE as u32) + 1;
        tx2.write_all(&too_big.to_be_bytes()).await.unwrap();
        assert!(read_message::<_, ClientMessage>(&mut rx2).await.is_err());
    }

    #[test]
    fn bincode_golden_vectors_match_android_wire_spec() {
        let privacy_on = bincode::serialize(&ClientMessage::SetPrivacyScreen(true)).unwrap();
        assert_eq!(privacy_on, vec![5, 0, 0, 0, 1]);

        let lock_ws = bincode::serialize(&ClientMessage::LockRemoteWorkstation).unwrap();
        assert_eq!(lock_ws, vec![6, 0, 0, 0]);

        let ping = bincode::serialize(&ClientMessage::Ping {
            seq: 1,
            timestamp_ms: 2,
        })
        .unwrap();
        assert_eq!(
            ping,
            vec![
                3, 0, 0, 0, // variant 3
                1, 0, 0, 0, 0, 0, 0, 0, // seq=1 u64 LE
                2, 0, 0, 0, 0, 0, 0, 0, // ts=2 u64 LE
            ]
        );

        let server_privacy = bincode::serialize(&ServerMessage::PrivacyScreenState(true)).unwrap();
        assert_eq!(server_privacy, vec![6, 0, 0, 0, 1]);
    }
}
