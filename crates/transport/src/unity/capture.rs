pub use crate::connection::{
    connect_to_unity_target, dotnet_guid_bytes_to_uuid, read_general_connection_message,
    string_to_unity_guid, unity_guid_to_string, uuid_to_dotnet_guid_bytes,
    write_general_connection_message, TargetEndpoint, UnityGeneralConnection,
    GENERAL_CONNECTION_MAGIC, UNITY_GUID_DISCONNECT, UNITY_GUID_PROFILER_PLAYER_INFO,
    UNITY_GUID_SNAPSHOT_DATA_BEGIN, UNITY_GUID_SNAPSHOT_DATA_CHUNK, UNITY_GUID_SNAPSHOT_DATA_END,
    UNITY_GUID_SNAPSHOT_REQUEST, UNITY_GUID_SNAPSHOT_TERMINATE,
};
use crate::discovery::DEFAULT_DIRECT_AGENT_PORT;
use crate::native_stream::{deserialize_unity_snapshot_stream, encode_snap_to_unity_stream};
use anyhow::{anyhow, bail, Context, Result};
use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;
use unity_snap_format::{build_synthetic_unity_snapshot, CaptureFlags};
use uuid::Uuid;

pub const UMP_MAGIC: &[u8; 4] = b"UMP1";

/// Deterministic `System.Guid` values shared between `profiler-transport` and `UnityProfilerAgent.cs`
/// for optional Release-build custom C# framing.
pub const GUID_CAPTURE_REQUEST: &str = "d8a1c740-5b2e-4f91-9a3c-112233445566";
pub const GUID_CAPTURE_CHUNK: &str = "d8a1c741-5b2e-4f91-9a3c-112233445566";
pub const GUID_CAPTURE_COMPLETE: &str = "d8a1c742-5b2e-4f91-9a3c-112233445566";
pub const GUID_CAPTURE_ERROR: &str = "d8a1c743-5b2e-4f91-9a3c-112233445566";

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureProtocol {
    /// Smart auto-selection: uses zero-script `NativeUnityPlayer` on standard Unity Player ports / USB tunnels,
    /// and `DirectAgent` (`UMP1`) when connecting to port `56500`.
    Auto,
    /// Zero-C#-script native Unity Editor <-> Development Player `GeneralConnection` + `MemorySnapshotProcess` wire protocol!
    NativeUnityPlayer,
    /// Direct `UMP1` TCP framing (`UnityProfilerAgent.cs` listener for non-Development Release builds).
    DirectAgent,
    /// Custom `PlayerConnection` `[16B System.Guid LE][4B size LE][payload]` framing.
    PlayerConnectionGuid,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaptureOptions {
    pub capture_flags: CaptureFlags,
    pub force_gc_collect: bool,
    pub protocol: CaptureProtocol,
    pub timeout: Duration,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            capture_flags: CaptureFlags::all(),
            force_gc_collect: true,
            protocol: CaptureProtocol::Auto,
            timeout: Duration::from_secs(120),
        }
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AgentCommand {
    Ping = 1,
    TakeSnapshot = 2,
    ForceGcAndSnapshot = 3,
}

#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AgentFrameStatus {
    Progress = 0,
    SnapshotChunk = 1,
    SnapshotComplete = 2,
    Pong = 3,
    Error = 0xFF,
}

/// Connects to any `TargetEndpoint` (Wi-Fi TCP, Android ADB USB, iOS `iproxy` USB, or LAN multicast)
/// and captures a `.snap` memory snapshot.
pub fn capture_snapshot_from_endpoint<F>(
    endpoint: &TargetEndpoint,
    options: &CaptureOptions,
    mut on_progress: F,
) -> Result<(String, Vec<u8>)>
where
    F: FnMut(usize, Option<usize>, &str),
{
    connect_to_unity_target(endpoint, options.timeout, |addr, mut stream, _desc| {
        let effective_proto = match options.protocol {
            CaptureProtocol::Auto => {
                if addr.port() == DEFAULT_DIRECT_AGENT_PORT {
                    CaptureProtocol::DirectAgent
                } else {
                    CaptureProtocol::NativeUnityPlayer
                }
            }
            explicit => explicit,
        };
        match effective_proto {
            CaptureProtocol::NativeUnityPlayer | CaptureProtocol::Auto => {
                capture_via_native_unity_player(&mut stream, options, &mut on_progress)
            }
            CaptureProtocol::DirectAgent => {
                capture_via_direct_agent(&mut stream, options, &mut on_progress)
            }
            CaptureProtocol::PlayerConnectionGuid => {
                capture_via_player_connection(&mut stream, options, &mut on_progress)
            }
        }
    })
}

/// Connects to a running Unity Player (over LAN Wi-Fi or `adb forward` / `iproxy` USB tunnel)
/// and captures a `.snap` memory snapshot.
pub fn capture_snapshot_from_player<F>(
    addr: SocketAddr,
    options: &CaptureOptions,
    mut on_progress: F,
) -> Result<Vec<u8>>
where
    F: FnMut(usize, Option<usize>, &str),
{
    let effective_proto = match options.protocol {
        CaptureProtocol::Auto => {
            if addr.port() == DEFAULT_DIRECT_AGENT_PORT {
                CaptureProtocol::DirectAgent
            } else {
                CaptureProtocol::NativeUnityPlayer
            }
        }
        explicit => explicit,
    };

    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
        .with_context(|| format!("Failed to connect to Unity target at {addr}"))?;
    stream.set_read_timeout(Some(options.timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    stream.set_nodelay(true)?;

    match effective_proto {
        CaptureProtocol::NativeUnityPlayer | CaptureProtocol::Auto => {
            capture_via_native_unity_player(&mut stream, options, &mut on_progress)
        }
        CaptureProtocol::DirectAgent => {
            capture_via_direct_agent(&mut stream, options, &mut on_progress)
        }
        CaptureProtocol::PlayerConnectionGuid => {
            capture_via_player_connection(&mut stream, options, &mut on_progress)
        }
    }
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
                // Ignore unrelated runtime messages (`kProfilerPlayerInfoMessage`, Player logs, etc.)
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

    // Send 4-byte LE `capture_flags` payload to `MemorySnapshotManager::OnEditorMemorySnapshotRequestMessage`
    let flags_le = options.capture_flags.bits().to_le_bytes();
    write_general_connection_message(stream, &req_guid, &flags_le)
        .context("Failed to send kMessageSnapshotRequest to Unity Player")?;
    on_progress(
        0,
        None,
        "Connected to Unity GeneralConnection; sent kMessageSnapshotRequest...",
    );

    let snap_bytes = {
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

        // Drain until `kMessageSnapshotDataEnd` if not yet consumed
        let mut drain = [0u8; 256];
        while !chunk_reader.finished {
            match chunk_reader.read(&mut drain) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        snap
    };

    // Best-effort graceful disconnect so Unity Player immediately frees `m_ConnectedProfiler`
    let _ = write_general_connection_message(stream, &guid_disconnect, &[]);

    on_progress(
        snap_bytes.len(),
        Some(snap_bytes.len()),
        "Built .snap file from native Unity Player stream",
    );
    Ok(snap_bytes)
}

pub fn capture_via_direct_agent<S, F>(
    stream: &mut S,
    options: &CaptureOptions,
    on_progress: &mut F,
) -> Result<Vec<u8>>
where
    S: Read + Write,
    F: FnMut(usize, Option<usize>, &str),
{
    let cmd = if options.force_gc_collect {
        AgentCommand::ForceGcAndSnapshot
    } else {
        AgentCommand::TakeSnapshot
    };

    stream.write_all(UMP_MAGIC)?;
    stream.write_u8(cmd as u8)?;
    stream.write_u32::<LittleEndian>(options.capture_flags.bits())?;
    stream.write_u32::<LittleEndian>(0)?; // reserved metadata length
    stream.flush()?;

    let mut snapshot_bytes: Vec<u8> = Vec::new();
    let mut expected_total: Option<usize> = None;

    loop {
        let mut magic = [0u8; 4];
        stream.read_exact(&mut magic)?;
        if &magic != UMP_MAGIC {
            bail!("Invalid UMP1 frame header from player: {:02X?}", magic);
        }
        let status = stream.read_u8()?;
        let len = stream.read_u32::<LittleEndian>()? as usize;
        if len > 512 * 1024 * 1024 {
            bail!("Refusing oversized frame ({len} bytes)");
        }
        let mut payload = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut payload)?;
        }

        match status {
            0 => {
                if payload.len() >= 8 {
                    let total = u64::from_le_bytes(payload[..8].try_into().unwrap()) as usize;
                    if total > 0 {
                        expected_total = Some(total);
                    }
                    let msg = String::from_utf8_lossy(&payload[8..]);
                    on_progress(snapshot_bytes.len(), expected_total, &msg);
                }
            }
            1 => {
                snapshot_bytes.extend_from_slice(&payload);
                on_progress(
                    snapshot_bytes.len(),
                    expected_total,
                    "Streaming snapshot chunks...",
                );
            }
            2 => {
                on_progress(
                    snapshot_bytes.len(),
                    Some(snapshot_bytes.len()),
                    "Snapshot transfer complete",
                );
                break;
            }
            0xFF => {
                let err_msg = String::from_utf8_lossy(&payload);
                bail!("Unity Player reported snapshot failure: {err_msg}");
            }
            other => bail!("Unexpected UMP1 status code: {other}"),
        }
    }

    if snapshot_bytes.is_empty() {
        bail!("Received empty snapshot from player");
    }
    Ok(snapshot_bytes)
}

pub fn capture_via_player_connection<S, F>(
    stream: &mut S,
    options: &CaptureOptions,
    on_progress: &mut F,
) -> Result<Vec<u8>>
where
    S: Read + Write,
    F: FnMut(usize, Option<usize>, &str),
{
    let req_guid = uuid_to_dotnet_guid_bytes(Uuid::parse_str(GUID_CAPTURE_REQUEST).unwrap());
    let chunk_uuid = Uuid::parse_str(GUID_CAPTURE_CHUNK).unwrap();
    let done_uuid = Uuid::parse_str(GUID_CAPTURE_COMPLETE).unwrap();
    let err_uuid = Uuid::parse_str(GUID_CAPTURE_ERROR).unwrap();

    let mut req_payload = Vec::with_capacity(5);
    req_payload.write_u32::<LittleEndian>(options.capture_flags.bits())?;
    req_payload.write_u8(u8::from(options.force_gc_collect))?;

    write_player_connection_frame(stream, &req_guid, &req_payload)?;
    on_progress(0, None, "Sent PlayerConnection capture request GUID...");

    let mut snapshot_bytes = Vec::new();
    let mut expected_total: Option<usize> = None;

    loop {
        let (msg_uuid, payload) = read_player_connection_frame(stream)?;
        if msg_uuid == chunk_uuid {
            if payload.len() >= 8 {
                let total = u64::from_le_bytes(payload[..8].try_into().unwrap()) as usize;
                if total > 0 {
                    expected_total = Some(total);
                }
                snapshot_bytes.extend_from_slice(&payload[8..]);
                on_progress(
                    snapshot_bytes.len(),
                    expected_total,
                    "Receiving PlayerConnection chunks...",
                );
            }
        } else if msg_uuid == done_uuid {
            on_progress(
                snapshot_bytes.len(),
                Some(snapshot_bytes.len()),
                "PlayerConnection snapshot complete",
            );
            break;
        } else if msg_uuid == err_uuid {
            let msg = String::from_utf8_lossy(&payload);
            bail!("PlayerConnection remote error: {msg}");
        }
    }

    if snapshot_bytes.is_empty() {
        return Err(anyhow!("Received 0 bytes from PlayerConnection capture"));
    }
    Ok(snapshot_bytes)
}

pub fn write_player_connection_frame(
    stream: &mut impl Write,
    guid_le: &[u8; 16],
    payload: &[u8],
) -> Result<()> {
    stream.write_all(guid_le)?;
    stream.write_u32::<LittleEndian>(payload.len() as u32)?;
    stream.write_all(payload)?;
    stream.flush()?;
    Ok(())
}

pub fn read_player_connection_frame(stream: &mut impl Read) -> Result<(Uuid, Vec<u8>)> {
    let mut guid_bytes = [0u8; 16];
    stream.read_exact(&mut guid_bytes)?;
    let len = stream.read_u32::<LittleEndian>()? as usize;
    if len > 512 * 1024 * 1024 {
        bail!("Oversized PlayerConnection frame: {len} bytes");
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((dotnet_guid_bytes_to_uuid(&guid_bytes), payload))
}

/// Spawns a single-shot local Mock Unity Player server speaking `NativeUnityPlayer` (`GeneralConnection`),
/// `DirectAgent` (`UMP1`), or `PlayerConnectionGuid` for end-to-end live capture testing!
pub fn spawn_mock_player_once(
    protocol: CaptureProtocol,
    variant_b: bool,
) -> Result<(SocketAddr, std::thread::JoinHandle<Result<()>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let local_addr = listener.local_addr()?;

    let handle = std::thread::spawn(move || -> Result<()> {
        let (mut stream, _) = listener.accept()?;
        let snap = build_synthetic_unity_snapshot(variant_b);
        match protocol {
            CaptureProtocol::NativeUnityPlayer | CaptureProtocol::Auto => {
                // 1. Just like real Unity `ProfilerConnection::HandleConnectionMessage`, immediately send
                //    an unsolicited 31-byte `kProfilerPlayerInfoMessage` on TCP accept!
                let player_info_guid =
                    string_to_unity_guid(UNITY_GUID_PROFILER_PLAYER_INFO).unwrap();
                let mut info_payload = [0u8; 31];
                info_payload[0..4].copy_from_slice(&2u32.to_le_bytes());
                write_general_connection_message(&mut stream, &player_info_guid, &info_payload)?;

                // 2. Read `kMessageSnapshotRequest`
                let (req_guid, req_payload) = read_general_connection_message(&mut stream)?;
                let expected_req = string_to_unity_guid(UNITY_GUID_SNAPSHOT_REQUEST).unwrap();
                if req_guid != expected_req || req_payload.len() != 4 {
                    bail!("Mock Unity Player received unexpected snapshot request");
                }

                // 3. Stream `Begin` -> `Chunk*` -> `End` carrying linear `MemorySnapshotProcess` bytes!
                let wire_stream = encode_snap_to_unity_stream(&snap)?;
                let begin_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_BEGIN).unwrap();
                let chunk_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_CHUNK).unwrap();
                let end_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_END).unwrap();

                write_general_connection_message(&mut stream, &begin_guid, &[])?;
                for chunk in wire_stream.chunks(1024) {
                    write_general_connection_message(&mut stream, &chunk_guid, chunk)?;
                }
                write_general_connection_message(&mut stream, &end_guid, &[])?;
            }
            CaptureProtocol::DirectAgent => {
                let mut hdr = [0u8; 13];
                stream.read_exact(&mut hdr)?;
                let mut prog = Vec::new();
                prog.write_u64::<LittleEndian>(snap.len() as u64)?;
                prog.extend_from_slice(b"Capturing synthetic player heap...");
                stream.write_all(UMP_MAGIC)?;
                stream.write_u8(AgentFrameStatus::Progress as u8)?;
                stream.write_u32::<LittleEndian>(prog.len() as u32)?;
                stream.write_all(&prog)?;

                for chunk in snap.chunks(1024) {
                    stream.write_all(UMP_MAGIC)?;
                    stream.write_u8(AgentFrameStatus::SnapshotChunk as u8)?;
                    stream.write_u32::<LittleEndian>(chunk.len() as u32)?;
                    stream.write_all(chunk)?;
                }

                stream.write_all(UMP_MAGIC)?;
                stream.write_u8(AgentFrameStatus::SnapshotComplete as u8)?;
                stream.write_u32::<LittleEndian>(0)?;
                stream.flush()?;
            }
            CaptureProtocol::PlayerConnectionGuid => {
                let (_req_uuid, _req_payload) = read_player_connection_frame(&mut stream)?;
                let chunk_guid =
                    uuid_to_dotnet_guid_bytes(Uuid::parse_str(GUID_CAPTURE_CHUNK).unwrap());
                let done_guid =
                    uuid_to_dotnet_guid_bytes(Uuid::parse_str(GUID_CAPTURE_COMPLETE).unwrap());

                for chunk in snap.chunks(1024) {
                    let mut p = Vec::with_capacity(8 + chunk.len());
                    p.write_u64::<LittleEndian>(snap.len() as u64)?;
                    p.extend_from_slice(chunk);
                    write_player_connection_frame(&mut stream, &chunk_guid, &p)?;
                }
                write_player_connection_frame(&mut stream, &done_guid, &[])?;
            }
        }
        Ok(())
    });

    Ok((local_addr, handle))
}
