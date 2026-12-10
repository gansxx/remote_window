use crate::protocol::{UdpPacket, UdpPayload, PROTOCOL_VERSION};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

#[cfg(windows)]
pub fn configure_udp_socket_buffers(socket: &UdpSocket, buf_bytes: i32) {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{
        setsockopt, WSAIoctl, SIO_UDP_CONNRESET, SOCKET, SOL_SOCKET, SO_RCVBUF, SO_SNDBUF,
    };

    let raw = SOCKET(socket.as_raw_socket() as usize);
    let val_bytes = buf_bytes.to_ne_bytes();
    let disable_connreset: u32 = 0;
    let mut bytes_returned: u32 = 0;
    unsafe {
        let _ = setsockopt(raw, SOL_SOCKET, SO_RCVBUF, Some(&val_bytes));
        let _ = setsockopt(raw, SOL_SOCKET, SO_SNDBUF, Some(&val_bytes));
        let _ = WSAIoctl(
            raw,
            SIO_UDP_CONNRESET,
            Some(&disable_connreset as *const u32 as *const _),
            std::mem::size_of::<u32>() as u32,
            None,
            0,
            &mut bytes_returned,
            None,
            None,
        );
    }
}

#[cfg(not(windows))]
pub fn configure_udp_socket_buffers(_socket: &UdpSocket, _buf_bytes: i32) {}

/// Sends a lightweight UDP v4 `AuthHello { probe_only: true }` packet and measures
/// RTT until `AuthChallenge` arrives, without occupying the host's active session slot.
pub async fn probe_udp_host(addr: &str, timeout: Duration) -> Option<u64> {
    let target = addr.trim();
    if target.is_empty() {
        return None;
    }
    let bind_addr = if target.starts_with('[') || target.contains("::") {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = UdpSocket::bind(bind_addr).await.ok()?;
    configure_udp_socket_buffers(&sock, 65536);
    let resolved: SocketAddr = tokio::net::lookup_host(target).await.ok()?.next()?;
    sock.connect(resolved).await.ok()?;

    let pkt = UdpPacket {
        flags: 0,
        session_id: 0,
        seq: 1,
        payload: UdpPayload::AuthHello {
            proto_ver: PROTOCOL_VERSION,
            probe_only: true,
            client_nonce: [0x50, 0x52, 0x4F, 0x42, 0x45, 0, 0, 1],
        },
    };
    let wire = pkt.encode().ok()?;
    let start = Instant::now();
    sock.send(&wire).await.ok()?;

    let mut buf = [0u8; 1500];
    let recv_res = tokio::time::timeout(timeout, sock.recv(&mut buf)).await.ok()?.ok()?;
    let decoded = UdpPacket::decode(&buf[..recv_res]).ok()?;
    if matches!(decoded.payload, UdpPayload::AuthChallenge { .. }) {
        Some(start.elapsed().as_millis() as u64)
    } else {
        None
    }
}
