use crate::TargetEndpoint;
use anyhow::{bail, Context, Result};
use std::{collections::HashMap, net::SocketAddr};

// USB identifies an iPhone, not the foreground bundle. Keep known unsafe targets
// local to the workbench, without embedding device identifiers in the binary.
pub fn omem_blocks(root: &std::path::Path) -> Result<std::collections::HashMap<String, String>> {
    let path = root.join("omem-blocked-targets.json");
    match std::fs::read(path) {
        Ok(bytes) => {
            let raw: HashMap<String,String> = serde_json::from_slice(&bytes)
                .context("Invalid omem-blocked-targets.json")?;
            let mut keys = HashMap::new();
            for (key, reason) in raw {
                parse_endpoint_spec(&key).context("Invalid target in omem-blocked-targets.json")?;
                keys.insert(omem_key(&key), reason);
            }
            Ok(keys)
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn omem_key(spec: &str) -> String {
    match parse_endpoint_spec(spec) {
        Ok(TargetEndpoint::IosUsb{udid:Some(id),..}) => format!("ios:{}",id.to_ascii_lowercase()),
        Ok(TargetEndpoint::Tcp(addr)) => format!("tcp:{}", SocketAddr::new(addr.ip().to_canonical(), addr.port())),
        Ok(TargetEndpoint::AndroidUsb{serial:Some(serial),package_or_socket:Some(pkg)}) =>
            format!("android:{serial}:{}",pkg.strip_prefix("Unity-").unwrap_or(&pkg)),
        _ => spec.trim().to_owned(),
    }
}

pub fn omem_guard(endpoint: &TargetEndpoint) -> Option<&'static str> {
    if let TargetEndpoint::AndroidUsb { package_or_socket: Some(pkg), .. } = endpoint {
        if pkg.strip_prefix("Unity-").unwrap_or(pkg) == "com.EjoyGame.EjoyMoba.sysfirst" {
            return Some("SysFirst 对象遍历曾崩溃，已暂停直采。可改用 .snap");
        }
    }
    None
}

// Called under the device lease after request validation, immediately before capture.
pub fn preflight(endpoint: &TargetEndpoint, omem_root: Option<&std::path::Path>) -> Result<()> {
    let (device, app) = crate::device_lock::identity(endpoint)?;
    let spec = match endpoint {
        TargetEndpoint::AndroidUsb { .. } => format!("{device}:{app}"),
        TargetEndpoint::Tcp(addr) => format!("tcp:{addr}"),
        _ => device,
    };
    parse_endpoint_spec(&spec)?;
    if let Some(root) = omem_root {
        if let Some(reason) = omem_guard(endpoint) { bail!("{reason}"); }
        if let Some(reason) = omem_blocks(root)?.get(&omem_key(&spec)) {
            bail!("Object Memory 已停用 · {reason}");
        }
    }
    if let TargetEndpoint::AndroidUsb { serial, package_or_socket } = endpoint {
        crate::usb::verify_android_player(
            serial.as_deref().context("请选择 Android 设备")?,
            package_or_socket.as_deref().context("请选择 Unity Player")?,
        )?;
    }
    Ok(())
}

pub fn parse_endpoint_spec(spec: &str) -> Result<TargetEndpoint> {
    let s = spec.trim();
    // The CLI can discover a player automatically. The web worker must never
    // re-resolve an empty selection against a changed inventory.
    if let Some(id) = s.strip_prefix("ios:") {
        anyhow::ensure!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'), "请选择具体 iPhone");
        return Ok(TargetEndpoint::IosUsb { udid: Some(id.into()), remote_port: None });
    }
    if let Some(rest) = s.strip_prefix("android:") {
        let (serial, socket) = rest.rsplit_once(':').context("请选择具体 Android 设备及应用")?;
        let package = socket.strip_prefix("Unity-").unwrap_or(socket);
        anyhow::ensure!(!serial.is_empty() && !serial.contains(char::is_whitespace)
            && !serial.ends_with(':') && package.split('.').all(|part| !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
            "缺少设备或 Unity 应用，已取消采集");
        return Ok(TargetEndpoint::AndroidUsb {
            serial: Some(serial.to_owned()), package_or_socket: Some(socket.to_owned()),
        });
    }
    let tcp_str = s.strip_prefix("tcp:").unwrap_or(s);
    let addr: SocketAddr = tcp_str
        .parse()
        .with_context(|| format!("Invalid device endpoint '{s}' (expected 'ios:<udid>', 'android:<serial>:<pkg>', or '<ip>:<port>')"))?;
    Ok(TargetEndpoint::Tcp(addr))
}

