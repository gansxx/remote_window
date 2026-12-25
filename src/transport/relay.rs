use super::{
    BoxFuture, Endpoint, SessionStream, TransportConnector, TransportError, TransportListener,
};

/// Reserved configuration for connecting through a future public relay / rendezvous server.
///
/// Planned relay architecture:
/// 1. Host opens a control TCP/TLS stream to `server_addr`, sends `RelayHello { role: Host, room_id, token }`.
/// 2. Client connects to `server_addr`, sends `RelayHello { role: Client, room_id, token }`.
/// 3. Once the relay pairs both sides and replies `RelayReady`, the socket upgrades directly
///    into a transparent `SessionStream`, requiring zero changes in `protocol`, `host`, or `client`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayConfig {
    pub server_addr: String,
    pub room_id: String,
    pub token: Option<String>,
}

pub struct RelayConnector {
    config: RelayConfig,
}

impl RelayConnector {
    pub fn new(config: RelayConfig) -> Self {
        Self { config }
    }
}

impl TransportConnector for RelayConnector {
    fn connect(&self, endpoint: &Endpoint) -> BoxFuture<'_, Result<SessionStream, TransportError>> {
        let endpoint = endpoint.clone();
        let cfg = self.config.clone();
        Box::pin(async move {
            let (server_addr, room_id) = match endpoint {
                Endpoint::Relay {
                    server_addr,
                    room_id,
                    ..
                } => (server_addr, room_id),
                Endpoint::DirectUdp { .. } | Endpoint::DirectTcp { .. } => {
                    (cfg.server_addr, cfg.room_id)
                }
            };
            if server_addr.trim().is_empty() || room_id.trim().is_empty() {
                return Err(TransportError::InvalidEndpoint(
                    "中继服务器地址和房间连接码不能为空".into(),
                ));
            }
            Err(TransportError::RelayNotConfigured(format!(
                "公网中继模式已预留架构（目标中继: {server_addr}, 连接码: {room_id}），当前版本请先使用局域网直连。"
            )))
        })
    }
}

pub struct RelayListener {
    config: RelayConfig,
}

impl RelayListener {
    pub async fn bind(config: RelayConfig) -> Result<Self, TransportError> {
        if config.server_addr.trim().is_empty() || config.room_id.trim().is_empty() {
            return Err(TransportError::InvalidEndpoint(
                "中继服务器地址和房间连接码不能为空".into(),
            ));
        }
        Err(TransportError::RelayNotConfigured(format!(
            "公网中继监听已预留架构（中继: {}, 房间: {}），当前版本请使用局域网直连。",
            config.server_addr, config.room_id
        )))
    }
}

impl TransportListener for RelayListener {
    fn accept(&self) -> BoxFuture<'_, Result<SessionStream, TransportError>> {
        let addr = self.config.server_addr.clone();
        Box::pin(async move {
            Err(TransportError::RelayNotConfigured(format!(
                "中继服务器 {addr} 尚未实现接入握手"
            )))
        })
    }

    fn local_desc(&self) -> String {
        format!("relay://{}#{}", self.config.server_addr, self.config.room_id)
    }
}
