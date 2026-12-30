use crate::connection::{
    connect_to_unity_target, TargetEndpoint, UnityGeneralConnection,
    UNITY_GUID_OBJECT_MEMORY_DATA, UNITY_GUID_OBJECT_MEMORY_REQUEST,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// Options for capturing a live Unity `ObjectMemory` ("Take Sample") snapshot over `GeneralConnection`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryCaptureOptions {
    /// When `true` (Unity Editor "Detailed" mode), requests object references and additional roots.
    pub include_object_references: bool,
    pub timeout: Duration,
}

impl Default for ObjectMemoryCaptureOptions {
    fn default() -> Self {
        Self {
            include_object_references: true,
            timeout: Duration::from_secs(90),
        }
    }
}

// ProfilerConnection::PlayerInfo v2 is packed. Its protocol version is
// independent of the version in an ObjectMemory reply.
fn check_player_info(info: &crate::ProfilerPlayerInfo) -> Result<()> {
    if info.info_version != 2 {
        return Ok(());
    }
    let bytes = &info.raw_payload;
    if bytes.len() < 31 {
        bail!("Unity PlayerInfo v2 不完整，未开启采集");
    }
    let platform = i32::from_le_bytes(bytes[7..11].try_into().unwrap());
    let build: [u32; 5] = std::array::from_fn(|i| {
        let start = 11 + i * 4;
        u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
    });
    if matches!(platform, 8 | 11) && build == [6000, 6, 5, 2, 1] {
        bail!("Unity 6000.6.5f1 移动端已复现 Take Sample 对象遍历崩溃，未发送采样请求。可改用 Memory Snapshot (.snap)");
    }
    Ok(())
}

// Only validate the wire envelope here. Entry layout and graph decoding
// belong to unity-analysis.
fn sample_version(payload: &[u8]) -> Result<u32> {
    if payload.len() < 20 || payload.len() % 4 != 0 {
        bail!("Invalid ObjectMemory payload length: {} bytes", payload.len());
    }
    let version = payload[4..8].try_into().unwrap();
    let version = match payload[..4] {
        [1, 0, 0, 0] => u32::from_le_bytes(version),
        [0, 0, 0, 0] => u32::from_be_bytes(version),
        _ => bail!("Invalid ObjectMemory endianness"),
    };
    if !matches!(version, 2 | 3) {
        bail!("Unsupported ObjectMemory version: {version}");
    }
    if !payload.ends_with(&[0xaf; 4]) {
        bail!("Invalid ObjectMemory footer");
    }
    Ok(version)
}

/// Captures a live Unity `ObjectMemoryProfiler` binary buffer (`.omem`) over an active `GeneralConnection` stream.
pub fn capture_object_memory_via_stream<S, F>(
    stream: S,
    options: &ObjectMemoryCaptureOptions,
    mut on_progress: F,
) -> Result<Vec<u8>>
where
    S: Read + Write,
    F: FnMut(usize, &str),
{
    let mut conn = UnityGeneralConnection::new(stream);
    let data_guid =
        crate::connection::string_to_unity_guid(UNITY_GUID_OBJECT_MEMORY_DATA).unwrap();

    let deadline = Instant::now() + options.timeout;
    // The USB tunnel can open before PlayerConnection has identified itself.
    // Do not enable capture or use buffered frames from an earlier session.
    let hello = crate::string_to_unity_guid(crate::UNITY_GUID_PROFILER_PLAYER_INFO).unwrap();
    let frames = crate::string_to_unity_guid(crate::UNITY_GUID_PROFILER_DATA).unwrap();
    let disconnect = crate::string_to_unity_guid(crate::UNITY_GUID_DISCONNECT).unwrap();
    loop {
        if Instant::now() >= deadline {
            bail!("Unity PlayerInfo 握手超时，未开启采集");
        }
        let (guid, _) = conn.recv_raw().context("未完成 Unity PlayerInfo 握手，未开启采集")?;
        if guid == hello {
            let info = conn.player_info.as_ref().context("Unity PlayerInfo 无效，未开启采集")?;
            check_player_info(info)?;
            if Instant::now() >= deadline {
                bail!("Unity PlayerInfo 握手超时，未开启采集");
            }
            break;
        }
        if guid == frames || guid == data_guid || guid == disconnect {
            bail!("Unity 握手前收到已有采集数据或断开消息，未开启采集");
        }
    }
    let enable = crate::UNITY_GUID_PROFILER_ENABLE_CAPTURE;
    conn.send_u32(enable, 1).context("无法开启 Unity 帧流，未发送对象采样请求")?;
    let sample = (|| -> Result<Vec<u8>> {
        super::profiler::wait_for_main_loop(&mut conn, deadline)
            .context("未确认 Unity 主线程帧推进，未发送对象采样请求")?;
        conn.send_u32(UNITY_GUID_OBJECT_MEMORY_REQUEST, u32::from(options.include_object_references))
            .context("发送 Object Memory 请求失败")?;
        on_progress(0, "Sent kObjectMemoryProfileSnapshot; waiting for Unity ObjectMemory sample...");
        while Instant::now() < deadline {
            let (guid, pkt) = conn.recv_in_session()
                .context("已请求 Object Memory，等待响应时连接中断")?;
            if guid == data_guid {
                return Ok(pkt);
            }
        }
        bail!("等待 Object Memory 响应超时")
    })();
    let _ = conn.send_u32(enable, 0);
    let _ = conn.disconnect();
    let payload = sample?;

    let version = sample_version(&payload)?;
    on_progress(
        payload.len(),
        &format!("Received Unity ObjectMemory v{version} snapshot buffer"),
    );
    Ok(payload)
}

/// Connects to any `TargetEndpoint` (Wi-Fi TCP, Android ADB USB, iOS `iproxy` USB, or LAN multicast)
/// and captures a live Unity `ObjectMemory` (`.omem`) snapshot.
pub fn capture_object_memory_from_endpoint<F>(
    endpoint: &TargetEndpoint,
    options: &ObjectMemoryCaptureOptions,
    mut on_progress: F,
) -> Result<(String, Vec<u8>)>
where
    F: FnMut(usize, &str),
{
    connect_to_unity_target(endpoint, options.timeout, |_addr, stream, _desc| {
        capture_object_memory_via_stream(stream, options, &mut on_progress)
    })
}

#[cfg(test)]
mod tests {
    use super::sample_version;

    #[test]
    fn object_memory_reply_versions_and_framing() {
        let mut payload = [0; 20];
        payload[16..].fill(0xaf);
        for version in [2u32, 3] {
            payload[0] = 1;
            payload[4..8].copy_from_slice(&version.to_le_bytes());
            assert_eq!(sample_version(&payload).unwrap(), version);
            payload[0] = 0;
            payload[4..8].copy_from_slice(&version.to_be_bytes());
            assert_eq!(sample_version(&payload).unwrap(), version);
        }
        assert!(sample_version(&payload[..19]).is_err());
        payload[19] = 0;
        assert!(sample_version(&payload).is_err());
        payload[19] = 0xaf;
        payload[7] = 4;
        assert!(sample_version(&payload).is_err());
    }
}
