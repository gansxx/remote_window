pub mod direct;
pub mod relay;
pub mod udp;

use std::future::Future;
use std::pin::Pin;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    DirectUdp {
        addr: String,
    },
    DirectTcp {
        addr: String,
    },
    /// Reserved for future public relay / rendezvous server support.
    Relay {
        server_addr: String,
        room_id: String,
        token: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenMode {
    DirectUdp { bind_addr: String },
    Relay(relay::RelayConfig),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkInfo {
    pub mode_label: String,
    pub local_addr: String,
    pub peer_addr: String,
}

pub fn classify_link_type(peer_ip: &str, is_relay: bool) -> String {
    classify_link_type_with_proto(peer_ip, is_relay, "UDP")
}

pub fn classify_link_type_with_proto(peer_ip: &str, is_relay: bool, proto: &str) -> String {
    if is_relay {
        return format!("公网中继 (Relay {proto})");
    }
    let ip_str = peer_ip
        .split(':')
        .next()
        .unwrap_or(peer_ip)
        .trim_matches(|c| c == '[' || c == ']');
    if let Ok(ip) = ip_str.parse::<std::net::IpAddr>() {
        if ip.is_loopback() {
            return format!("本机回环 (Loopback {proto})");
        }
        if let std::net::IpAddr::V4(v4) = ip {
            let [a, b, _, _] = v4.octets();
            if a == 100 && (64..=127).contains(&b) {
                return format!("Tailscale / 虚拟专网 ({proto})");
            }
            if a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b)) {
                return format!("局域网直连 (LAN Direct {proto})");
            }
        }
    }
    format!("公网直连 (Direct {proto})")
}

pub trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T> AsyncStream for T where T: AsyncRead + AsyncWrite + Unpin + Send + 'static {}

pub struct SessionStream {
    pub stream: Box<dyn AsyncStream>,
    pub peer_desc: String,
    pub link_info: LinkInfo,
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("network I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid endpoint: {0}")]
    InvalidEndpoint(String),
    #[error("relay transport not configured: {0}")]
    RelayNotConfigured(String),
}

pub trait TransportConnector: Send + Sync {
    fn connect(&self, endpoint: &Endpoint) -> BoxFuture<'_, Result<SessionStream, TransportError>>;
}

pub trait TransportListener: Send + Sync {
    fn accept(&self) -> BoxFuture<'_, Result<SessionStream, TransportError>>;
    fn local_desc(&self) -> String;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_type_classification() {
        assert!(classify_link_type("127.0.0.1:33990", false).contains("Loopback UDP"));
        assert!(classify_link_type("192.168.31.2:33990", false).contains("LAN Direct UDP"));
        assert!(classify_link_type("100.73.127.44:33990", false).contains("Tailscale"));
        assert!(classify_link_type("8.8.8.8:33990", false).contains("Direct UDP"));
        assert!(classify_link_type("192.168.31.2:33990", true).contains("Relay UDP"));
    }
}
