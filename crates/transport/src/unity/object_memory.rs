use crate::connection::{
    connect_to_unity_target, TargetEndpoint, UnityGeneralConnection,
    UNITY_GUID_OBJECT_MEMORY_DATA, UNITY_GUID_OBJECT_MEMORY_REQUEST,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::time::Duration;

/// Options for capturing a live Unity `ObjectMemory` ("Take Sample") snapshot over `GeneralConnection`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryCaptureOptions {
    /// When `true` (Unity Editor "Detailed" mode), includes Managed GC root & stack reference chains.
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

/// Captures a live Unity `ObjectMemoryProfiler` v3 binary buffer (`.omem`) over an active `GeneralConnection` stream.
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

    let generate_stacks = u32::from(options.include_object_references);
    conn.send_u32(UNITY_GUID_OBJECT_MEMORY_REQUEST, generate_stacks)
        .context("Failed to send kObjectMemoryProfileSnapshot request to Unity Player")?;
    on_progress(
        0,
        "Sent kObjectMemoryProfileSnapshot; waiting for Unity ObjectMemory sample...",
    );

    let payload = loop {
        let (guid, pkt) = conn
            .recv_next()
            .context("Failed while waiting for kObjectMemoryProfileDataMessage from Unity Player")?;
        if guid == data_guid {
            break pkt;
        }
        // Ignore unrelated Profiler stream packets if any were in flight
    };

    if payload.len() < 20 {
        bail!(
            "Received truncated ObjectMemory payload ({} bytes)",
            payload.len()
        );
    }

    // Best-effort graceful disconnect so target Player clears `m_ConnectedProfiler`
    let _ = conn.disconnect();

    on_progress(
        payload.len(),
        "Received Unity ObjectMemory v3 snapshot buffer",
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
