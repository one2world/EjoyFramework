use crate::discovery::discover_unity_players;
use crate::usb::{discover_usb_unity_targets, setup_ios_iproxy_tunnel, UsbPlatform, IOS_CANDIDATE_PORTS};
use anyhow::{anyhow, bail, Context, Result};
use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;
use uuid::Uuid;

/// Native Unity C++ `GeneralConnection` 24-byte packet magic (`SendMessage` / `ReceiveMessage` in Unity 2021..6000.6+).
pub const GENERAL_CONNECTION_MAGIC: u32 = 0x67A5_4E8F;

/// Shared `GeneralConnection` graceful disconnect GUID (`kMessageDisconnect`).
pub const UNITY_GUID_DISCONNECT: &str = "39a5e246516546efaedb6853f6e27b31";

/// Official Unity C++ `MemorySnapshotManager` message GUIDs (32-hex `UnityGUID` format):
pub const UNITY_GUID_SNAPSHOT_REQUEST: &str = "4b9386de901a4ae2bb70084edca4c7f4";
pub const UNITY_GUID_SNAPSHOT_DATA_BEGIN: &str = "c626f85c1d3492369e59250f015f8129";
pub const UNITY_GUID_SNAPSHOT_DATA_CHUNK: &str = "edcadf462a69df81547ff4f30a52530c";
pub const UNITY_GUID_SNAPSHOT_DATA_END: &str = "80491b35c7645ea780edbe7c1d834138";
pub const UNITY_GUID_SNAPSHOT_TERMINATE: &str = "249d2ef8bbc643e1808e45b25a5418b8";

/// Official Unity C++ `ObjectMemoryProfiler` ("Take Sample") message GUIDs:
pub const UNITY_GUID_OBJECT_MEMORY_REQUEST: &str = "14473694eb0a4963870aaab63efb7507";
pub const UNITY_GUID_OBJECT_MEMORY_DATA: &str = "8584ee18ea264718873cd92b109a0761";

/// Official Unity C++ `ProfilerConnection` CPU / Frame / Subsystem Profiler message GUIDs:
pub const UNITY_GUID_PROFILER_PLAYER_INFO: &str = "94d3ae57ca4b4ed98408b827f180853d";
pub const UNITY_GUID_PROFILER_DATA: &str = "c58d77184f4b4b59b3fffc6f800ae10e";
pub const UNITY_GUID_PROFILER_ENABLE_CAPTURE: &str = "2257466d0e0e47da89826cf04e68135c";
pub const UNITY_GUID_PROFILER_SET_DEEP_PROFILER: &str = "bf0c550cd24d498cbb28380a8467622d";
pub const UNITY_GUID_PROFILER_SET_MEMORY_RECORD_MODE: &str = "c48d097f8fea463494b8f08b0b55d05a";
pub const UNITY_GUID_PROFILER_SET_AUDIO_CAPTURE: &str = "1e792ecb5c9f4a8381d0d03528b6ae7b";
pub const UNITY_GUID_PROFILER_QUERY_CALLEES: &str = "d8f38a5539cc4b608792c273efe6a969";
pub const UNITY_GUID_PROFILER_FUNCTIONS_DATA: &str = "e2acb618e8c8465a901eb7b6f667cc41";
pub const UNITY_GUID_PROFILER_SET_MARKER_FILTERING: &str = "18207525e148469ea059ec2cdfb026a5";
pub const UNITY_GUID_PROFILER_SET_ENABLED_CATEGORIES: &str = "77a4016e6b86420b8ede43de4e66a3f5";
pub const UNITY_GUID_PROFILER_SCREENSHOT_FRAMES: &str = "cd27897aba2b4887acf65273c555a699";

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Encodes a 32-hex-character string (hyphens optional) into Unity C++ `UnityGUID` wire bytes
/// matching `StringToGUID` (`byte[i] = (hex(c[2*i+1]) << 4) | hex(c[2*i])` — low nibble first!).
pub fn string_to_unity_guid(s: &str) -> Option<[u8; 16]> {
    let hex_bytes: Vec<u8> = s.bytes().filter(|&b| b != b'-').collect();
    if hex_bytes.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        let lo = hex_nibble(hex_bytes[2 * i])?;
        let hi = hex_nibble(hex_bytes[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

/// Converts Unity C++ `UnityGUID` wire bytes back to Unity's canonical 32-char lowercase hex string.
pub fn unity_guid_to_string(guid: &[u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for &b in guid {
        let lo = (b & 0x0F) as usize;
        let hi = (b >> 4) as usize;
        s.push(HEX[lo] as char);
        s.push(HEX[hi] as char);
    }
    s
}

/// Converts a standard UUID into .NET `System.Guid.ToByteArray()` mixed-endian layout
/// (`Data1: u32 LE, Data2: u16 LE, Data3: u16 LE, Data4: [u8; 8] BE`).
pub fn uuid_to_dotnet_guid_bytes(uuid: Uuid) -> [u8; 16] {
    let b = uuid.as_bytes();
    [
        b[3], b[2], b[1], b[0], // Data1 LE
        b[5], b[4], // Data2 LE
        b[7], b[6], // Data3 LE
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
    ]
}

pub fn dotnet_guid_bytes_to_uuid(g: &[u8; 16]) -> Uuid {
    Uuid::from_bytes([
        g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13],
        g[14], g[15],
    ])
}

/// Writes a 24-byte header + payload packet using Unity's C++ `GeneralConnection::SendMessage` framing.
pub fn write_general_connection_message(
    stream: &mut impl Write,
    unity_guid: &[u8; 16],
    payload: &[u8],
) -> io::Result<()> {
    stream.write_u32::<LittleEndian>(GENERAL_CONNECTION_MAGIC)?;
    stream.write_all(unity_guid)?;
    stream.write_u32::<LittleEndian>(payload.len() as u32)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()
}

/// Reads a single 24-byte header + payload packet from Unity's C++ `GeneralConnection` TCP stream.
pub fn read_general_connection_message(stream: &mut impl Read) -> io::Result<([u8; 16], Vec<u8>)> {
    let magic = stream.read_u32::<LittleEndian>()?;
    if magic != GENERAL_CONNECTION_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Invalid Unity GeneralConnection magic: expected 0x{GENERAL_CONNECTION_MAGIC:08X}, got 0x{magic:08X} (ensure the target is a Unity Development Build with Autoconnect Profiler / PlayerConnection enabled)"
            ),
        ));
    }
    let mut guid = [0u8; 16];
    stream.read_exact(&mut guid)?;
    let len = stream.read_u32::<LittleEndian>()? as usize;
    if len > 0x2000_0000 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Oversized GeneralConnection payload: {len} bytes"),
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((guid, payload))
}

/// Unsolicited `kProfilerPlayerInfoMessage` sent by Unity Player immediately upon `GeneralConnection` TCP accept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilerPlayerInfo {
    pub info_version: u32,
    pub raw_payload: Vec<u8>,
}

impl ProfilerPlayerInfo {
    pub fn parse(payload: &[u8]) -> Option<Self> {
        if payload.len() < 4 {
            return None;
        }
        let info_version = u32::from_le_bytes(payload[0..4].try_into().ok()?);
        Some(Self {
            info_version,
            raw_payload: payload.to_vec(),
        })
    }
}

/// Multiplexed client session over Unity's native `GeneralConnection` (`PlayerConnection` / `EditorConnection`).
/// Shared across Memory Snapshot (`MemorySnapshotManager`), Unity Object Memory (`ObjectMemoryProfiler`),
/// and CPU / Frame Profiler (`ProfilerConnection` `PD3U` stream).
pub struct UnityGeneralConnection<S> {
    stream: S,
    player_info_guid: [u8; 16],
    disconnect_guid: [u8; 16],
    pub player_info: Option<ProfilerPlayerInfo>,
    pub rx_bytes: usize,
    pub tx_bytes: usize,
}

impl<S: Read + Write> UnityGeneralConnection<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            player_info_guid: string_to_unity_guid(UNITY_GUID_PROFILER_PLAYER_INFO).unwrap(),
            disconnect_guid: string_to_unity_guid(UNITY_GUID_DISCONNECT).unwrap(),
            player_info: None,
            rx_bytes: 0,
            tx_bytes: 0,
        }
    }

    pub fn into_inner(self) -> S {
        self.stream
    }

    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.stream
    }

    pub fn send_raw(&mut self, guid: &[u8; 16], payload: &[u8]) -> io::Result<()> {
        write_general_connection_message(&mut self.stream, guid, payload)?;
        self.tx_bytes += 24 + payload.len();
        Ok(())
    }

    pub fn send_guid(&mut self, guid_hex: &str, payload: &[u8]) -> io::Result<()> {
        let guid = string_to_unity_guid(guid_hex).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid 32-hex UnityGUID: {guid_hex}"),
            )
        })?;
        self.send_raw(&guid, payload)
    }

    pub fn send_u32(&mut self, guid_hex: &str, value: u32) -> io::Result<()> {
        self.send_guid(guid_hex, &value.to_le_bytes())
    }

    /// Reads one `GeneralConnection` frame, recording `kProfilerPlayerInfoMessage` if encountered.
    pub fn recv_raw(&mut self) -> io::Result<([u8; 16], Vec<u8>)> {
        let (guid, payload) = read_general_connection_message(&mut self.stream)?;
        self.rx_bytes += 24 + payload.len();
        if guid == self.player_info_guid {
            self.player_info = ProfilerPlayerInfo::parse(&payload);
        }
        Ok((guid, payload))
    }

    /// For captures that must finish within the original PlayerInfo session.
    pub(crate) fn recv_in_session(&mut self) -> io::Result<([u8; 16], Vec<u8>)> {
        let (guid, payload) = self.recv_raw()?;
        if guid == self.disconnect_guid || guid == self.player_info_guid {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Unity Player disconnected or restarted its handshake",
            ));
        }
        Ok((guid, payload))
    }

    /// Reads the next non-`kProfilerPlayerInfoMessage` frame from the multiplexed connection.
    pub fn recv_next(&mut self) -> io::Result<([u8; 16], Vec<u8>)> {
        loop {
            let (guid, payload) = self.recv_raw()?;
            if guid == self.player_info_guid {
                continue;
            }
            return Ok((guid, payload));
        }
    }

    /// Gracefully releases `m_ConnectedProfiler` on the remote Unity Player.
    pub fn disconnect(&mut self) -> io::Result<()> {
        let guid = self.disconnect_guid;
        self.send_raw(&guid, &[])
    }
}

/// Unified target endpoint specification shared by Memory Snapshot, ObjectMemory, and CPU Profiler tools.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetEndpoint {
    /// Explicit `<ip>:<port>` TCP endpoint (LAN Wi-Fi, localhost Editor/Player, or pre-forwarded port).
    Tcp(SocketAddr),
    /// Auto-detect any USB-connected Unity Player (tries Android ADB first, then iOS `iproxy`).
    UsbAuto { serial: Option<String> },
    /// Connect to an Android Unity Player via `adb forward` (`@Unity-<pkg>`).
    AndroidUsb {
        serial: Option<String>,
        package_or_socket: Option<String>,
    },
    /// Connect to an iOS Unity Player via `iproxy` (`usbmuxd`, probing `55000..` when `remote_port` is `None`).
    IosUsb {
        udid: Option<String>,
        remote_port: Option<u16>,
    },
    /// Auto-discover the first Unity Player over LAN UDP multicast (`225.0.0.222`).
    LanAuto { timeout: Duration },
}

/// Transport stream abstraction unifying TCP sockets (Wi-Fi, Android ADB `127.0.0.1:5037` `localabstract`,
/// Windows `usbmuxd` `127.0.0.1:27015`) and Unix domain sockets (`/var/run/usbmuxd` on macOS/Linux).
pub enum UnityTransportStream {
    Tcp(TcpStream),
    Usbmux(crate::usb::UsbmuxSocket),
}

impl Read for UnityTransportStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            Self::Usbmux(s) => s.read(buf),
        }
    }
}

impl Write for UnityTransportStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            Self::Usbmux(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            Self::Usbmux(s) => s.flush(),
        }
    }
}

fn open_configured_tcp(addr: SocketAddr, read_timeout: Duration) -> Result<UnityTransportStream> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
        .with_context(|| format!("Failed to connect to Unity target at {addr}"))?;
    stream.set_read_timeout(Some(read_timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    stream.set_nodelay(true)?;
    Ok(UnityTransportStream::Tcp(stream))
}

/// Resolves `endpoint` via Unity's native cross-platform transports (`GeneralConnection` over TCP,
/// Android ADB `127.0.0.1:5037` `localabstract:Unity-*`, or Apple `usbmuxd`) and runs `session_fn`.
pub fn connect_to_unity_target<T, F>(
    endpoint: &TargetEndpoint,
    read_timeout: Duration,
    mut session_fn: F,
) -> Result<(String, T)>
where
    F: FnMut(SocketAddr, UnityTransportStream, &str) -> Result<T>,
{
    match endpoint {
        TargetEndpoint::Tcp(addr) => {
            let desc = format!("tcp://{addr}");
            let stream = open_configured_tcp(*addr, read_timeout)?;
            let out = session_fn(*addr, stream, &desc)?;
            Ok((desc, out))
        }
        TargetEndpoint::AndroidUsb {
            serial,
            package_or_socket,
        } => {
            let (tcp_stream, desc) = crate::usb::adb_connect_unity_player(
                serial.as_deref(),
                package_or_socket.as_deref(),
                read_timeout,
            )?;
            let pseudo_addr = tcp_stream
                .peer_addr()
                .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], 5037)));
            let out = session_fn(pseudo_addr, UnityTransportStream::Tcp(tcp_stream), &desc)?;
            Ok((desc, out))
        }
        TargetEndpoint::IosUsb { udid, remote_port } => {
            use crate::usb::{usbmuxd_connect, UsbmuxConnectError};

            let ports: Vec<u16> = match remote_port {
                Some(p) => vec![*p],
                None => IOS_CANDIDATE_PORTS.to_vec(),
            };
            let mut last_err: Option<String> = None;
            for rport in &ports {
                let probe_timeout = if ports.len() > 1 {
                    read_timeout.min(Duration::from_secs(15))
                } else {
                    read_timeout
                };

                match usbmuxd_connect(udid.as_deref(), *rport, probe_timeout) {
                    Ok((mux_sock, desc)) => {
                        mux_sock.set_timeouts(read_timeout, Duration::from_secs(15))?;
                        let pseudo_addr = SocketAddr::from(([127, 0, 0, 1], *rport));
                        // A request may have reached the game already. Never replay a failed
                        // session on another port or hide the original failure with a refusal.
                        return session_fn(pseudo_addr, UnityTransportStream::Usbmux(mux_sock), &desc)
                            .map(|res| (desc, res))
                            .map_err(|err| anyhow::anyhow!("iOS USB {rport} 已连接，{err:#}"));
                    }
                    Err(
                        err @ (UsbmuxConnectError::NoUsbDevices { .. }
                        | UsbmuxConnectError::DeviceNotFound { .. }),
                    ) => {
                        // Device itself is not attached over USB — fail fast with clear diagnostic instead of looping ports
                        bail!("{err}");
                    }
                    Err(err @ UsbmuxConnectError::PortRefused { .. }) => {
                        last_err = Some(err.to_string());
                    }
                    Err(UsbmuxConnectError::DaemonUnavailable(msg)) => {
                        // Optional fallback to `iproxy` in PATH if `usbmuxd` socket is custom-relocated
                        match setup_ios_iproxy_tunnel(udid.as_deref(), *rport, None) {
                            Ok(tun) => {
                                let addr = SocketAddr::from(([127, 0, 0, 1], tun.local_port));
                                let desc = tun.target_desc.clone();
                                if let Ok(stream) = open_configured_tcp(addr, read_timeout) {
                                    return session_fn(addr, stream, &desc).map(|res| (desc, res));
                                }
                            }
                            Err(_) => {
                                last_err = Some(format!("usbmuxd unavailable ({msg})"));
                            }
                        }
                    }
                    Err(err) => {
                        last_err = Some(err.to_string());
                    }
                }
            }
            bail!(
                "Could not communicate with iOS USB Unity Player across ports {:?} (last error: {})",
                ports,
                last_err.unwrap_or_else(|| "none".to_string())
            )
        }
        TargetEndpoint::UsbAuto { serial } => {
            let targets = discover_usb_unity_targets();
            let has_android = targets.iter().any(|t| {
                t.platform == UsbPlatform::AndroidAdb
                    && serial.as_deref().is_none_or(|s| t.device_serial == s)
            });
            if has_android {
                return connect_to_unity_target(
                    &TargetEndpoint::AndroidUsb {
                        serial: serial.clone(),
                        package_or_socket: None,
                    },
                    read_timeout,
                    session_fn,
                );
            }
            let has_ios = targets.iter().any(|t| {
                t.platform == UsbPlatform::IosIproxy
                    && serial.as_deref().is_none_or(|s| t.device_serial == s)
            });
            if has_ios {
                return connect_to_unity_target(
                    &TargetEndpoint::IosUsb {
                        udid: serial.clone(),
                        remote_port: None,
                    },
                    read_timeout,
                    session_fn,
                );
            }
            bail!(
                "No USB-connected Android (`adb`) or iOS (`idevice_id`) Unity device detected. Connect a device via USB or specify `<ip>:<port>`."
            )
        }
        TargetEndpoint::LanAuto { timeout } => {
            let players = discover_unity_players(*timeout, &[])?;
            let first = players.first().ok_or_else(|| {
                anyhow!(
                    "No Unity Players discovered on LAN multicast 225.0.0.222 within {:?}",
                    timeout
                )
            })?;
            let addr: SocketAddr = format!("{}:{}", first.ip, first.profiler_port)
                .parse()
                .with_context(|| format!("Invalid discovered player address: {}:{}", first.ip, first.profiler_port))?;
            let desc = format!("lan://{} ({})", first.id, addr);
            let stream = open_configured_tcp(addr, read_timeout)?;
            let out = session_fn(addr, stream, &desc)?;
            Ok((desc, out))
        }
    }
}
