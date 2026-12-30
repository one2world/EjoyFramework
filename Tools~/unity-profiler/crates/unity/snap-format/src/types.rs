use bitflags::bitflags;
use byteorder::{LittleEndian, ReadBytesExt};
use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

pub const HEADER_SIGNATURE: u32 = 0xAEAB_CDCD;
pub const DIRECTORY_SIGNATURE: u32 = 0xCDCD_AEAB;
pub const FOOTER_SIGNATURE: u32 = 0xABCD_CDAE;
pub const CHAPTER_SECTION_VERSION: u32 = 0x2017_0724;
pub const BLOCK_SECTION_VERSION: u32 = 0x2017_0724;

/// Format version constants from `IReader.cs`.
pub mod format_version {
    pub const SNAPSHOT_MIN_SUPPORTED: u32 = 8;
    pub const STREAMING_MANAGED_MEMORY: u32 = 9;
    pub const NATIVE_CONNECTIONS_AS_INSTANCE_IDS: u32 = 10;
    pub const PROFILE_TARGET_INFO_AND_MEM_STATS: u32 = 11;
    pub const MEM_LABEL_SIZE_AND_HEAP_ID: u32 = 12;
    pub const SCENE_ROOTS_AND_ASSET_BUNDLES: u32 = 13;
    pub const GFX_RESOURCE_REFERENCES_AND_ALLOCATORS: u32 = 14;
    pub const NATIVE_OBJECT_META_DATA: u32 = 15;
    pub const SYSTEM_MEMORY_REGIONS: u32 = 16;
    pub const SYSTEM_MEMORY_RESIDENT_PAGES: u32 = 17;
    pub const ENTITY_ID_AS_8_BYTE_STRUCTS: u32 = 18;
    pub const MANAGED_OBJECTS_AND_REFERENCES: u32 = 19;
    pub const SNAPSHOT_MAX_SUPPORTED: u32 = 19;
}

macro_rules! impl_bitflags_serde {
    ($t:ty, $raw:ty) => {
        impl Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.bits().serialize(serializer)
            }
        }
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = <$raw>::deserialize(deserializer)?;
                Ok(Self::from_bits_truncate(raw))
            }
        }
    };
}

bitflags! {
    #[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
    pub struct CaptureFlags: u32 {
        const MANAGED_OBJECTS         = 1 << 0;
        const NATIVE_OBJECTS          = 1 << 1;
        const NATIVE_ALLOCATIONS      = 1 << 2;
        const NATIVE_ALLOCATION_SITES = 1 << 3;
        const NATIVE_STACK_TRACES     = 1 << 4;
    }
}
impl_bitflags_serde!(CaptureFlags, u32);

bitflags! {
    #[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
    pub struct ObjectFlags: i32 {
        const IS_DONT_DESTROY_ON_LOAD = 0x01;
        const IS_PERSISTENT           = 0x02;
        const IS_MANAGER              = 0x04;
        const IS_ROOT                 = 0x08;
        const IS_TEMPORARILY_MARKED   = 0x10;
    }
}
impl_bitflags_serde!(ObjectFlags, i32);

bitflags! {
    #[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
    pub struct HideFlags: i32 {
        const NONE                          = 0;
        const HIDE_IN_HIERARCHY             = 1 << 0;
        const HIDE_IN_INSPECTOR             = 1 << 1;
        const DONT_SAVE_IN_EDITOR           = 1 << 2;
        const NOT_EDITABLE                  = 1 << 3;
        const DONT_SAVE_IN_BUILD            = 1 << 4;
        const DONT_UNLOAD_UNUSED_ASSET      = 1 << 5;
        const NATIVE_DONT_ALLOW_DESTRUCTION = 1 << 6;
    }
}
impl_bitflags_serde!(HideFlags, i32);

bitflags! {
    #[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
    pub struct TypeFlags: i32 {
        const NONE       = 0;
        const VALUE_TYPE = 1 << 0;
        const ARRAY      = 1 << 1;
    }
}
impl_bitflags_serde!(TypeFlags, i32);

impl TypeFlags {
    pub fn from_raw_with_rank(raw: i32) -> (Self, usize) {
        let rank = ((raw as u32) >> 16) as usize;
        let base = Self::from_bits_truncate(raw & 0xFFFF);
        (base, if rank == 0 && base.contains(Self::ARRAY) { 1 } else { rank })
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualMachineInformation {
    pub pointer_size: u32,
    pub object_header_size: u32,
    pub array_header_size: u32,
    pub array_bounds_offset_in_header: u32,
    pub array_size_offset_in_header: u32,
    pub allocation_granularity: u32,
}

impl VirtualMachineInformation {
    pub fn from_le_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 24 {
            return None;
        }
        let mut cur = Cursor::new(bytes);
        Some(Self {
            pointer_size: cur.read_u32::<LittleEndian>().ok()?,
            object_header_size: cur.read_u32::<LittleEndian>().ok()?,
            array_header_size: cur.read_u32::<LittleEndian>().ok()?,
            array_bounds_offset_in_header: cur.read_u32::<LittleEndian>().ok()?,
            array_size_offset_in_header: cur.read_u32::<LittleEndian>().ok()?,
            allocation_granularity: cur.read_u32::<LittleEndian>().ok()?,
        })
    }

    pub fn to_le_bytes(&self) -> [u8; 24] {
        let mut out = [0u8; 24];
        out[0..4].copy_from_slice(&self.pointer_size.to_le_bytes());
        out[4..8].copy_from_slice(&self.object_header_size.to_le_bytes());
        out[8..12].copy_from_slice(&self.array_header_size.to_le_bytes());
        out[12..16].copy_from_slice(&self.array_bounds_offset_in_header.to_le_bytes());
        out[16..20].copy_from_slice(&self.array_size_offset_in_header.to_le_bytes());
        out[20..24].copy_from_slice(&self.allocation_granularity.to_le_bytes());
        out
    }

    pub fn il2cpp_64() -> Self {
        Self {
            pointer_size: 8,
            object_header_size: 16,
            array_header_size: 32,
            array_bounds_offset_in_header: 16,
            array_size_offset_in_header: 24,
            allocation_granularity: 16,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProfileTargetInfo {
    pub session_guid: u32,
    pub runtime_platform: i32,
    pub graphics_device_type: i32,
    pub total_physical_memory: u64,
    pub total_graphics_memory: u64,
    pub scripting_backend: i32,
    pub time_since_startup: f64,
    pub unity_version: String,
    pub product_name: String,
    pub scalable_buffer_manager_width: f32,
    pub scalable_buffer_manager_height: f32,
}

impl ProfileTargetInfo {
    /// Parses the 520-byte `ProfileTargetInfo` struct (also gracefully accepts 512-byte buffers).
    pub fn from_le_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 336 {
            return None;
        }
        let session_guid = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
        let runtime_platform = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
        let graphics_device_type = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
        // 12..16: 4-byte natural 8-byte alignment pad
        let total_physical_memory = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
        let total_graphics_memory = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
        let scripting_backend = i32::from_le_bytes(bytes[32..36].try_into().ok()?);
        // 36..40: 4-byte natural 8-byte alignment pad
        let time_since_startup = f64::from_le_bytes(bytes[40..48].try_into().ok()?);

        let uv_len = (u32::from_le_bytes(bytes[48..52].try_into().ok()?) as usize).min(16);
        let unity_version = String::from_utf8_lossy(&bytes[52..52 + uv_len])
            .trim_end_matches('\0')
            .to_string();

        let pn_len = (u32::from_le_bytes(bytes[68..72].try_into().ok()?) as usize).min(256);
        let product_name = String::from_utf8_lossy(&bytes[72..72 + pn_len])
            .trim_end_matches('\0')
            .to_string();

        let scalable_buffer_manager_width = f32::from_le_bytes(bytes[328..332].try_into().ok()?);
        let scalable_buffer_manager_height = f32::from_le_bytes(bytes[332..336].try_into().ok()?);

        Some(Self {
            session_guid,
            runtime_platform,
            graphics_device_type,
            total_physical_memory,
            total_graphics_memory,
            scripting_backend,
            time_since_startup,
            unity_version,
            product_name,
            scalable_buffer_manager_width,
            scalable_buffer_manager_height,
        })
    }

    pub fn to_le_bytes(&self) -> [u8; 520] {
        let mut out = [0u8; 520];
        out[0..4].copy_from_slice(&self.session_guid.to_le_bytes());
        out[4..8].copy_from_slice(&self.runtime_platform.to_le_bytes());
        out[8..12].copy_from_slice(&self.graphics_device_type.to_le_bytes());
        out[16..24].copy_from_slice(&self.total_physical_memory.to_le_bytes());
        out[24..32].copy_from_slice(&self.total_graphics_memory.to_le_bytes());
        out[32..36].copy_from_slice(&self.scripting_backend.to_le_bytes());
        out[40..48].copy_from_slice(&self.time_since_startup.to_le_bytes());

        let uv_bytes = self.unity_version.as_bytes();
        let uv_len = uv_bytes.len().min(16);
        out[48..52].copy_from_slice(&(uv_len as u32).to_le_bytes());
        out[52..52 + uv_len].copy_from_slice(&uv_bytes[..uv_len]);

        let pn_bytes = self.product_name.as_bytes();
        let pn_len = pn_bytes.len().min(256);
        out[68..72].copy_from_slice(&(pn_len as u32).to_le_bytes());
        out[72..72 + pn_len].copy_from_slice(&pn_bytes[..pn_len]);

        out[328..332].copy_from_slice(&self.scalable_buffer_manager_width.to_le_bytes());
        out[332..336].copy_from_slice(&self.scalable_buffer_manager_height.to_le_bytes());
        out
    }

    pub fn platform_name(&self) -> &'static str {
        runtime_platform_name(self.runtime_platform)
    }

    pub fn is_editor_capture(&self) -> bool {
        // Official Unity `RuntimePlatform` Editor enum values:
        // 0 = OSXEditor, 7 = WindowsEditor, 16 = LinuxEditor
        matches!(self.runtime_platform, 0 | 7 | 16)
    }

    pub fn is_android(&self) -> bool {
        self.runtime_platform == 11
    }

    pub fn scripting_backend_name(&self) -> &'static str {
        match self.scripting_backend {
            0 => "Mono2x",
            1 => "IL2CPP",
            2 => "WinRTDotNET",
            _ => "Unknown",
        }
    }
}

/// Official Unity `UnityEngine.RuntimePlatform` enum mapping (`0..=50`).
pub fn runtime_platform_name(code: i32) -> &'static str {
    match code {
        0 => "OSXEditor",
        1 => "OSXPlayer",
        2 => "WindowsPlayer",
        7 => "WindowsEditor",
        8 => "IPhonePlayer",
        11 => "Android",
        13 => "LinuxPlayer",
        16 => "LinuxEditor",
        17 => "WebGLPlayer",
        18 => "WSAPlayerX86",
        19 => "WSAPlayerX64",
        20 => "WSAPlayerARM",
        25 => "PS4",
        27 => "XboxOne",
        31 => "tvOS",
        32 => "Switch",
        33 => "Lumin",
        34 => "Stadia",
        35 => "CloudRendering",
        36 => "GameCoreXboxSeries",
        37 => "GameCoreXboxOne",
        38 => "PS5",
        39 => "EmbeddedLinuxArm64",
        40 => "EmbeddedLinuxArm32",
        41 => "EmbeddedLinuxX64",
        42 => "EmbeddedLinuxX86",
        43 => "LinuxServer",
        44 => "WindowsServer",
        45 => "OSXServer",
        46 => "QNXArm32",
        47 => "QNXArm64",
        48 => "QNXX64",
        49 => "QNXX86",
        50 => "VisionOS",
        _ => "UnknownPlatform",
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProfileTargetMemoryStats {
    pub total_virtual_memory: u64,
    pub total_used_memory: u64,
    pub total_reserved_memory: u64,
    pub temp_allocator_used_memory: u64,
    pub graphics_used_memory: u64,
    pub audio_used_memory: u64,
    pub gc_heap_used_memory: u64,
    pub gc_heap_reserved_memory: u64,
    pub profiler_used_memory: u64,
    pub profiler_reserved_memory: u64,
    pub memory_profiler_used_memory: u64,
    pub memory_profiler_reserved_memory: u64,
    pub free_block_bucket_count: u32,
    pub free_block_buckets: Vec<u32>,
}

impl ProfileTargetMemoryStats {
    pub fn from_le_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 228 {
            return None;
        }
        let mut cur = Cursor::new(bytes);
        let total_virtual_memory = cur.read_u64::<LittleEndian>().ok()?;
        let total_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let total_reserved_memory = cur.read_u64::<LittleEndian>().ok()?;
        let temp_allocator_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let graphics_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let audio_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let gc_heap_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let gc_heap_reserved_memory = cur.read_u64::<LittleEndian>().ok()?;
        let profiler_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let profiler_reserved_memory = cur.read_u64::<LittleEndian>().ok()?;
        let memory_profiler_used_memory = cur.read_u64::<LittleEndian>().ok()?;
        let memory_profiler_reserved_memory = cur.read_u64::<LittleEndian>().ok()?;
        let free_block_bucket_count = cur.read_u32::<LittleEndian>().ok()?;
        let mut free_block_buckets = Vec::with_capacity(32);
        for _ in 0..32 {
            free_block_buckets.push(cur.read_u32::<LittleEndian>().ok()?);
        }
        Some(Self {
            total_virtual_memory,
            total_used_memory,
            total_reserved_memory,
            temp_allocator_used_memory,
            graphics_used_memory,
            audio_used_memory,
            gc_heap_used_memory,
            gc_heap_reserved_memory,
            profiler_used_memory,
            profiler_reserved_memory,
            memory_profiler_used_memory,
            memory_profiler_reserved_memory,
            free_block_bucket_count,
            free_block_buckets,
        })
    }

    pub fn to_le_bytes(&self) -> [u8; 264] {
        let mut out = [0u8; 264];
        out[0..8].copy_from_slice(&self.total_virtual_memory.to_le_bytes());
        out[8..16].copy_from_slice(&self.total_used_memory.to_le_bytes());
        out[16..24].copy_from_slice(&self.total_reserved_memory.to_le_bytes());
        out[24..32].copy_from_slice(&self.temp_allocator_used_memory.to_le_bytes());
        out[32..40].copy_from_slice(&self.graphics_used_memory.to_le_bytes());
        out[40..48].copy_from_slice(&self.audio_used_memory.to_le_bytes());
        out[48..56].copy_from_slice(&self.gc_heap_used_memory.to_le_bytes());
        out[56..64].copy_from_slice(&self.gc_heap_reserved_memory.to_le_bytes());
        out[64..72].copy_from_slice(&self.profiler_used_memory.to_le_bytes());
        out[72..80].copy_from_slice(&self.profiler_reserved_memory.to_le_bytes());
        out[80..88].copy_from_slice(&self.memory_profiler_used_memory.to_le_bytes());
        out[88..96].copy_from_slice(&self.memory_profiler_reserved_memory.to_le_bytes());
        out[96..100].copy_from_slice(&self.free_block_bucket_count.to_le_bytes());
        for (i, &val) in self.free_block_buckets.iter().take(32).enumerate() {
            let off = 100 + i * 4;
            out[off..off + 4].copy_from_slice(&val.to_le_bytes());
        }
        out
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SystemMemoryType {
    Private = 0,
    Mapped = 1,
    Shared = 2,
    Device = 3,
    Unknown = 255,
}

impl SystemMemoryType {
    pub fn from_u16(v: u16) -> Self {
        match v {
            0 => Self::Private,
            1 => Self::Mapped,
            2 => Self::Shared,
            3 => Self::Device,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UserMetadata {
    pub description: String,
    pub legacy_platform: Option<String>,
    pub custom_data: Vec<u8>,
}

impl UserMetadata {
    pub fn parse(buffer: &[u8], format_version: u32) -> Self {
        if buffer.len() < 4 {
            return Self::default();
        }
        let desc_chars = i32::from_le_bytes(buffer[0..4].try_into().unwrap_or([0; 4])).max(0) as usize;
        let mut offset = 4;
        let desc_bytes = desc_chars.saturating_mul(2);
        let description = if desc_chars > 0 && offset + desc_bytes <= buffer.len() {
            let u16s: Vec<u16> = buffer[offset..offset + desc_bytes]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            offset += desc_bytes;
            String::from_utf16_lossy(&u16s)
        } else {
            String::new()
        };

        if offset + 4 > buffer.len() {
            return Self {
                description,
                legacy_platform: None,
                custom_data: Vec::new(),
            };
        }

        let second_len = i32::from_le_bytes(buffer[offset..offset + 4].try_into().unwrap_or([0; 4])).max(0) as usize;
        offset += 4;

        if format_version < format_version::PROFILE_TARGET_INFO_AND_MEM_STATS {
            let plat_bytes = second_len.saturating_mul(2);
            let legacy_platform = if second_len > 0 && offset + plat_bytes <= buffer.len() {
                let u16s: Vec<u16> = buffer[offset..offset + plat_bytes]
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                Some(String::from_utf16_lossy(&u16s))
            } else {
                None
            };
            Self {
                description,
                legacy_platform,
                custom_data: Vec::new(),
            }
        } else {
            let end = (offset + second_len).min(buffer.len());
            Self {
                description,
                legacy_platform: None,
                custom_data: buffer[offset..end].to_vec(),
            }
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let utf16: Vec<u16> = self.description.encode_utf16().collect();
        let mut buf = Vec::with_capacity(12 + utf16.len() * 2 + self.custom_data.len());
        buf.extend_from_slice(&(utf16.len() as i32).to_le_bytes());
        for ch in utf16 {
            buf.extend_from_slice(&ch.to_le_bytes());
        }
        buf.extend_from_slice(&(self.custom_data.len() as i32).to_le_bytes());
        buf.extend_from_slice(&self.custom_data);
        buf.extend_from_slice(&0i32.to_le_bytes());
        buf
    }
}

/// Converts .NET `DateTime.Ticks` (100ns intervals since 0001-01-01T00:00:00Z) to `DateTime<Utc>`.
pub fn dotnet_ticks_to_utc(ticks: i64) -> Option<DateTime<Utc>> {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    if ticks <= 0 {
        return None;
    }
    let delta_ticks = ticks - UNIX_EPOCH_TICKS;
    let secs = delta_ticks.div_euclid(10_000_000);
    let nanos = (delta_ticks.rem_euclid(10_000_000) * 100) as u32;
    Utc.timestamp_opt(secs, nanos).single()
}

pub fn utc_to_dotnet_ticks(dt: DateTime<Utc>) -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    UNIX_EPOCH_TICKS + dt.timestamp() * 10_000_000 + (dt.timestamp_subsec_nanos() as i64) / 100
}

/// Decoded per-NativeObject metadata introduced in FormatVersion 15 (`MetaDataHelpers.cs`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum NativeObjectMeta {
    Texture {
        texture_format: i32,
        graphics_format: i32,
        width: i32,
        height: i32,
        mipmap_count: i32,
        is_readable: bool,
    },
    Texture2D {
        texture_format: i32,
        graphics_format: i32,
        width: i32,
        height: i32,
        mipmap_count: i32,
        is_readable: bool,
        mip_streaming: bool,
        loaded_mip_level: u8,
        streaming_info_size: i32,
        streaming_info_offset: u64,
        streaming_path: String,
    },
    Mesh {
        vertex_count: i32,
        index_count: u64,
        submesh_count: u64,
        bones: i32,
        index_format: u8,
        bones_per_vertex: u8,
        is_readable: bool,
    },
    RenderTexture {
        width: i32,
        height: i32,
        color_format: i32,
        depth_stencil_format: i32,
        mipmap_count: i32,
        anti_aliasing: i32,
    },
    AudioClip {
        length_secs: f32,
        frequency: i32,
        bitrate: i32,
        samples: i32,
        channels: i8,
        load_type: i8,
    },
    Shader {
        num_variants: u64,
    },
    Raw {
        byte_len: usize,
    },
}

struct AlignedReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> AlignedReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn align4(&mut self) {
        let rem = self.pos % 4;
        if rem != 0 {
            self.pos += 4 - rem;
        }
    }

    fn read_bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.pos + len > self.buf.len() {
            return None;
        }
        let s = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        self.align4();
        Some(s)
    }

    fn read_i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.read_bytes(4)?.try_into().ok()?))
    }

    fn read_u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.read_bytes(8)?.try_into().ok()?))
    }

    fn read_string(&mut self) -> Option<String> {
        let len = self.read_i32()?.max(0) as usize;
        if len == 0 {
            return Some(String::new());
        }
        let bytes = self.read_bytes(len)?;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

impl NativeObjectMeta {
    pub fn decode(native_type_name: &str, bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 {
            return None;
        }
        let mut r = AlignedReader::new(bytes);
        let version = r.read_i32()?;
        match native_type_name {
            "Texture" if version == 1 => {
                let texture_format = r.read_i32()?;
                let graphics_format = r.read_i32()?;
                let width = r.read_i32()?;
                let height = r.read_i32()?;
                let mipmap_count = r.read_i32()?;
                let flags = r.read_bytes(3)?;
                Some(Self::Texture {
                    texture_format,
                    graphics_format,
                    width,
                    height,
                    mipmap_count,
                    is_readable: flags[0] != 0,
                })
            }
            "Texture2D" if version == 1 => {
                let texture_format = r.read_i32()?;
                let graphics_format = r.read_i32()?;
                let width = r.read_i32()?;
                let height = r.read_i32()?;
                let mipmap_count = r.read_i32()?;
                let flags = r.read_bytes(3)?;
                let streaming_info_size = r.read_i32().unwrap_or(0);
                let streaming_info_offset = r.read_u64().unwrap_or(0);
                let streaming_path = r.read_string().unwrap_or_default();
                Some(Self::Texture2D {
                    texture_format,
                    graphics_format,
                    width,
                    height,
                    mipmap_count,
                    is_readable: flags[0] != 0,
                    mip_streaming: flags[1] != 0,
                    loaded_mip_level: flags[2],
                    streaming_info_size,
                    streaming_info_offset,
                    streaming_path,
                })
            }
            "Mesh" if version == 1 => {
                let vertex_count = r.read_i32()?;
                let index_count = r.read_u64()?;
                let submesh_count = r.read_u64()?;
                let bones = r.read_i32()?;
                let flags = r.read_bytes(3)?;
                Some(Self::Mesh {
                    vertex_count,
                    index_count,
                    submesh_count,
                    bones,
                    index_format: flags[0],
                    bones_per_vertex: flags[1],
                    is_readable: flags[2] != 0,
                })
            }
            "RenderTexture" => {
                if version == 1 {
                    let _pad = r.read_i32()?;
                    let color_format = r.read_i32()?;
                    let width = r.read_i32()?;
                    let height = r.read_i32()?;
                    let mipmap_count = r.read_i32()?;
                    Some(Self::RenderTexture {
                        width,
                        height,
                        color_format,
                        depth_stencil_format: 0,
                        mipmap_count,
                        anti_aliasing: 1,
                    })
                } else {
                    let packed = r.read_bytes(22)?;
                    let width = i32::from_le_bytes(packed[0..4].try_into().ok()?);
                    let height = i32::from_le_bytes(packed[4..8].try_into().ok()?);
                    let color_format = i16::from_le_bytes(packed[8..10].try_into().ok()?) as i32;
                    let depth_stencil_format =
                        i16::from_le_bytes(packed[10..12].try_into().ok()?) as i32;
                    let mipmap_count = packed[12] as i8 as i32;
                    let anti_aliasing = packed[16] as i8 as i32;
                    Some(Self::RenderTexture {
                        width,
                        height,
                        color_format,
                        depth_stencil_format,
                        mipmap_count,
                        anti_aliasing,
                    })
                }
            }
            "AudioClip" if version == 1 => {
                let packed = r.read_bytes(21)?;
                let length_secs = f32::from_le_bytes(packed[0..4].try_into().ok()?);
                let frequency = i32::from_le_bytes(packed[4..8].try_into().ok()?);
                let bitrate = i32::from_le_bytes(packed[8..12].try_into().ok()?);
                let samples = i32::from_le_bytes(packed[12..16].try_into().ok()?);
                let channels = packed[18] as i8;
                let load_type = packed[19] as i8;
                Some(Self::AudioClip {
                    length_secs,
                    frequency,
                    bitrate,
                    samples,
                    channels,
                    load_type,
                })
            }
            "Shader" if version == 1 => {
                let _pad = r.read_i32()?;
                let num_variants = r.read_u64()?;
                Some(Self::Shader { num_variants })
            }
            _ => Some(Self::Raw {
                byte_len: bytes.len(),
            }),
        }
    }
}
