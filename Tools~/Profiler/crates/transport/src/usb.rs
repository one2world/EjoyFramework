use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// Official Unity iOS `PlayerConnection` USB `usbmuxd` port (`StartPlayerConnectionSupport` in `UnityEditor.Apple.Extensions.Common.dll`).
pub const DEFAULT_IOS_PROFILER_PORT: u16 = 55000;
pub const IOS_CANDIDATE_PORTS: [u16; 6] = [55000, 55001, 55002, 54998, 56000, 56500];

/// Standard cross-platform daemon ports used by Unity Editor on Windows, macOS, and Linux:
/// - Android ADB Server: `127.0.0.1:5037` (overridable via `ANDROID_ADB_SERVER_PORT`)
/// - Apple Mobile Device Service (`usbmuxd` on Windows / TCP bridge): `127.0.0.1:27015`
pub const DEFAULT_ADB_SERVER_PORT: u16 = 5037;
pub const DEFAULT_USBMUXD_TCP_PORT: u16 = 27015;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbUnityTarget {
    pub platform: UsbPlatform,
    pub device_serial: String,
    pub device_model: String,
    /// Android abstract socket suffix (`Unity-<package_name>`) or iOS `usbmuxd` TCP port (`tcp:55000`).
    pub package_or_socket: String,
    pub remote_port: Option<u16>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsbPlatform {
    AndroidAdb,
    IosIproxy,
}

impl UsbPlatform {
    pub fn label(self) -> &'static str {
        match self {
            Self::AndroidAdb => "Android (ADB USB)",
            Self::IosIproxy => "iOS (usbmuxd USB)",
        }
    }
}

/// Underlying bidirectional socket returned by `usbmuxd` (`/var/run/usbmuxd` on Unix or `127.0.0.1:27015` TCP on Windows).
pub enum UsbmuxSocket {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl UsbmuxSocket {
    pub fn set_timeouts(&self, read_timeout: Duration, write_timeout: Duration) -> io::Result<()> {
        match self {
            Self::Tcp(s) => {
                s.set_read_timeout(Some(read_timeout))?;
                s.set_write_timeout(Some(write_timeout))?;
                let _ = s.set_nodelay(true);
                Ok(())
            }
            #[cfg(unix)]
            Self::Unix(s) => {
                s.set_read_timeout(Some(read_timeout))?;
                s.set_write_timeout(Some(write_timeout))?;
                Ok(())
            }
        }
    }
}

impl Read for UsbmuxSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            Self::Unix(s) => s.read(buf),
        }
    }
}

impl Write for UsbmuxSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            Self::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            #[cfg(unix)]
            Self::Unix(s) => s.flush(),
        }
    }
}

/// RAII tunnel guard retained for optional external CLI port-forwarding workflows.
pub struct UsbPortTunnel {
    pub local_port: u16,
    pub target_desc: String,
    adb_cleanup: Option<(String, u16)>,
    iproxy_child: Option<Child>,
}

fn resolve_adb_executable() -> PathBuf {
    let bin_name = format!("adb{}", std::env::consts::EXE_SUFFIX);
    for env_key in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Ok(sdk_dir) = std::env::var(env_key) {
            let candidate = PathBuf::from(sdk_dir)
                .join("platform-tools")
                .join(&bin_name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(bin_name)
}

impl Drop for UsbPortTunnel {
    fn drop(&mut self) {
        if let Some((serial, port)) = self.adb_cleanup.take() {
            let _ = adb_host_command(&if serial.is_empty() {
                format!("host:killforward:tcp:{port}")
            } else {
                format!("host-serial:{serial}:killforward:tcp:{port}")
            });
        }
        if let Some(mut child) = self.iproxy_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Parses `adb devices -l` / `host:devices-l` payload into `(serial, model)` pairs for online `device` entries.
pub fn parse_adb_devices_output(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("List of devices") || trimmed.starts_with('*')
        {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 2 && parts[1] == "device" {
            let serial = parts[0].to_string();
            let model = parts
                .iter()
                .find_map(|p| p.strip_prefix("model:"))
                .unwrap_or("AndroidDevice")
                .to_string();
            out.push((serial, model));
        }
    }
    out
}

/// Extracts active `@Unity-<package_name>` abstract domain sockets from Android `/proc/net/unix`.
pub fn parse_proc_net_unix_unity_sockets(text: &str) -> Vec<String> {
    let mut found = BTreeSet::new();
    for line in text.lines() {
        if let Some(at_pos) = line.find("@Unity-") {
            let sock = line[at_pos + 1..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('\0');
            if sock.len() > "Unity-".len() {
                found.insert(sock.to_string());
            }
        }
    }
    found.into_iter().collect()
}

// ============================================================================
// Cross-Platform Native ADB Daemon Client (`127.0.0.1:5037`)
// Works identically on Windows, macOS, and Linux without shell output fragility.
// ============================================================================

fn adb_server_addr() -> SocketAddr {
    let port = std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(DEFAULT_ADB_SERVER_PORT);
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
}

fn open_adb_daemon_socket(try_autostart: bool) -> Result<TcpStream> {
    let addr = adb_server_addr();
    match TcpStream::connect_timeout(&addr, Duration::from_millis(800)) {
        Ok(s) => {
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            s.set_write_timeout(Some(Duration::from_secs(5)))?;
            let _ = s.set_nodelay(true);
            Ok(s)
        }
        Err(first_err) => {
            if try_autostart {
                let _ = Command::new(resolve_adb_executable())
                    .arg("start-server")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
                    s.set_read_timeout(Some(Duration::from_secs(5)))?;
                    s.set_write_timeout(Some(Duration::from_secs(5)))?;
                    let _ = s.set_nodelay(true);
                    return Ok(s);
                }
            }
            Err(anyhow!("ADB daemon unreachable at {addr}: {first_err}"))
        }
    }
}

fn adb_send_request(stream: &mut TcpStream, cmd: &str) -> Result<()> {
    let header = format!("{:04x}{cmd}", cmd.len());
    stream.write_all(header.as_bytes())?;
    stream.flush()?;
    adb_status(stream,cmd)
}

fn adb_status(stream: &mut impl Read,cmd:&str) -> Result<()> {
    let mut status = [0u8; 4];
    stream.read_exact(&mut status)?;
    if &status == b"OKAY" {
        Ok(())
    } else if &status == b"FAIL" {
        let mut len_hex = [0u8; 4];
        let msg = if stream.read_exact(&mut len_hex).is_ok() {
            let len = usize::from_str_radix(std::str::from_utf8(&len_hex).unwrap_or("0"), 16)
                .unwrap_or(0);
            let mut body = vec![0u8; len.min(4096)];
            let _ = stream.read_exact(&mut body);
            String::from_utf8_lossy(&body).into_owned()
        } else {
            "unknown ADB failure".to_string()
        };
        bail!("ADB command `{cmd}` failed: {msg}")
    } else {
        bail!(
            "Unexpected ADB status response for `{cmd}`: {:?}",
            String::from_utf8_lossy(&status)
        )
    }
}

fn adb_host_command(cmd: &str) -> Result<String> {
    let mut sock = open_adb_daemon_socket(false)?;
    adb_send_request(&mut sock, cmd)?;
    if cmd.contains(":forward:") || cmd.contains(":killforward:") {
        adb_status(&mut sock,cmd)?;
        return Ok(String::new());
    }
    let mut len_hex = [0u8; 4];
    if sock.read_exact(&mut len_hex).is_err() {
        return Ok(String::new());
    }
    let len =
        usize::from_str_radix(std::str::from_utf8(&len_hex).unwrap_or("0"), 16).unwrap_or(0);
    if len == 0 {
        return Ok(String::new());
    }
    let mut buf = vec![0u8; len.min(1024 * 1024)];
    sock.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn adb_shell_command(serial: &str, shell_cmd: &str) -> Result<String> {
    let mut sock = open_adb_daemon_socket(false)?;
    let transport = if serial.is_empty() {
        "host:transport-any".to_string()
    } else {
        format!("host:transport:{serial}")
    };
    adb_send_request(&mut sock, &transport)?;
    adb_send_request(&mut sock, &format!("shell:{shell_cmd}"))?;
    let mut out = Vec::new();
    let _ = sock.take(2 * 1024 * 1024).read_to_end(&mut out);
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn adb_discover_unity_sockets_for_device(serial: &str) -> Vec<String> {
    let mut sockets = Vec::new();
    if let Ok(unix_txt) = adb_shell_command(serial, "cat /proc/net/unix") {
        sockets = parse_proc_net_unix_unity_sockets(&unix_txt);
    }
    // Fallback for Android 14+ SELinux policies restricting `/proc/net/unix`: inspect resumed foreground Activity
    if sockets.is_empty() {
        if let Ok(dump) = adb_shell_command(serial, "dumpsys activity activities") {
            for line in dump.lines() {
                if (line.contains("ResumedActivity") || line.contains("topResumedActivity"))
                    && line.contains('/')
                {
                    for token in line.split_whitespace() {
                        if let Some((pkg, act)) = token.split_once('/') {
                            // A foreground launcher alone is not evidence of a Unity player.
                            if act.contains("UnityPlayer") && pkg.contains('.') && !pkg.starts_with('{') {
                                sockets.push(format!("Unity-{pkg}"));
                            }
                        }
                    }
                }
            }
        }
    }
    sockets.sort();
    sockets.dedup();
    sockets
}

/// Recheck only the selected device using the same evidence as USB discovery.
/// Never start ADB or substitute another device or Player during this check.
pub fn verify_android_player(serial: &str, socket: &str) -> Result<()> {
    let devices = adb_host_command("host:devices-l").context("无法核实 ADB 在线设备")?;
    anyhow::ensure!(
        parse_adb_devices_output(&devices).iter().any(|(id, _)| id == serial),
        "所选 Android 设备已离线或未授权，请刷新设备"
    );
    let package = socket.strip_prefix("Unity-").unwrap_or(socket);
    let expected = format!("Unity-{package}");
    anyhow::ensure!(
        adb_discover_unity_sockets_for_device(serial).contains(&expected),
        "所选设备未发现匹配的 Unity Player，请刷新并重新选择目标"
    );
    Ok(())
}

/// Opens a direct cross-platform ADB stream (`127.0.0.1:5037` -> `host:transport` -> `localabstract:Unity-<pkg>`)
/// to a running Android Unity Development Player without spawning external processes or leaking forwarded ports!
pub fn adb_connect_unity_player(
    serial: Option<&str>,
    package_or_socket: Option<&str>,
    read_timeout: Duration,
) -> Result<(TcpStream, String)> {
    // Ensure ADB server is up (autostarting `adb start-server` once if needed)
    let _ = open_adb_daemon_socket(true)?;

    let (chosen_serial, abstract_name) = if let Some(pkg) = package_or_socket.filter(|s| !s.is_empty())
    {
        let sock = if pkg.starts_with("Unity-") {
            pkg.to_string()
        } else {
            format!("Unity-{pkg}")
        };
        (serial.unwrap_or("").to_string(), sock)
    } else {
        let devices = adb_host_command("host:devices-l")
            .map(|txt| parse_adb_devices_output(&txt))
            .unwrap_or_default();
        let mut found: Option<(String, String)> = None;
        for (dev_serial, _model) in devices {
            if serial.is_some_and(|wanted| wanted != dev_serial) {
                continue;
            }
            if let Some(first_sock) = adb_discover_unity_sockets_for_device(&dev_serial)
                .into_iter()
                .next()
            {
                found = Some((dev_serial, first_sock));
                break;
            }
        }
        found.ok_or_else(|| {
            anyhow!(
                "No running Unity Development Player found over Android ADB (`127.0.0.1:5037`). Ensure USB debugging is authorized and the Unity Development Build is in the foreground, or pass `--android <package.name>`."
            )
        })?
    };

    let mut stream = open_adb_daemon_socket(false)?;
    select_android_socket(&mut stream, &chosen_serial, &abstract_name)?;
    stream.set_read_timeout(Some(read_timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    let _ = stream.set_nodelay(true);

    let desc = if chosen_serial.is_empty() {
        format!("adb://localabstract:{abstract_name}")
    } else {
        format!("adb://{chosen_serial}/localabstract:{abstract_name}")
    };
    Ok((stream, desc))
}

// ============================================================================
// Cross-Platform Native `usbmuxd` Client (Matches Unity `Usbmuxd.cpp` + `PList.cpp`)
// - macOS / Linux: `/var/run/usbmuxd` (or `USBMUXD_SOCKET_ADDRESS`)
// - Windows (Apple Mobile Device Service): `127.0.0.1:27015` TCP
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbmuxDevice {
    pub device_id: u32,
    pub serial: String,
    pub connection_type: String,
    pub product_id: Option<u32>,
}

impl UsbmuxDevice {
    /// Matches Unity `Usbmuxd.cpp` (`UsbmuxdListenerThread` `0x6b80..0x6c21`):
    /// Only physical USB multiplexer attachments (`ConnectionType == "USB"`) carry a USB tunnel to `PlayerConnection`.
    pub fn is_usb(&self) -> bool {
        self.connection_type == "USB"
    }
}

#[derive(Debug)]
pub enum UsbmuxConnectError {
    DaemonUnavailable(String),
    NoUsbDevices { network_only_serials: Vec<String> },
    DeviceNotFound { wanted: String },
    PortRefused {
        serial: String,
        device_id: u32,
        port: u16,
    },
    Protocol(String),
}

impl std::fmt::Display for UsbmuxConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DaemonUnavailable(msg) => write!(f, "usbmuxd unavailable: {msg}"),
            Self::NoUsbDevices {
                network_only_serials,
            } => {
                if network_only_serials.is_empty() {
                    write!(
                        f,
                        "usbmuxd reported 0 USB-attached iOS devices (unlock the iPhone/iPad screen and trust this computer over USB)"
                    )
                } else {
                    write!(
                        f,
                        "iOS device {:?} is currently visible to usbmuxd as Wi-Fi `Network` only (USB data channel is locked/inactive — unlock the iPhone screen and confirm 'Trust / Allow Accessory')",
                        network_only_serials
                    )
                }
            }
            Self::DeviceNotFound { wanted } => {
                write!(f, "Requested iOS UDID `{wanted}` is not attached over USB in usbmuxd")
            }
            Self::PortRefused {
                serial,
                device_id,
                port,
            } => write!(
                f,
                "iOS USB device {serial} (DeviceID={device_id}) refused TCP port {port} (ensure the Unity Development Build is running in the foreground with screen unlocked)"
            ),
            Self::Protocol(msg) => write!(f, "usbmuxd protocol error: {msg}"),
        }
    }
}

impl std::error::Error for UsbmuxConnectError {}

/// Extracts `<key>name</key><tag>value</tag>` from an XML plist `<dict>` slice without external XML dependencies.
pub fn extract_plist_xml_field<'a>(xml: &'a str, key: &str, value_tag: &str) -> Option<&'a str> {
    let needle = format!("<key>{key}</key>");
    let start = xml.find(&needle)? + needle.len();
    let rest = &xml[start..];
    let open = format!("<{value_tag}>");
    let close = format!("</{value_tag}>");
    let v_start = rest.find(&open)? + open.len();
    if let Some(next_key) = rest.find("<key>") {
        if next_key < v_start {
            return None;
        }
    }
    let after_open = &rest[v_start..];
    let v_end = after_open.find(&close)?;
    Some(after_open[..v_end].trim())
}

/// Parses a `usbmuxd` `ListDevices` XML plist response into `UsbmuxDevice` entries (`USB` sorted ahead of `Network`).
pub fn parse_usbmuxd_device_list_xml(xml: &str) -> Vec<UsbmuxDevice> {
    let mut devices = Vec::new();
    let Some(arr_pos) = xml.find("<key>DeviceList</key>") else {
        return devices;
    };
    let mut rest = &xml[arr_pos..];
    while let Some(prop_pos) = rest.find("<key>Properties</key>") {
        let after_prop = &rest[prop_pos + "<key>Properties</key>".len()..];
        let Some(d_open) = after_prop.find("<dict>") else {
            break;
        };
        let prop_body = &after_prop[d_open + "<dict>".len()..];
        let Some(d_close) = prop_body.find("</dict>") else {
            break;
        };
        let props_xml = &prop_body[..d_close];
        if let Some(dev_id_str) = extract_plist_xml_field(props_xml, "DeviceID", "integer") {
            if let Ok(device_id) = dev_id_str.parse::<u32>() {
                let serial = extract_plist_xml_field(props_xml, "SerialNumber", "string")
                    .unwrap_or("")
                    .to_string();
                let connection_type =
                    extract_plist_xml_field(props_xml, "ConnectionType", "string")
                        .unwrap_or("USB")
                        .to_string();
                let product_id = extract_plist_xml_field(props_xml, "ProductID", "integer")
                    .and_then(|s| s.parse::<u32>().ok());
                devices.push(UsbmuxDevice {
                    device_id,
                    serial,
                    connection_type,
                    product_id,
                });
            }
        }
        rest = &prop_body[d_close + "</dict>".len()..];
    }
    devices.sort_by_key(|d| u8::from(!d.is_usb()));
    devices
}

fn open_raw_usbmuxd_socket() -> std::result::Result<UsbmuxSocket, UsbmuxConnectError> {
    if let Ok(override_addr) = std::env::var("USBMUXD_SOCKET_ADDRESS") {
        let trimmed = override_addr.trim();
        #[cfg(unix)]
        if let Some(unix_path) = trimmed.strip_prefix("UNIX:") {
            let s = std::os::unix::net::UnixStream::connect(unix_path)
                .map_err(|e| UsbmuxConnectError::DaemonUnavailable(format!("{unix_path}: {e}")))?;
            let sock = UsbmuxSocket::Unix(s);
            let _ = sock.set_timeouts(Duration::from_secs(5), Duration::from_secs(5));
            return Ok(sock);
        }
        if let Ok(tcp_addr) = trimmed.parse::<SocketAddr>() {
            let s = TcpStream::connect_timeout(&tcp_addr, Duration::from_secs(2))
                .map_err(|e| UsbmuxConnectError::DaemonUnavailable(format!("{tcp_addr}: {e}")))?;
            let sock = UsbmuxSocket::Tcp(s);
            let _ = sock.set_timeouts(Duration::from_secs(5), Duration::from_secs(5));
            return Ok(sock);
        }
    }

    #[cfg(unix)]
    {
        if let Ok(s) = std::os::unix::net::UnixStream::connect("/var/run/usbmuxd") {
            let sock = UsbmuxSocket::Unix(s);
            let _ = sock.set_timeouts(Duration::from_secs(5), Duration::from_secs(5));
            return Ok(sock);
        }
    }

    // Standard Windows Apple Mobile Device Service (`usbmuxd`) TCP endpoint (`127.0.0.1:27015`),
    // matching Unity Editor's Windows `Usbmuxd.cpp` socket backend!
    let tcp_addr = SocketAddr::V4(SocketAddrV4::new(
        Ipv4Addr::LOCALHOST,
        DEFAULT_USBMUXD_TCP_PORT,
    ));
    let s = TcpStream::connect_timeout(&tcp_addr, Duration::from_millis(800)).map_err(|e| {
        UsbmuxConnectError::DaemonUnavailable(format!(
            "neither /var/run/usbmuxd nor {tcp_addr} reachable ({e})"
        ))
    })?;
    let sock = UsbmuxSocket::Tcp(s);
    let _ = sock.set_timeouts(Duration::from_secs(5), Duration::from_secs(5));
    Ok(sock)
}

fn usbmuxd_roundtrip_plist(
    tag: u32,
    xml_body: &str,
) -> std::result::Result<(UsbmuxSocket, String), UsbmuxConnectError> {
    let mut sock = open_raw_usbmuxd_socket()?;
    let payload = xml_body.as_bytes();
    let total_len = (16 + payload.len()) as u32;
    let mut hdr = [0u8; 16];
    hdr[0..4].copy_from_slice(&total_len.to_le_bytes());
    hdr[4..8].copy_from_slice(&1u32.to_le_bytes()); // version = 1 (plist)
    hdr[8..12].copy_from_slice(&8u32.to_le_bytes()); // message = 8 (plist)
    hdr[12..16].copy_from_slice(&tag.to_le_bytes());
    sock.write_all(&hdr)
        .and_then(|_| sock.write_all(payload))
        .and_then(|_| sock.flush())
        .map_err(|e| UsbmuxConnectError::Protocol(format!("write failed: {e}")))?;

    let mut resp_hdr = [0u8; 16];
    sock.read_exact(&mut resp_hdr)
        .map_err(|e| UsbmuxConnectError::Protocol(format!("read header failed: {e}")))?;
    let resp_len = u32::from_le_bytes(resp_hdr[0..4].try_into().unwrap()) as usize;
    if !(16..=4 * 1024 * 1024).contains(&resp_len) {
        return Err(UsbmuxConnectError::Protocol(format!(
            "invalid plist response length {resp_len}"
        )));
    }
    let mut resp_body = vec![0u8; resp_len - 16];
    sock.read_exact(&mut resp_body)
        .map_err(|e| UsbmuxConnectError::Protocol(format!("read body failed: {e}")))?;
    Ok((sock, String::from_utf8_lossy(&resp_body).into_owned()))
}

pub fn usbmuxd_list_devices() -> std::result::Result<Vec<UsbmuxDevice>, UsbmuxConnectError> {
    let xml = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">",
        "<plist version=\"1.0\"><dict>",
        "<key>BundleID</key><string>com.unity.profiler.cli</string>",
        "<key>ClientVersionString</key><string>1.0</string>",
        "<key>MessageType</key><string>ListDevices</string>",
        "<key>ProgName</key><string>unity-profiler</string>",
        "</dict></plist>"
    );
    let (_sock, resp_xml) = usbmuxd_roundtrip_plist(1, xml)?;
    Ok(parse_usbmuxd_device_list_xml(&resp_xml))
}

/// Opens a direct cross-platform `usbmuxd` stream to `remote_port` on a USB-attached iOS device,
/// matching Unity's `Usbmuxd.cpp` (`ConnectionType == "USB"` check + network-byte-order `PortNumber`).
pub fn usbmuxd_connect(
    udid: Option<&str>,
    remote_port: u16,
    read_timeout: Duration,
) -> std::result::Result<(UsbmuxSocket, String), UsbmuxConnectError> {
    let all_devices = usbmuxd_list_devices()?;
    let usb_devices: Vec<&UsbmuxDevice> = all_devices.iter().filter(|d| d.is_usb()).collect();
    if usb_devices.is_empty() {
        let network_only_serials: Vec<String> = all_devices
            .into_iter()
            .filter(|d| !d.is_usb() && !d.serial.is_empty())
            .map(|d| d.serial)
            .collect();
        return Err(UsbmuxConnectError::NoUsbDevices {
            network_only_serials,
        });
    }

    let wanted = udid.filter(|s| !s.is_empty());
    let chosen = usb_devices
        .into_iter()
        .find(|d| wanted.is_none_or(|u| d.serial.eq_ignore_ascii_case(u)))
        .ok_or_else(|| UsbmuxConnectError::DeviceNotFound {
            wanted: wanted.unwrap_or_default().to_string(),
        })?;

    let be_port = remote_port.swap_bytes();
    let connect_xml = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">",
            "<plist version=\"1.0\"><dict>",
            "<key>BundleID</key><string>com.unity.profiler.cli</string>",
            "<key>ClientVersionString</key><string>1.0</string>",
            "<key>DeviceID</key><integer>{}</integer>",
            "<key>MessageType</key><string>Connect</string>",
            "<key>PortNumber</key><integer>{}</integer>",
            "<key>ProgName</key><string>unity-profiler</string>",
            "</dict></plist>"
        ),
        chosen.device_id, be_port
    );
    let (sock, resp_xml) = usbmuxd_roundtrip_plist(2, &connect_xml)?;
    let num = extract_plist_xml_field(&resp_xml, "Number", "integer")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(-1);
    if num != 0 {
        // usbmuxd-proto.h: BADDEV = 2, CONNREFUSED = 3.
        if num == 2 {
            return Err(UsbmuxConnectError::DeviceNotFound { wanted: chosen.serial.clone() });
        }
        if num == 3 {
            return Err(UsbmuxConnectError::PortRefused {
                serial: chosen.serial.clone(),
                device_id: chosen.device_id,
                port: remote_port,
            });
        }
        return Err(UsbmuxConnectError::Protocol(format!(
            "Connect to {} port {} returned status {}",
            chosen.serial, remote_port, num
        )));
    }

    let _ = sock.set_timeouts(read_timeout, Duration::from_secs(15));
    let desc = format!("ios-usbmuxd://{}:{remote_port}", chosen.serial);
    Ok((sock, desc))
}

/// Discovers running Unity Development Players over USB across Windows, macOS, and Linux
/// using the native ADB daemon (`127.0.0.1:5037`) and `usbmuxd` (`/var/run/usbmuxd` or `127.0.0.1:27015`).
pub fn discover_usb_unity_targets() -> Vec<UsbUnityTarget> {
    let mut targets = Vec::new();

    // 1. Android via native ADB daemon socket (`127.0.0.1:5037`)
    if let Ok(devs_txt) = adb_host_command("host:devices-l") {
        for (serial, model) in parse_adb_devices_output(&devs_txt) {
            for sock in adb_discover_unity_sockets_for_device(&serial) {
                targets.push(UsbUnityTarget {
                    platform: UsbPlatform::AndroidAdb,
                    device_serial: serial.clone(),
                    device_model: model.clone(),
                    package_or_socket: sock,
                    remote_port: None,
                });
            }
        }
    }

    // 2. iOS via native `usbmuxd` (`ConnectionType == "USB"`, matching Unity `Usbmuxd.cpp`)
    if let Ok(mux_devs) = usbmuxd_list_devices() {
        let mut seen = BTreeSet::new();
        for d in mux_devs {
            if d.is_usb() && !d.serial.is_empty() && seen.insert(d.serial.clone()) {
                targets.push(UsbUnityTarget {
                    platform: UsbPlatform::IosIproxy,
                    device_serial: d.serial,
                    device_model: "iOSDevice".to_string(),
                    package_or_socket: format!("tcp:{DEFAULT_IOS_PROFILER_PORT}"),
                    remote_port: Some(DEFAULT_IOS_PROFILER_PORT),
                });
            }
        }
    }

    targets
}

fn pick_ephemeral_local_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(55499)
}

/// Optional compatibility helper that establishes a local TCP forward via ADB daemon (`host-serial:<serial>:forward:tcp:<port>;localabstract:Unity-<pkg>`).
pub fn setup_android_adb_tunnel(
    serial: Option<&str>,
    package_or_socket: Option<&str>,
    local_port: Option<u16>,
) -> Result<UsbPortTunnel> {
    let _ = open_adb_daemon_socket(true)?;
    let (chosen_serial, abstract_name) = if let Some(pkg) = package_or_socket.filter(|s| !s.is_empty())
    {
        let sock = if pkg.starts_with("Unity-") {
            pkg.to_string()
        } else {
            format!("Unity-{pkg}")
        };
        (serial.unwrap_or("").to_string(), sock)
    } else {
        let discovered: Vec<UsbUnityTarget> = discover_usb_unity_targets()
            .into_iter()
            .filter(|t| t.platform == UsbPlatform::AndroidAdb)
            .filter(|t| serial.is_none_or(|s| t.device_serial == s))
            .collect();
        let first = discovered.first().ok_or_else(|| {
            anyhow!("No running Android Unity Development Player found via ADB (`127.0.0.1:5037`)")
        })?;
        (first.device_serial.clone(), first.package_or_socket.clone())
    };

    let port = local_port.unwrap_or_else(pick_ephemeral_local_port);
    let fwd_cmd = if chosen_serial.is_empty() {
        format!("host:forward:tcp:{port};localabstract:{abstract_name}")
    } else {
        format!("host-serial:{chosen_serial}:forward:tcp:{port};localabstract:{abstract_name}")
    };
    let _ = adb_host_command(&fwd_cmd)?;

    Ok(UsbPortTunnel {
        local_port: port,
        target_desc: if chosen_serial.is_empty() {
            format!("adb://localabstract:{abstract_name}")
        } else {
            format!("adb://{chosen_serial}/localabstract:{abstract_name}")
        },
        adb_cleanup: Some((chosen_serial, port)),
        iproxy_child: None,
    })
}

/// Optional fallback helper spawning `iproxy` from `PATH` if `usbmuxd` direct connection is not used.
pub fn setup_ios_iproxy_tunnel(
    udid: Option<&str>,
    remote_port: u16,
    local_port: Option<u16>,
) -> Result<UsbPortTunnel> {
    let port = local_port.unwrap_or_else(pick_ephemeral_local_port);
    let bin_name = format!("iproxy{}", std::env::consts::EXE_SUFFIX);
    let mut cmd = Command::new(bin_name);
    if let Some(u) = udid.filter(|s| !s.is_empty()) {
        cmd.args(["-u", u]);
    }
    cmd.arg(format!("{port}:{remote_port}"))
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = cmd
        .spawn()
        .context("Failed to spawn `iproxy` from PATH")?;

    std::thread::sleep(Duration::from_millis(150));
    if let Ok(Some(status)) = child.try_wait() {
        return Err(anyhow!("`iproxy` exited early with status {status}"));
    }

    Ok(UsbPortTunnel {
        local_port: port,
        target_desc: format!(
            "ios-usb://{}:{remote_port}",
            udid.unwrap_or("default-device")
        ),
        adb_cleanup: None,
        iproxy_child: Some(child),
    })
}

fn select_android_socket(mut stream: &mut TcpStream, chosen_serial: &str, abstract_name: &str) -> Result<()> {
    let transport_cmd = if chosen_serial.is_empty() {
        "host:transport-any".to_string()
    } else {
        format!("host:transport:{chosen_serial}")
    };
    adb_send_request(&mut stream, &transport_cmd)?;
    adb_send_request(&mut stream, &format!("localabstract:{abstract_name}"))
        .with_context(|| format!("Failed to open Android abstract socket @{abstract_name}"))?;

    Ok(())
}

#[test]
fn missing_android_target_never_opens_another_socket() {
    use std::net::TcpListener;
    for fail_at in [0, 1] {
        let adb = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = adb.local_addr().unwrap();
        let check = std::thread::spawn(move || {
            let (mut sock, _) = adb.accept().unwrap();
            sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            for (i, expected) in ["host:transport:selected","localabstract:Unity-com.example.game"].iter().enumerate() {
                let mut message = vec![0; 4 + expected.len()];
                sock.read_exact(&mut message).unwrap();
                assert_eq!(message, format!("{:04x}{expected}", expected.len()).as_bytes());
                if i == fail_at {
                    sock.write_all(b"FAIL0004gone").unwrap();
                    let mut next=[0;1];
                    assert_eq!(sock.read(&mut next).unwrap(),0);
                    break;
                }
                sock.write_all(b"OKAY").unwrap();
            }
        });
        let mut stream=TcpStream::connect(addr).unwrap();
        assert!(select_android_socket(&mut stream, "selected", "Unity-com.example.game").is_err());
        drop(stream);
        check.join().unwrap();
    }
}

#[test]
fn adb_forward_status_requires_explicit_success() {
    assert!(adb_status(&mut &b"OKAY"[..],"forward").is_ok());
    assert!(adb_status(&mut &b"FAIL0004gone"[..],"forward").is_err());
    assert!(adb_status(&mut &b""[..],"forward").is_err());
}
