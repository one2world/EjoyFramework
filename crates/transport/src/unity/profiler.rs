use crate::connection::{
    connect_to_unity_target, string_to_unity_guid, TargetEndpoint, UnityGeneralConnection,
    UNITY_GUID_PROFILER_DATA, UNITY_GUID_PROFILER_ENABLE_CAPTURE,
    UNITY_GUID_PROFILER_SET_DEEP_PROFILER, UNITY_GUID_PROFILER_SET_ENABLED_CATEGORIES,
    UNITY_GUID_PROFILER_SET_MEMORY_RECORD_MODE,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const PD3U_MAGIC_LE: u32 = 0x5533_4450;
const PD3U_MAGIC_BE: u32 = 0x5044_3355;
const PD3U_BLOCK_HEADER_SIG: u32 = 0xB10C_7EAD;
const PD3U_BLOCK_FOOTER_SIG: u32 = 0xB10C_F007;

/// Options for capturing live Unity CPU / Frame `Profiler` (`PD3U` `.raw`) data over `GeneralConnection`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfilerCaptureOptions {
    /// Stop once at least this many complete frames have been captured (`0` = rely on `duration` only).
    pub max_frames: usize,
    /// Maximum wall-clock capture duration before gracefully disabling the remote profiler.
    pub duration: Duration,
    /// Enable Unity Deep Profiler (`kProfilerSetDeepProfilerMode`, instruments all C# method calls).
    pub deep_profiler: bool,
    /// Memory allocation callstack mode (`0` = None, `1` = GC.Alloc, `2` = All allocations).
    pub memory_record_mode: u32,
    /// Enabled profiler categories (sent as null-terminated strings via `kProfilerSetEnabledCategories`).
    pub categories: Vec<String>,
    /// Per-read socket timeout while streaming frames.
    pub read_timeout: Duration,
}

impl Default for ProfilerCaptureOptions {
    fn default() -> Self {
        Self {
            max_frames: 120,
            duration: Duration::from_secs(10),
            deep_profiler: false,
            memory_record_mode: 0,
            categories: vec![
                "CPU".to_string(),
                "Memory".to_string(),
                "Rendering".to_string(),
                "Scripts".to_string(),
                "GC".to_string(),
                "Loading".to_string(),
                "Physics".to_string(),
                "Animation".to_string(),
                "UI".to_string(),
                "Audio".to_string(),
                "VSync".to_string(),
            ],
            read_timeout: Duration::from_secs(20),
        }
    }
}

/// Incremental scanner over accumulating `PD3U` stream bytes so we can count captured frames
/// in real time and stop cleanly on a `0xB10C_F007` block boundary!
struct LivePd3uScanner {
    header_parsed: bool,
    is_le: bool,
    data_version: u32,
    block_cursor: usize,
    seen_frames: HashSet<u32>,
    valid_blocks: usize,
}

impl LivePd3uScanner {
    fn new() -> Self {
        Self {
            header_parsed: false,
            is_le: true,
            data_version: 0,
            block_cursor: 0,
            seen_frames: HashSet::new(),
            valid_blocks: 0,
        }
    }

    fn read_u16(&self, b: &[u8]) -> u16 {
        let arr: [u8; 2] = b[0..2].try_into().unwrap();
        if self.is_le {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        }
    }

    fn read_u32(&self, b: &[u8]) -> u32 {
        let arr: [u8; 4] = b[0..4].try_into().unwrap();
        if self.is_le {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        }
    }

    fn read_u64(&self, b: &[u8]) -> u64 {
        let arr: [u8; 8] = b[0..8].try_into().unwrap();
        if self.is_le {
            u64::from_le_bytes(arr)
        } else {
            u64::from_be_bytes(arr)
        }
    }

    fn skip_len_str(&self, payload: &[u8], pos: &mut usize) -> bool {
        if *pos + 4 > payload.len() {
            return false;
        }
        let slen = self.read_u32(&payload[*pos..*pos + 4]) as usize;
        *pos += 4;
        if pos.saturating_add(slen) > payload.len() {
            return false;
        }
        *pos += slen;
        true
    }

    fn scan_session_block(&mut self, payload: &[u8]) {
        let mut pos = 0usize;
        while pos + 2 <= payload.len() {
            let op = self.read_u16(&payload[pos..pos + 2]);
            pos += 2;
            match op {
                0x0000 => {
                    // FrameInfo (`u32 flags`, `u64 ts`, `u32 frame_index` = 16 bytes)
                    if pos + 16 > payload.len() {
                        break;
                    }
                    let fidx = self.read_u32(&payload[pos + 12..pos + 16]);
                    pos += 16;
                    if fidx != u32::MAX {
                        self.seen_frames.insert(fidx);
                    }
                }
                0x0001 => {
                    // MarkerInfo (`u32 id`, `u16 flags`, `u16 cat`, `str`, `u8 meta_cnt`, `meta_cnt * (u16 + str)`)
                    if pos + 8 > payload.len() {
                        break;
                    }
                    pos += 8;
                    if !self.skip_len_str(payload, &mut pos) || pos >= payload.len() {
                        break;
                    }
                    let mcnt = payload[pos] as usize;
                    pos += 1;
                    let mut ok = true;
                    for _ in 0..mcnt {
                        if pos + 2 > payload.len() {
                            ok = false;
                            break;
                        }
                        pos += 2;
                        if !self.skip_len_str(payload, &mut pos) {
                            ok = false;
                            break;
                        }
                    }
                    if !ok {
                        break;
                    }
                }
                0x0008 => {
                    // MethodJitInfo (`u64`, `u64`, `u32`, `str`, `str`, `u32`)
                    if pos + 20 > payload.len() {
                        break;
                    }
                    pos += 20;
                    if !self.skip_len_str(payload, &mut pos)
                        || !self.skip_len_str(payload, &mut pos)
                        || pos + 4 > payload.len()
                    {
                        break;
                    }
                    pos += 4;
                }
                0x000A => {
                    // UnityNativeTypeInfo (`u32`, `u32`, `str`)
                    if pos + 8 > payload.len() {
                        break;
                    }
                    pos += 8;
                    if !self.skip_len_str(payload, &mut pos) {
                        break;
                    }
                }
                0x000B => {
                    // UnityObjectInfo (version-switched)
                    let head = if self.data_version >= 0x2026_0108 { 16 } else { 8 };
                    let tail = if self.data_version >= 0x2022_0328 { 24 } else { 8 };
                    if pos + head > payload.len() {
                        break;
                    }
                    pos += head;
                    if !self.skip_len_str(payload, &mut pos) || pos + tail > payload.len() {
                        break;
                    }
                    pos += tail;
                }
                0x000C => {
                    if pos + 24 > payload.len() {
                        break;
                    }
                    pos += 24;
                }
                0x0021 => {
                    // ThreadInfo (`u64`, `u64`, `u32`, `str`, `str`)
                    if pos + 20 > payload.len() {
                        break;
                    }
                    pos += 20;
                    if !self.skip_len_str(payload, &mut pos)
                        || !self.skip_len_str(payload, &mut pos)
                    {
                        break;
                    }
                }
                0x003E => {
                    // CategoryInfo (`u16`, `u16`, `u16`, `str`)
                    if pos + 6 > payload.len() {
                        break;
                    }
                    pos += 6;
                    if !self.skip_len_str(payload, &mut pos) {
                        break;
                    }
                }
                0x003F => {
                    if pos + 4 > payload.len() {
                        break;
                    }
                    pos += 4;
                }
                _ => break,
            }
        }
    }

    fn advance(&mut self, buf: &[u8]) {
        if !self.header_parsed {
            if buf.len() < 36 {
                return;
            }
            let raw_magic = u32::from_le_bytes(buf[0..4].try_into().unwrap());
            if raw_magic == PD3U_MAGIC_LE {
                self.is_le = buf[4] == 1;
            } else if raw_magic == PD3U_MAGIC_BE {
                self.is_le = false;
            } else {
                return;
            }
            let version = self.read_u32(&buf[8..12]);
            let hdr_len = if version >= 0x2021_1028 { 56 } else { 36 };
            if buf.len() < hdr_len {
                return;
            }
            self.data_version = version;
            self.header_parsed = true;
            self.block_cursor = hdr_len;
        }

        while self.block_cursor + 28 <= buf.len() {
            let hdr = &buf[self.block_cursor..self.block_cursor + 20];
            let sig = self.read_u32(&hdr[0..4]);
            if sig != PD3U_BLOCK_HEADER_SIG {
                break;
            }
            let thread_id = self.read_u64(&hdr[8..16]);
            let payload_size = self.read_u32(&hdr[16..20]) as usize;
            let total_block_bytes = 20usize.saturating_add(payload_size).saturating_add(8);
            if self.block_cursor + total_block_bytes > buf.len() {
                // Wait for remaining TCP packet(s) of this block
                break;
            }
            let footer_off = self.block_cursor + 20 + payload_size;
            let footer_sig = self.read_u32(&buf[footer_off + 4..footer_off + 8]);
            if footer_sig != PD3U_BLOCK_FOOTER_SIG {
                break;
            }

            let payload = &buf[self.block_cursor + 20..footer_off];
            if thread_id == u64::MAX {
                // Walk all Global Session opcodes so `FrameInfo` (`0x0000`) is detected even when
                // preceded by `CategoryInfo`, `MarkerInfo`, `ThreadInfo`, or `UnityObjectInfo`!
                self.scan_session_block(payload);
            } else if payload.len() >= 14 && self.read_u16(&payload[0..2]) == 0x0022 {
                let fidx = self.read_u32(&payload[2..6]);
                if fidx != u32::MAX {
                    self.seen_frames.insert(fidx);
                }
            }

            self.valid_blocks += 1;
            self.block_cursor += total_block_bytes;
        }
    }

    fn is_at_clean_block_boundary(&self, buf_len: usize) -> bool {
        self.header_parsed && self.block_cursor == buf_len && self.valid_blocks > 0
    }
}

/// Captures a live Unity `PD3U` (`.raw`) CPU/Frame Profiler stream over an active `GeneralConnection`.
pub fn capture_profiler_via_stream<S, F>(
    stream: S,
    options: &ProfilerCaptureOptions,
    mut on_progress: F,
) -> Result<Vec<u8>>
where
    S: Read + Write,
    F: FnMut(usize, usize, &str),
{
    let mut conn = UnityGeneralConnection::new(stream);
    let data_guid = string_to_unity_guid(UNITY_GUID_PROFILER_DATA).unwrap();

    if options.deep_profiler {
        conn.send_u32(UNITY_GUID_PROFILER_SET_DEEP_PROFILER, 1)
            .context("Failed to send kProfilerSetDeepProfilerMode")?;
    }
    if options.memory_record_mode > 0 {
        conn.send_u32(
            UNITY_GUID_PROFILER_SET_MEMORY_RECORD_MODE,
            options.memory_record_mode,
        )
        .context("Failed to send kProfilerSetMemoryRecordMode")?;
    }

    // `EnableConnectedProfiler(true)` sends `kProfilerEnableCaptureMessage` (`1` = Game mode enabled),
    // followed by optional `kProfilerSetEnabledCategories` null-terminated category names.
    conn.send_u32(UNITY_GUID_PROFILER_ENABLE_CAPTURE, 1)
        .context("Failed to send kProfilerEnableCaptureMessage(1) to Unity Player")?;

    if !options.categories.is_empty() {
        let mut cat_payload = Vec::new();
        for cat in &options.categories {
            cat_payload.extend_from_slice(cat.as_bytes());
            cat_payload.push(0);
        }
        let _ = conn.send_guid(UNITY_GUID_PROFILER_SET_ENABLED_CATEGORIES, &cat_payload);
    }

    on_progress(
        0,
        0,
        "Enabled Unity Profiler capture; streaming PD3U frame blocks...",
    );

    let mut raw_pd3u: Vec<u8> = Vec::with_capacity(4 * 1024 * 1024);
    let mut scanner = LivePd3uScanner::new();
    let started = Instant::now();

    loop {
        let (guid, pkt) = match conn.recv_next() {
            Ok(frame) => frame,
            Err(e) if !raw_pd3u.is_empty() && started.elapsed() >= options.duration => {
                // Timeout reached after collecting frames
                let _ = e;
                break;
            }
            Err(e) => {
                let _ = conn.send_u32(UNITY_GUID_PROFILER_ENABLE_CAPTURE, 0);
                let _ = conn.disconnect();
                return Err(e).context("Error receiving kProfilerDataMessage from Unity Player");
            }
        };

        if guid == data_guid && !pkt.is_empty() {
            raw_pd3u.extend_from_slice(&pkt);
            scanner.advance(&raw_pd3u);
            let frame_cnt = scanner.seen_frames.len();
            on_progress(
                raw_pd3u.len(),
                frame_cnt,
                "Streaming PD3U CPU Profiler frames...",
            );

            let reached_frames = options.max_frames > 0 && frame_cnt >= options.max_frames;
            let reached_time = started.elapsed() >= options.duration && frame_cnt >= 1;
            if (reached_frames || reached_time)
                && scanner.is_at_clean_block_boundary(raw_pd3u.len())
            {
                break;
            }
            // Safety cap if a giant multi-packet block is finishing right after deadline
            if started.elapsed() >= options.duration + Duration::from_secs(3)
                && scanner.valid_blocks > 0
            {
                raw_pd3u.truncate(scanner.block_cursor);
                break;
            }
        }
    }

    // Gracefully disable profiling on the remote Player and disconnect
    let _ = conn.send_u32(UNITY_GUID_PROFILER_ENABLE_CAPTURE, 0);
    if options.deep_profiler {
        let _ = conn.send_u32(UNITY_GUID_PROFILER_SET_DEEP_PROFILER, 0);
    }
    let _ = conn.disconnect();

    if raw_pd3u.len() < 36 {
        bail!(
            "Captured empty or truncated PD3U profiler stream ({} bytes)",
            raw_pd3u.len()
        );
    }

    on_progress(
        raw_pd3u.len(),
        scanner.seen_frames.len(),
        "Completed Unity CPU Profiler capture and disabled remote overhead",
    );
    Ok(raw_pd3u)
}

/// Connects to any `TargetEndpoint` (Wi-Fi TCP, Android ADB USB, iOS `iproxy` USB, or LAN multicast)
/// and captures a live `.raw` (`PD3U`) CPU/Frame Profiler stream.
pub fn capture_profiler_from_endpoint<F>(
    endpoint: &TargetEndpoint,
    options: &ProfilerCaptureOptions,
    mut on_progress: F,
) -> Result<(String, Vec<u8>)>
where
    F: FnMut(usize, usize, &str),
{
    connect_to_unity_target(endpoint, options.read_timeout, |_addr, stream, _desc| {
        capture_profiler_via_stream(stream, options, &mut on_progress)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use byteorder::{LittleEndian, WriteBytesExt};

    #[test]
    fn live_pd3u_scanner_counts_frame_info_after_metadata_in_session_block() {
        let mut buf = Vec::new();
        buf.write_u32::<LittleEndian>(PD3U_MAGIC_LE).unwrap();
        buf.push(1);
        buf.push(0);
        buf.write_u16::<LittleEndian>(8).unwrap();
        buf.write_u32::<LittleEndian>(0x2026_0108).unwrap();
        buf.write_u64::<LittleEndian>(1).unwrap();
        buf.write_u64::<LittleEndian>(1).unwrap();
        buf.write_u64::<LittleEndian>(1).unwrap();
        for v in [6000u32, 6, 5, 1, 0] {
            buf.write_u32::<LittleEndian>(v).unwrap();
        }

        // Pack CategoryInfo (`0x003E`) + MarkerInfo (`0x0001`) + UnityObjectInfo (`0x000B` v2026) BEFORE two `FrameInfo` (`0x0000`) records!
        let mut payload = Vec::new();
        payload.write_u16::<LittleEndian>(0x003E).unwrap();
        payload.write_u16::<LittleEndian>(1).unwrap();
        payload.write_u16::<LittleEndian>(0).unwrap();
        payload.write_u16::<LittleEndian>(0).unwrap();
        payload.write_u32::<LittleEndian>(3).unwrap();
        payload.extend_from_slice(b"CPU");

        payload.write_u16::<LittleEndian>(0x0001).unwrap();
        payload.write_u32::<LittleEndian>(10).unwrap();
        payload.write_u16::<LittleEndian>(0).unwrap();
        payload.write_u16::<LittleEndian>(1).unwrap();
        payload.write_u32::<LittleEndian>(6).unwrap();
        payload.extend_from_slice(b"Update");
        payload.push(0);

        payload.write_u16::<LittleEndian>(0x000B).unwrap();
        payload.write_i64::<LittleEndian>(101).unwrap();
        payload.write_i64::<LittleEndian>(0).unwrap();
        payload.write_u32::<LittleEndian>(4).unwrap();
        payload.extend_from_slice(b"Hero");
        payload.write_u32::<LittleEndian>(1).unwrap();
        payload.write_i32::<LittleEndian>(0).unwrap();
        payload.write_i64::<LittleEndian>(1024).unwrap();
        payload.write_u64::<LittleEndian>(0x1000).unwrap();

        for fidx in [200u32, 201u32] {
            payload.write_u16::<LittleEndian>(0x0000).unwrap();
            payload.write_u32::<LittleEndian>(1).unwrap();
            payload.write_u64::<LittleEndian>(10_000).unwrap();
            payload.write_u32::<LittleEndian>(fidx).unwrap();
        }

        buf.write_u32::<LittleEndian>(PD3U_BLOCK_HEADER_SIG).unwrap();
        buf.write_u32::<LittleEndian>(0).unwrap();
        buf.write_u64::<LittleEndian>(u64::MAX).unwrap();
        buf.write_u32::<LittleEndian>(payload.len() as u32).unwrap();
        buf.extend_from_slice(&payload);
        buf.write_u32::<LittleEndian>(payload.len() as u32).unwrap();
        buf.write_u32::<LittleEndian>(PD3U_BLOCK_FOOTER_SIG).unwrap();

        let mut scanner = LivePd3uScanner::new();
        scanner.advance(&buf);
        assert!(scanner.is_at_clean_block_boundary(buf.len()));
        assert_eq!(scanner.seen_frames.len(), 2);
        assert!(scanner.seen_frames.contains(&200));
        assert!(scanner.seen_frames.contains(&201));
    }
}
