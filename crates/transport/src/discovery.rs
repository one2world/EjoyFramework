use anyhow::Result;
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

pub const UNITY_MULTICAST_GROUP: Ipv4Addr = Ipv4Addr::new(225, 0, 0, 222);
pub const UNITY_MULTICAST_PORTS: [u16; 4] = [54997, 34997, 57997, 58997];
pub const DEFAULT_DIRECT_AGENT_PORT: u16 = 56500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPlayer {
    pub ip: String,
    pub profiler_port: u16,
    pub custom_agent_port: Option<u16>,
    pub guid: u64,
    pub editor_id: u64,
    pub version: u32,
    pub id: String,
    pub package_name: Option<String>,
    pub flags: u32,
    pub debug_enabled: bool,
    pub discovery_port: u16,
}

impl DiscoveredPlayer {
    /// Parses Unity's UDP multicast announcement string:
    /// `[IP] 10.0.1.152 [Port] 55000 [Flags] 3 [Guid] 2575380029 [EditorId] 4264788666 [Version] 1048832 [Id] AndroidPlayer(Pixel):56000 [Debug] 1 [PackageName] com.game.app`
    pub fn parse_beacon(text: &str, fallback_ip: Option<String>, discovery_port: u16) -> Option<Self> {
        let mut fields: HashMap<String, String> = HashMap::new();
        let mut rest = text.trim();

        while let Some(open) = rest.find('[') {
            let after_open = &rest[open + 1..];
            let close = after_open.find(']')?;
            let key = after_open[..close].trim().to_string();
            let after_close = &after_open[close + 1..];
            let val_end = after_close.find('[').unwrap_or(after_close.len());
            let val = after_close[..val_end].trim().trim_matches('\0').to_string();
            fields.insert(key, val);
            rest = &after_close[val_end..];
        }

        let ip = fields
            .remove("IP")
            .filter(|s| !s.is_empty() && s != "0.0.0.0")
            .or(fallback_ip)?;
        let profiler_port: u16 = fields.get("Port")?.parse().ok()?;
        let custom_agent_port = fields.get("CustomPort").and_then(|p| p.parse::<u16>().ok());
        let guid = fields
            .get("Guid")
            .and_then(|g| g.parse::<u64>().ok())
            .unwrap_or(0);
        let editor_id = fields
            .get("EditorId")
            .and_then(|g| g.parse::<u64>().ok())
            .unwrap_or(0);
        let version = fields
            .get("Version")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let flags = fields
            .get("Flags")
            .and_then(|f| f.parse::<u32>().ok())
            .unwrap_or(0);
        let debug_enabled = fields
            .get("Debug")
            .map(|d| d == "1" || d.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let id = fields
            .remove("Id")
            .unwrap_or_else(|| format!("UnityPlayer({ip}:{profiler_port})"));
        let package_name = fields.remove("PackageName").filter(|s| !s.is_empty());

        Some(Self {
            ip,
            profiler_port,
            custom_agent_port,
            guid,
            editor_id,
            version,
            id,
            package_name,
            flags,
            debug_enabled,
            discovery_port,
        })
    }

    pub fn format_beacon(&self) -> String {
        let mut s = format!(
            "[IP] {} [Port] {} [Flags] {} [Guid] {} [EditorId] {} [Version] {} [Id] {} [Debug] {}",
            self.ip,
            self.profiler_port,
            self.flags,
            self.guid,
            self.editor_id,
            self.version,
            self.id,
            u8::from(self.debug_enabled),
        );
        if let Some(pkg) = &self.package_name {
            s.push_str(&format!(" [PackageName] {pkg}"));
        }
        if let Some(cp) = self.custom_agent_port {
            s.push_str(&format!(" [CustomPort] {cp}"));
        }
        s
    }
}

/// Listens on Unity's UDP multicast discovery group (`225.0.0.222`) across standard ports for `timeout`.
pub fn discover_unity_players(timeout: Duration, extra_ports: &[u16]) -> Result<Vec<DiscoveredPlayer>> {
    let mut ports: Vec<u16> = UNITY_MULTICAST_PORTS.to_vec();
    for &p in extra_ports {
        if !ports.contains(&p) {
            ports.push(p);
        }
    }

    let mut sockets: Vec<(u16, UdpSocket)> = Vec::new();
    for port in ports {
        if let Ok(sock) = bind_multicast_listener(port) {
            sockets.push((port, sock));
        }
    }

    let deadline = Instant::now() + timeout;
    let mut players_by_key: HashMap<(String, u16, u64), DiscoveredPlayer> = HashMap::new();
    let mut buf = [0u8; 2048];

    while Instant::now() < deadline {
        let mut received_any = false;
        for (port, sock) in &sockets {
            if let Ok((n, src_addr)) = sock.recv_from(&mut buf) {
                received_any = true;
                let text = String::from_utf8_lossy(&buf[..n]);
                let fallback_ip = match src_addr {
                    SocketAddr::V4(v4) => Some(v4.ip().to_string()),
                    SocketAddr::V6(v6) => Some(v6.ip().to_string()),
                };
                if let Some(p) = DiscoveredPlayer::parse_beacon(&text, fallback_ip, *port) {
                    players_by_key.insert((p.ip.clone(), p.profiler_port, p.guid), p);
                }
            }
        }
        if !received_any {
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    let mut out: Vec<DiscoveredPlayer> = players_by_key.into_values().collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn bind_multicast_listener(port: u16) -> Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = sock.set_reuse_port(true);
    sock.set_nonblocking(true)?;
    let addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
    sock.bind(&addr.into())?;
    let _ = sock.join_multicast_v4(&UNITY_MULTICAST_GROUP, &Ipv4Addr::UNSPECIFIED);
    Ok(sock.into())
}
