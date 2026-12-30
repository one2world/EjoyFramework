pub use crate::connection::{
    connect_to_unity_target, dotnet_guid_bytes_to_uuid, read_general_connection_message,
    string_to_unity_guid, unity_guid_to_string, uuid_to_dotnet_guid_bytes,
    write_general_connection_message, TargetEndpoint, UnityGeneralConnection,
    GENERAL_CONNECTION_MAGIC, UNITY_GUID_DISCONNECT, UNITY_GUID_PROFILER_PLAYER_INFO,
    UNITY_GUID_SNAPSHOT_DATA_BEGIN, UNITY_GUID_SNAPSHOT_DATA_CHUNK, UNITY_GUID_SNAPSHOT_DATA_END,
    UNITY_GUID_SNAPSHOT_REQUEST, UNITY_GUID_SNAPSHOT_TERMINATE,
};
use crate::native_stream::{deserialize_unity_snapshot_stream, encode_snap_to_unity_stream};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;
use unity_snap_format::{build_synthetic_unity_snapshot, CaptureFlags};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureOptions {
    pub capture_flags: CaptureFlags,
    pub force_gc_collect: bool,
    pub timeout: Duration,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            capture_flags: CaptureFlags::all(),
            force_gc_collect: true,
            timeout: Duration::from_secs(120),
        }
    }
}

/// Connects to any `TargetEndpoint` (Wi-Fi TCP, Android ADB USB, iOS `usbmuxd` USB, or LAN multicast)
/// and captures a `.snap` memory snapshot over Unity's native `GeneralConnection` protocol.
pub fn capture_snapshot_from_endpoint<F>(
    endpoint: &TargetEndpoint,
    options: &CaptureOptions,
    mut on_progress: F,
) -> Result<(String, Vec<u8>)>
where
    F: FnMut(usize, Option<usize>, &str),
{
    connect_to_unity_target(endpoint, options.timeout, |_addr, mut stream, _desc| {
        capture_via_native_unity_player(&mut stream, options, &mut on_progress)
    })
}

/// Connects to a running Unity Player (over LAN Wi-Fi or USB tunnel)
/// and captures a `.snap` memory snapshot over `GeneralConnection`.
pub fn capture_snapshot_from_player<F>(
    addr: SocketAddr,
    options: &CaptureOptions,
    mut on_progress: F,
) -> Result<Vec<u8>>
where
    F: FnMut(usize, Option<usize>, &str),
{
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
        .with_context(|| format!("Failed to connect to Unity target at {addr}"))?;
    stream.set_read_timeout(Some(options.timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    stream.set_nodelay(true)?;
    capture_via_native_unity_player(&mut stream, options, &mut on_progress)
}

struct NativeChunkStreamReader<'a, S: Read, F: FnMut(usize, Option<usize>, &str)> {
    stream: &'a mut S,
    on_progress: &'a mut F,
    guid_begin: [u8; 16],
    guid_chunk: [u8; 16],
    guid_end: [u8; 16],
    guid_terminate: [u8; 16],
    started: bool,
    finished: bool,
    current_chunk: Vec<u8>,
    chunk_pos: usize,
    total_streamed: usize,
}

impl<'a, S: Read, F: FnMut(usize, Option<usize>, &str)> Read
    for NativeChunkStreamReader<'a, S, F>
{
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.finished {
            return Ok(0);
        }

        while self.chunk_pos >= self.current_chunk.len() {
            let (guid, payload) = read_general_connection_message(self.stream)?;
            if guid == self.guid_begin {
                self.started = true;
                (self.on_progress)(
                    0,
                    None,
                    "Unity Player accepted TakeSnapshot; streaming native memory chapters...",
                );
            } else if guid == self.guid_chunk {
                self.started = true;
                self.total_streamed += payload.len();
                self.current_chunk = payload;
                self.chunk_pos = 0;
                (self.on_progress)(
                    self.total_streamed,
                    None,
                    "Streaming Unity MemorySnapshotProcess chunks...",
                );
            } else if guid == self.guid_end {
                self.finished = true;
                (self.on_progress)(
                    self.total_streamed,
                    Some(self.total_streamed),
                    "Unity native stream complete; assembling .snap chapters...",
                );
                return Ok(0);
            } else if guid == self.guid_terminate {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Unity Player sent kMessageSnapshotTerminate (snapshot aborted or another profiler capture is already in progress)",
                ));
            } else {
                continue;
            }
        }

        let avail = &self.current_chunk[self.chunk_pos..];
        let to_copy = avail.len().min(out.len());
        out[..to_copy].copy_from_slice(&avail[..to_copy]);
        self.chunk_pos += to_copy;
        Ok(to_copy)
    }
}

/// Zero-C#-script direct capture from any Unity Development Player (`Unity 2021..6000.6+`)!
/// Impersonates Unity Editor over `GeneralConnection` (`0x67a54e8f`), sends `kMessageSnapshotRequest`,
/// streams `kMessageSnapshotDataChunk` through `MemorySnapshotProcess` (`Mode 1`), and returns a valid `.snap` file.
pub fn capture_via_native_unity_player<S, F>(
    stream: &mut S,
    options: &CaptureOptions,
    on_progress: &mut F,
) -> Result<Vec<u8>>
where
    S: Read + Write,
    F: FnMut(usize, Option<usize>, &str),
{
    let req_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_REQUEST).unwrap();
    let guid_begin = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_BEGIN).unwrap();
    let guid_chunk = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_CHUNK).unwrap();
    let guid_end = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_END).unwrap();
    let guid_terminate = string_to_unity_guid(UNITY_GUID_SNAPSHOT_TERMINATE).unwrap();
    let guid_disconnect = string_to_unity_guid(UNITY_GUID_DISCONNECT).unwrap();

    let flags_le = options.capture_flags.bits().to_le_bytes();
    write_general_connection_message(stream, &req_guid, &flags_le)
        .context("Failed to send kMessageSnapshotRequest to Unity Player")?;
    on_progress(
        0,
        None,
        "Connected to Unity GeneralConnection; sent kMessageSnapshotRequest...",
    );

    let result = (|| -> Result<Vec<u8>> {
        let mut chunk_reader = NativeChunkStreamReader {
            stream,
            on_progress,
            guid_begin,
            guid_chunk,
            guid_end,
            guid_terminate,
            started: false,
            finished: false,
            current_chunk: Vec::new(),
            chunk_pos: 0,
            total_streamed: 0,
        };

        let snap = deserialize_unity_snapshot_stream(&mut chunk_reader, 16 * 1024 * 1024)
            .context("Failed to deserialize Unity MemorySnapshotProcess wire stream")?;

        let mut drain = [0u8; 256];
        while !chunk_reader.finished {
            match chunk_reader.read(&mut drain) {
                Ok(0) => break,
                Err(e) => return Err(e).context("Snapshot ended without confirmation"),
                Ok(_) => {}
            }
        }
        anyhow::ensure!(chunk_reader.finished, "Missing snapshot end message");
        Ok(snap)
    })();

    let _ = write_general_connection_message(stream, &guid_disconnect, &[]);
    let snap_bytes = result?;

    on_progress(
        snap_bytes.len(),
        Some(snap_bytes.len()),
        "Built .snap file from native Unity Player stream",
    );
    Ok(snap_bytes)
}

/// Spawns a single-shot local Mock Unity Player server speaking native `GeneralConnection`
/// for end-to-end live capture testing.
pub fn spawn_mock_player_once(
    variant_b: bool,
) -> Result<(SocketAddr, std::thread::JoinHandle<Result<()>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let local_addr = listener.local_addr()?;

    let handle = std::thread::spawn(move || -> Result<()> {
        let (mut stream, _) = listener.accept()?;
        let snap = build_synthetic_unity_snapshot(variant_b);

        let player_info_guid = string_to_unity_guid(UNITY_GUID_PROFILER_PLAYER_INFO).unwrap();
        let mut info_payload = [0u8; 31];
        info_payload[0..4].copy_from_slice(&2u32.to_le_bytes());
        write_general_connection_message(&mut stream, &player_info_guid, &info_payload)?;

        let (req_guid, req_payload) = read_general_connection_message(&mut stream)?;
        let expected_req = string_to_unity_guid(UNITY_GUID_SNAPSHOT_REQUEST).unwrap();
        if req_guid != expected_req || req_payload.len() != 4 {
            bail!("Mock Unity Player received unexpected snapshot request");
        }

        let wire_stream = encode_snap_to_unity_stream(&snap)?;
        let begin_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_BEGIN).unwrap();
        let chunk_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_CHUNK).unwrap();
        let end_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_END).unwrap();

        write_general_connection_message(&mut stream, &begin_guid, &[])?;
        for chunk in wire_stream.chunks(1024) {
            write_general_connection_message(&mut stream, &chunk_guid, chunk)?;
        }
        write_general_connection_message(&mut stream, &end_guid, &[])?;
        Ok(())
    });

    Ok((local_addr, handle))
}
