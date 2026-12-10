pub mod direct;
pub mod relay;

use std::future::Future;
use std::pin::Pin;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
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
    DirectTcp { bind_addr: String },
    Relay(relay::RelayConfig),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkInfo {
    pub mode_label: String,
    pub local_addr: String,
    pub peer_addr: String,
}

pub fn classify_link_type(peer_ip: &str, is_relay: bool) -> String {
    if is_relay {
        return "公网中继 (Relay)".to_string();
    }
    let ip_str = peer_ip
        .split(':')
        .next()
        .unwrap_or(peer_ip)
        .trim_matches(|c| c == '[' || c == ']');
    if let Ok(ip) = ip_str.parse::<std::net::IpAddr>() {
        if ip.is_loopback() {
            return "本机回环 / 隧道 (Loopback)".to_string();
        }
        if let std::net::IpAddr::V4(v4) = ip {
            let [a, b, _, _] = v4.octets();
            if a == 100 && (64..=127).contains(&b) {
                return "Tailscale / 虚拟专网".to_string();
            }
            if a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b)) {
                return "局域网直连 (LAN Direct TCP)".to_string();
            }
        }
    }
    "公网直连 (Direct TCP)".to_string()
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

/// Connects to either a direct TCP endpoint or a relay endpoint.
pub async fn connect_endpoint(endpoint: &Endpoint) -> Result<SessionStream, TransportError> {
    match endpoint {
        Endpoint::DirectTcp { .. } => direct::DirectTcpConnector.connect(endpoint).await,
        Endpoint::Relay {
            server_addr,
            room_id,
            token,
        } => {
            let connector = relay::RelayConnector::new(relay::RelayConfig {
                server_addr: server_addr.clone(),
                room_id: room_id.clone(),
                token: token.clone(),
            });
            connector.connect(endpoint).await
        }
    }
}

/// Binds a listener for either direct TCP or future relay mode.
pub async fn bind_listener(mode: ListenMode) -> Result<Box<dyn TransportListener>, TransportError> {
    match mode {
        ListenMode::DirectTcp { bind_addr } => {
            let listener = direct::DirectTcpListener::bind(&bind_addr).await?;
            Ok(Box::new(listener))
        }
        ListenMode::Relay(cfg) => {
            let listener = relay::RelayListener::bind(cfg).await?;
            Ok(Box::new(listener))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_returns_not_configured_error() {
        let ep = Endpoint::Relay {
            server_addr: "relay.example.com:443".into(),
            room_id: "123456".into(),
            token: None,
        };
        let err = connect_endpoint(&ep).await.err().unwrap();
        assert!(matches!(err, TransportError::RelayNotConfigured(_)));
    }

    #[test]
    fn link_type_classification() {
        assert!(classify_link_type("127.0.0.1:33990", false).contains("Loopback"));
        assert!(classify_link_type("192.168.31.2:33990", false).contains("LAN"));
        assert!(classify_link_type("100.73.127.44:33990", false).contains("Tailscale"));
        assert!(classify_link_type("8.8.8.8:33990", false).contains("Direct"));
        assert!(classify_link_type("192.168.31.2:33990", true).contains("Relay"));
    }
}
