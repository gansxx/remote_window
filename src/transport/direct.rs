use super::{
    classify_link_type, BoxFuture, Endpoint, LinkInfo, SessionStream, TransportConnector,
    TransportError, TransportListener,
};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use tokio::net::{TcpListener, TcpStream};

pub struct DirectTcpConnector;

impl TransportConnector for DirectTcpConnector {
    fn connect(&self, endpoint: &Endpoint) -> BoxFuture<'_, Result<SessionStream, TransportError>> {
        let endpoint = endpoint.clone();
        Box::pin(async move {
            let addr = match endpoint {
                Endpoint::DirectUdp { addr } | Endpoint::DirectTcp { addr } => addr,
                Endpoint::Relay { .. } => {
                    return Err(TransportError::InvalidEndpoint(
                        "DirectTcpConnector requires DirectUdp or DirectTcp endpoint".into(),
                    ))
                }
            };
            let trimmed = addr.trim();
            if trimmed.is_empty() {
                return Err(TransportError::InvalidEndpoint(
                    "目标地址不能为空".into(),
                ));
            }
            let stream = TcpStream::connect(trimmed).await?;
            let _ = stream.set_nodelay(true);
            let local_addr = stream
                .local_addr()
                .map(|a| a.to_string())
                .unwrap_or_default();
            let peer_addr = stream
                .peer_addr()
                .map(|p| p.to_string())
                .unwrap_or_else(|_| trimmed.to_string());
            let mode_label = classify_link_type(&peer_addr, false);
            Ok(SessionStream {
                stream: Box::new(stream),
                peer_desc: peer_addr.clone(),
                link_info: LinkInfo {
                    mode_label,
                    local_addr,
                    peer_addr,
                },
            })
        })
    }
}

pub struct DirectTcpListener {
    listener: TcpListener,
    local_addr: SocketAddr,
}

impl DirectTcpListener {
    pub async fn bind(bind_addr: &str) -> Result<Self, TransportError> {
        let listener = TcpListener::bind(bind_addr).await?;
        let local_addr = listener.local_addr()?;
        Ok(Self {
            listener,
            local_addr,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_addr.port()
    }
}

impl TransportListener for DirectTcpListener {
    fn accept(&self) -> BoxFuture<'_, Result<SessionStream, TransportError>> {
        Box::pin(async move {
            let (stream, addr) = self.listener.accept().await?;
            let _ = stream.set_nodelay(true);
            let local_addr = stream
                .local_addr()
                .map(|a| a.to_string())
                .unwrap_or_else(|_| self.local_addr.to_string());
            let peer_addr = addr.to_string();
            let mode_label = classify_link_type(&peer_addr, false);
            Ok(SessionStream {
                stream: Box::new(stream),
                peer_desc: peer_addr.clone(),
                link_info: LinkInfo {
                    mode_label,
                    local_addr,
                    peer_addr,
                },
            })
        })
    }

    fn local_desc(&self) -> String {
        self.local_addr.to_string()
    }
}

/// Discovers all active non-loopback IPv4 addresses, prioritizing physical LAN (`192.168.*`, `10.*`)
/// before virtual interfaces (`172.16..31.*`, `100.64..127.*`).
pub fn discover_local_ipv4s() -> Vec<String> {
    let mut found: Vec<Ipv4Addr> = Vec::new();

    #[cfg(windows)]
    {
        use windows::Win32::NetworkManagement::IpHelper::{GetIpAddrTable, MIB_IPADDRTABLE};
        unsafe {
            let mut size = 0u32;
            let _ = GetIpAddrTable(None, &mut size, false);
            if size > 0 {
                let mut buf = vec![0u8; size as usize];
                let table_ptr = buf.as_mut_ptr() as *mut MIB_IPADDRTABLE;
                if GetIpAddrTable(Some(table_ptr), &mut size, false) == 0 {
                    let count = (*table_ptr).dwNumEntries as usize;
                    let rows =
                        std::slice::from_raw_parts((*table_ptr).table.as_ptr(), count);
                    for row in rows {
                        let ip = Ipv4Addr::from(row.dwAddr.to_ne_bytes());
                        if !ip.is_loopback()
                            && !ip.is_unspecified()
                            && !ip.is_link_local()
                            && !found.contains(&ip)
                        {
                            found.push(ip);
                        }
                    }
                }
            }
        }
    }

    if found.is_empty() {
        for probe in ["8.8.8.8:80", "192.0.2.1:80", "10.255.255.254:80"] {
            if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
                if sock.connect(probe).is_ok() {
                    if let Ok(local) = sock.local_addr() {
                        if let std::net::IpAddr::V4(v4) = local.ip() {
                            if !v4.is_loopback() && !v4.is_unspecified() && !found.contains(&v4) {
                                found.push(v4);
                            }
                        }
                    }
                }
            }
        }
    }

    found.sort_by_key(|ip| {
        let [a, b, _, _] = ip.octets();
        if a == 192 && b == 168 {
            0
        } else if a == 10 {
            1
        } else if a == 172 && (16..=31).contains(&b) {
            2
        } else if a == 100 && (64..=127).contains(&b) {
            3
        } else {
            4
        }
    });

    if found.is_empty() {
        vec!["127.0.0.1".to_string()]
    } else {
        found.into_iter().map(|ip| ip.to_string()).collect()
    }
}
