use crate::entries::{EntryFormat, EntryType};
use crate::types::{
    format_version, utc_to_dotnet_ticks, CaptureFlags, HideFlags, ObjectFlags, ProfileTargetInfo,
    ProfileTargetMemoryStats, SystemMemoryType, TypeFlags, UserMetadata,
    VirtualMachineInformation, BLOCK_SECTION_VERSION, CHAPTER_SECTION_VERSION,
    DIRECTORY_SIGNATURE, FOOTER_SIGNATURE, HEADER_SIGNATURE,
};
use chrono::{TimeZone, Utc};

#[derive(Clone)]
enum RawChapter {
    Undefined,
    SingleElement(Vec<u8>),
    ConstantArray { stride: u32, count: u32, payload: Vec<u8> },
    DynamicArray { elements: Vec<Vec<u8>> },
}

/// Byte-accurate Unity `.snap` writer supporting arbitrary `EntryType` chapters and chunked blocks.
pub struct SnapshotWriter {
    chunk_size: u64,
    chapters: Vec<RawChapter>,
}

impl Default for SnapshotWriter {
    fn default() -> Self {
        Self::new(16 * 1024)
    }
}

impl SnapshotWriter {
    pub fn new(chunk_size: u64) -> Self {
        Self {
            chunk_size: chunk_size.max(64),
            chapters: vec![RawChapter::Undefined; EntryType::COUNT],
        }
    }

    pub fn set_single_bytes(&mut self, entry: EntryType, bytes: impl Into<Vec<u8>>) {
        self.chapters[entry as usize] = RawChapter::SingleElement(bytes.into());
    }

    pub fn set_single_u32(&mut self, entry: EntryType, val: u32) {
        self.set_single_bytes(entry, val.to_le_bytes().to_vec());
    }

    pub fn set_single_i64(&mut self, entry: EntryType, val: i64) {
        self.set_single_bytes(entry, val.to_le_bytes().to_vec());
    }

    pub fn set_u8_array(&mut self, entry: EntryType, values: &[u8]) {
        self.chapters[entry as usize] = RawChapter::ConstantArray {
            stride: 1,
            count: values.len() as u32,
            payload: values.to_vec(),
        };
    }

    pub fn set_u16_array(&mut self, entry: EntryType, values: &[u16]) {
        let mut payload = Vec::with_capacity(values.len() * 2);
        for &v in values {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        self.chapters[entry as usize] = RawChapter::ConstantArray {
            stride: 2,
            count: values.len() as u32,
            payload,
        };
    }

    pub fn set_i32_array(&mut self, entry: EntryType, values: &[i32]) {
        let mut payload = Vec::with_capacity(values.len() * 4);
        for &v in values {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        self.chapters[entry as usize] = RawChapter::ConstantArray {
            stride: 4,
            count: values.len() as u32,
            payload,
        };
    }

    pub fn set_u32_array(&mut self, entry: EntryType, values: &[u32]) {
        let mut payload = Vec::with_capacity(values.len() * 4);
        for &v in values {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        self.chapters[entry as usize] = RawChapter::ConstantArray {
            stride: 4,
            count: values.len() as u32,
            payload,
        };
    }

    pub fn set_i64_array(&mut self, entry: EntryType, values: &[i64]) {
        let mut payload = Vec::with_capacity(values.len() * 8);
        for &v in values {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        self.chapters[entry as usize] = RawChapter::ConstantArray {
            stride: 8,
            count: values.len() as u32,
            payload,
        };
    }

    pub fn set_u64_array(&mut self, entry: EntryType, values: &[u64]) {
        let mut payload = Vec::with_capacity(values.len() * 8);
        for &v in values {
            payload.extend_from_slice(&v.to_le_bytes());
        }
        self.chapters[entry as usize] = RawChapter::ConstantArray {
            stride: 8,
            count: values.len() as u32,
            payload,
        };
    }

    pub fn set_dynamic_bytes_array(&mut self, entry: EntryType, elements: Vec<Vec<u8>>) {
        self.chapters[entry as usize] = RawChapter::DynamicArray { elements };
    }

    pub fn set_utf8_array(&mut self, entry: EntryType, strings: &[impl AsRef<str>]) {
        let elements = strings
            .iter()
            .map(|s| s.as_ref().as_bytes().to_vec())
            .collect();
        self.set_dynamic_bytes_array(entry, elements);
    }

    pub fn set_dynamic_i32_nested(&mut self, entry: EntryType, rows: &[Vec<i32>]) {
        let elements = rows
            .iter()
            .map(|row| {
                let mut b = Vec::with_capacity(row.len() * 4);
                for &v in row {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b
            })
            .collect();
        self.set_dynamic_bytes_array(entry, elements);
    }

    pub fn set_dynamic_u64_nested(&mut self, entry: EntryType, rows: &[Vec<u64>]) {
        let elements = rows
            .iter()
            .map(|row| {
                let mut b = Vec::with_capacity(row.len() * 8);
                for &v in row {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b
            })
            .collect();
        self.set_dynamic_bytes_array(entry, elements);
    }

    /// Incremental streaming writer matching Unity C++ `MemorySnapshotFileWriter::AddEntry` /
    /// `AddEntryArray` / `StreamEntryData` (`OpenChapter` dispatches via `EntryType::default_format()`).
    pub fn write_stream_entry(&mut self, entry: EntryType, bytes: &[u8]) {
        match entry.default_format() {
            EntryFormat::Undefined => {}
            EntryFormat::SingleElement => {
                self.chapters[entry as usize] = RawChapter::SingleElement(bytes.to_vec());
            }
            EntryFormat::ConstantSizeElementArray => {
                let elem_size = bytes.len() as u32;
                match &mut self.chapters[entry as usize] {
                    RawChapter::ConstantArray {
                        stride,
                        count,
                        payload,
                    } => {
                        if *stride == 0 && elem_size > 0 {
                            *stride = elem_size;
                        }
                        if elem_size > 0 {
                            *count += 1;
                            payload.extend_from_slice(bytes);
                        }
                    }
                    other => {
                        let mut payload = Vec::with_capacity(bytes.len() * 16);
                        payload.extend_from_slice(bytes);
                        *other = RawChapter::ConstantArray {
                            stride: elem_size,
                            count: u32::from(elem_size > 0),
                            payload,
                        };
                    }
                }
            }
            EntryFormat::DynamicSizeElementArray => match &mut self.chapters[entry as usize] {
                RawChapter::DynamicArray { elements } => {
                    elements.push(bytes.to_vec());
                }
                other => {
                    *other = RawChapter::DynamicArray {
                        elements: vec![bytes.to_vec()],
                    };
                }
            },
        }
    }

    /// Serializes a complete `.snap` binary image using one dedicated `DataBlock` per active chapter
    /// (matching Unity's C++ `ConstantSizeElementArray` assumption that each array starts at logical offset 0 of its block,
    /// while splitting large blocks into fixed-size chunks to exercise chunk slicing).
    pub fn finish(&self) -> Vec<u8> {
        let mut file = Vec::new();
        // 0x00: HeaderSignature
        file.extend_from_slice(&HEADER_SIGNATURE.to_le_bytes());

        struct PreparedBlock {
            chunk_size: u64,
            total_bytes: u64,
            chunk_offsets: Vec<u64>,
        }

        struct PreparedChapter {
            entry_idx: usize,
            format: EntryFormat,
            block_index: u32,
            entries_meta: u32,
            header_meta: u64,
            trailing_offsets: Vec<i64>,
        }

        let mut blocks: Vec<PreparedBlock> = Vec::new();
        let mut prepared_chapters: Vec<PreparedChapter> = Vec::new();

        for (entry_idx, ch) in self.chapters.iter().enumerate() {
            match ch {
                RawChapter::Undefined => {}
                RawChapter::SingleElement(payload) => {
                    let b_idx = blocks.len() as u32;
                    let chunk_offsets = write_chunks(&mut file, payload, self.chunk_size);
                    blocks.push(PreparedBlock {
                        chunk_size: self.chunk_size,
                        total_bytes: payload.len() as u64,
                        chunk_offsets,
                    });
                    prepared_chapters.push(PreparedChapter {
                        entry_idx,
                        format: EntryFormat::SingleElement,
                        block_index: b_idx,
                        entries_meta: payload.len() as u32,
                        header_meta: 0,
                        trailing_offsets: Vec::new(),
                    });
                }
                RawChapter::ConstantArray {
                    stride,
                    count,
                    payload,
                } => {
                    let b_idx = blocks.len() as u32;
                    let chunk_offsets = write_chunks(&mut file, payload, self.chunk_size);
                    blocks.push(PreparedBlock {
                        chunk_size: self.chunk_size,
                        total_bytes: payload.len() as u64,
                        chunk_offsets,
                    });
                    prepared_chapters.push(PreparedChapter {
                        entry_idx,
                        format: EntryFormat::ConstantSizeElementArray,
                        block_index: b_idx,
                        entries_meta: *stride,
                        header_meta: *count as u64,
                        trailing_offsets: Vec::new(),
                    });
                }
                RawChapter::DynamicArray { elements } => {
                    let mut combined = Vec::new();
                    let mut trailing_offsets = Vec::with_capacity(elements.len());
                    for elem in elements {
                        combined.extend_from_slice(elem);
                        trailing_offsets.push(combined.len() as i64);
                    }
                    let b_idx = blocks.len() as u32;
                    let chunk_offsets = write_chunks(&mut file, &combined, self.chunk_size);
                    blocks.push(PreparedBlock {
                        chunk_size: self.chunk_size,
                        total_bytes: combined.len() as u64,
                        chunk_offsets,
                    });
                    prepared_chapters.push(PreparedChapter {
                        entry_idx,
                        format: EntryFormat::DynamicSizeElementArray,
                        block_index: b_idx,
                        entries_meta: elements.len() as u32,
                        header_meta: 0, // offsets[0] == 0
                        trailing_offsets,
                    });
                }
            }
        }

        if blocks.is_empty() {
            blocks.push(PreparedBlock {
                chunk_size: self.chunk_size,
                total_bytes: 0,
                chunk_offsets: Vec::new(),
            });
        }

        // Write Block Headers
        let mut block_header_offsets = Vec::with_capacity(blocks.len());
        for blk in &blocks {
            block_header_offsets.push(file.len() as i64);
            file.extend_from_slice(&blk.chunk_size.to_le_bytes());
            file.extend_from_slice(&blk.total_bytes.to_le_bytes());
            for &coff in &blk.chunk_offsets {
                file.extend_from_slice(&coff.to_le_bytes());
            }
        }

        // Write Blocks Directory
        let blocks_section_offset = file.len() as u64;
        file.extend_from_slice(&BLOCK_SECTION_VERSION.to_le_bytes());
        file.extend_from_slice(&(blocks.len() as i32).to_le_bytes());
        for &bhoff in &block_header_offsets {
            file.extend_from_slice(&bhoff.to_le_bytes());
        }

        // Write Chapter Headers
        let mut chapter_offsets = vec![0i64; EntryType::COUNT];
        for pch in &prepared_chapters {
            chapter_offsets[pch.entry_idx] = file.len() as i64;
            file.extend_from_slice(&(pch.format as u16).to_le_bytes());
            file.extend_from_slice(&pch.block_index.to_le_bytes());
            file.extend_from_slice(&pch.entries_meta.to_le_bytes());
            file.extend_from_slice(&pch.header_meta.to_le_bytes());
            for &off in &pch.trailing_offsets {
                file.extend_from_slice(&off.to_le_bytes());
            }
        }

        // Write Chapter Directory Header & Directory
        let directory_offset = file.len() as i64;
        file.extend_from_slice(&DIRECTORY_SIGNATURE.to_le_bytes());
        file.extend_from_slice(&CHAPTER_SECTION_VERSION.to_le_bytes());
        file.extend_from_slice(&blocks_section_offset.to_le_bytes());
        file.extend_from_slice(&(EntryType::COUNT as i32).to_le_bytes());
        for &coff in &chapter_offsets {
            file.extend_from_slice(&coff.to_le_bytes());
        }

        // Write Footer
        file.extend_from_slice(&directory_offset.to_le_bytes());
        file.extend_from_slice(&FOOTER_SIGNATURE.to_le_bytes());

        file
    }
}

fn write_chunks(file: &mut Vec<u8>, payload: &[u8], chunk_size: u64) -> Vec<u64> {
    if payload.is_empty() {
        return Vec::new();
    }
    let mut offsets = Vec::new();
    for chunk in payload.chunks(chunk_size as usize) {
        offsets.push(file.len() as u64);
        file.extend_from_slice(chunk);
    }
    offsets
}

/// Generates realistic Unity 1.1.12 (FormatVersion 17) `.snap` files (`variant = false` -> Baseline Snapshot A,
/// `variant = true` -> Post-Gameplay Snapshot B with extra allocations, leaked managed shell, and duplicate texture)
/// for automated testing, TUI demo, and REPL exploration.
pub fn build_synthetic_unity_snapshot(variant_b: bool) -> Vec<u8> {
    // Use a small 256-byte chunk size to thoroughly exercise multi-chunk boundary straddling!
    let mut w = SnapshotWriter::new(256);

    w.set_single_u32(
        EntryType::Metadata_Version,
        format_version::SYSTEM_MEMORY_RESIDENT_PAGES,
    );
    let dt = if variant_b {
        Utc.with_ymd_and_hms(2026, 12, 4, 14, 10, 0).unwrap()
    } else {
        Utc.with_ymd_and_hms(2026, 12, 4, 14, 0, 0).unwrap()
    };
    w.set_single_i64(EntryType::Metadata_RecordDate, utc_to_dotnet_ticks(dt));

    let meta = UserMetadata {
        description: if variant_b {
            "Battle Scene Post-Wave Capture (Snapshot B)".to_string()
        } else {
            "Battle Scene Baseline Capture (Snapshot A)".to_string()
        },
        legacy_platform: None,
        custom_data: b"custom-tag:arena-01".to_vec(),
    };
    w.set_single_bytes(EntryType::Metadata_UserMetadata, meta.encode());
    w.set_single_u32(
        EntryType::Metadata_CaptureFlags,
        CaptureFlags::all().bits(),
    );

    let vm = VirtualMachineInformation::il2cpp_64();
    w.set_single_bytes(
        EntryType::Metadata_VirtualMachineInformation,
        vm.to_le_bytes().to_vec(),
    );

    let target_info = ProfileTargetInfo {
        session_guid: 0x9988_7766,
        runtime_platform: 11, // Android
        graphics_device_type: 21, // Vulkan
        total_physical_memory: 8 * 1024 * 1024 * 1024,
        total_graphics_memory: 2 * 1024 * 1024 * 1024,
        scripting_backend: 1, // IL2CPP
        time_since_startup: if variant_b { 185.4 } else { 42.1 },
        unity_version: "2022.3.48f1".to_string(),
        product_name: "StarArenaRPG".to_string(),
        scalable_buffer_manager_width: 1.0,
        scalable_buffer_manager_height: 1.0,
    };
    w.set_single_bytes(
        EntryType::ProfileTarget_Info,
        target_info.to_le_bytes().to_vec(),
    );

    let mem_stats = ProfileTargetMemoryStats {
        total_virtual_memory: if variant_b { 512 * 1024 * 1024 } else { 440 * 1024 * 1024 },
        total_used_memory: if variant_b { 320 * 1024 * 1024 } else { 260 * 1024 * 1024 },
        total_reserved_memory: if variant_b { 420 * 1024 * 1024 } else { 360 * 1024 * 1024 },
        temp_allocator_used_memory: 2 * 1024 * 1024,
        graphics_used_memory: if variant_b { 96 * 1024 * 1024 } else { 64 * 1024 * 1024 },
        audio_used_memory: 8 * 1024 * 1024,
        gc_heap_used_memory: if variant_b { 24 * 1024 * 1024 } else { 16 * 1024 * 1024 },
        gc_heap_reserved_memory: 32 * 1024 * 1024,
        profiler_used_memory: 1024 * 1024,
        profiler_reserved_memory: 2 * 1024 * 1024,
        memory_profiler_used_memory: 512 * 1024,
        memory_profiler_reserved_memory: 1024 * 1024,
        free_block_bucket_count: 4,
        free_block_buckets: {
            let mut b = vec![0u32; 32];
            b[0] = 12;
            b[1] = 8;
            b[2] = 3;
            b[3] = 1;
            b
        },
    };
    w.set_single_bytes(
        EntryType::ProfileTarget_MemoryStats,
        mem_stats.to_le_bytes().to_vec(),
    );

    // --- Native Types ---
    // 0: Object, 1: GameObject, 2: Component, 3: Transform, 4: MonoBehaviour, 5: Texture, 6: Texture2D, 7: Mesh, 8: Shader
    let native_type_names = [
        "Object",
        "GameObject",
        "Component",
        "Transform",
        "MonoBehaviour",
        "Texture",
        "Texture2D",
        "Mesh",
        "Shader",
    ];
    let native_type_bases = [-1, 0, 0, 2, 2, 0, 5, 0, 0];
    w.set_utf8_array(EntryType::NativeTypes_Name, &native_type_names);
    w.set_i32_array(EntryType::NativeTypes_NativeBaseTypeArrayIndex, &native_type_bases);

    // --- Managed TypeDescriptions & FieldDescriptions ---
    // Type 0: System.Object (class, size 16, base -1, addr 0x7000_0000)
    // Type 1: System.ValueType (class, size 16, base 0, addr 0x7000_0100)
    // Type 2: System.IntPtr (valuetype, size 8, base 1, addr 0x7000_0200, field 0: m_value)
    // Type 3: System.Int32 (valuetype, size 4, base 1, addr 0x7000_0300, field 1: m_value)
    // Type 4: System.String (class, size 24, base 0, addr 0x7000_0400)
    // Type 5: System.Byte[] (array, size 32, elem=8 Byte, addr 0x7000_0500)
    // Type 6: UnityEngine.Object (class, size 24, base 0, addr 0x7000_0600, field 2: m_CachedPtr)
    // Type 7: UnityEngine.Component (class, size 24, base 6, addr 0x7000_0700)
    // Type 8: System.Byte (valuetype, size 1, base 1, addr 0x7000_0800)
    // Type 9: UnityEngine.MonoBehaviour (class, size 24, base 7, addr 0x7000_0900)
    // Type 10: Game.BattleManager (MonoBehaviour, size 56, base 9, addr 0x7000_0A00)
    //          static field 3: s_Instance (offset 0 -> BattleManager)
    //          instance field 4: m_Title (offset 24 -> String)
    //          instance field 5: m_CacheBuffer (offset 32 -> Byte[])
    //          instance field 6: m_LeakedEnemy (offset 40 -> EnemyController)
    //          instance field 7: m_Enemies (offset 48 -> EnemyController[])
    // Type 11: Game.EnemyController (MonoBehaviour, size 40, base 9, addr 0x7000_0B00)
    //          instance field 8: m_Tag (offset 24 -> String)
    //          instance field 9: m_LootTable (offset 32 -> Byte[])
    // Type 12: Game.EnemyController[] (array, size 32, elem=11, addr 0x7000_0C00)
    // Type 13: System.Void* (valuetype, size 8, base 1, addr 0x7000_0D00)

    let field_names = [
        "m_value",       // 0: IntPtr.m_value (Void*)
        "m_value",       // 1: Int32.m_value (self)
        "m_CachedPtr",   // 2: UnityEngine.Object.m_CachedPtr (IntPtr, offset 16)
        "s_Instance",    // 3: BattleManager.s_Instance (static, offset 0, type 10)
        "m_Title",       // 4: BattleManager.m_Title (offset 24, type 4)
        "m_CacheBuffer", // 5: BattleManager.m_CacheBuffer (offset 32, type 5)
        "m_LeakedEnemy", // 6: BattleManager.m_LeakedEnemy (offset 40, type 11)
        "m_Enemies",     // 7: BattleManager.m_Enemies (offset 48, type 12)
        "m_Tag",         // 8: EnemyController.m_Tag (offset 24, type 4)
        "m_LootTable",   // 9: EnemyController.m_LootTable (offset 32, type 5)
    ];
    let field_offsets = [16, 16, 16, 0, 24, 32, 40, 48, 24, 32];
    let field_types = [13, 3, 2, 10, 4, 5, 11, 12, 4, 5];
    let field_is_static = [0u8, 0, 0, 1, 0, 0, 0, 0, 0, 0];

    w.set_utf8_array(EntryType::FieldDescriptions_Name, &field_names);
    w.set_i32_array(EntryType::FieldDescriptions_Offset, &field_offsets);
    w.set_i32_array(EntryType::FieldDescriptions_TypeIndex, &field_types);
    w.set_u8_array(EntryType::FieldDescriptions_IsStatic, &field_is_static);

    let val_flag = TypeFlags::VALUE_TYPE.bits();
    let arr_1d_flag = TypeFlags::ARRAY.bits() | (1 << 16);

    let type_flags = [
        0,          // 0 Object
        0,          // 1 ValueType
        val_flag,   // 2 IntPtr
        val_flag,   // 3 Int32
        0,          // 4 String
        arr_1d_flag,// 5 Byte[]
        0,          // 6 UnityEngine.Object
        0,          // 7 Component
        val_flag,   // 8 Byte
        0,          // 9 MonoBehaviour
        0,          // 10 BattleManager
        0,          // 11 EnemyController
        arr_1d_flag,// 12 EnemyController[]
        val_flag,   // 13 Void*
    ];
    let type_names = [
        "System.Object",
        "System.ValueType",
        "System.IntPtr",
        "System.Int32",
        "System.String",
        "System.Byte[]",
        "UnityEngine.Object",
        "UnityEngine.Component",
        "System.Byte",
        "UnityEngine.MonoBehaviour",
        "Game.BattleManager",
        "Game.EnemyController",
        "Game.EnemyController[]",
        "System.Void*",
    ];
    let type_assemblies = [
        "mscorlib",
        "mscorlib",
        "mscorlib",
        "mscorlib",
        "mscorlib",
        "mscorlib",
        "UnityEngine.CoreModule",
        "UnityEngine.CoreModule",
        "mscorlib",
        "UnityEngine.CoreModule",
        "Assembly-CSharp",
        "Assembly-CSharp",
        "Assembly-CSharp",
        "mscorlib",
    ];
    let type_fields: Vec<Vec<i32>> = vec![
        vec![],             // 0
        vec![],             // 1
        vec![0],            // 2 IntPtr
        vec![1],            // 3 Int32
        vec![],             // 4 String
        vec![],             // 5 Byte[]
        vec![2],            // 6 UnityEngine.Object (m_CachedPtr)
        vec![],             // 7 Component
        vec![],             // 8 Byte
        vec![],             // 9 MonoBehaviour
        vec![3, 4, 5, 6, 7],// 10 BattleManager
        vec![8, 9],         // 11 EnemyController
        vec![],             // 12 EnemyController[]
        vec![],             // 13 Void*
    ];
    let type_bases = [-1, 0, 1, 1, 0, 8, 0, 6, 1, 7, 9, 9, 11, 1];
    let type_sizes = [16, 16, 8, 4, 24, 32, 24, 24, 1, 24, 56, 40, 32, 8];
    let type_addrs: Vec<u64> = (0..14).map(|i| 0x7000_0000 + (i as u64) * 0x100).collect();
    let type_indices: Vec<i32> = (0..14).collect();

    // Managed Heap Section at 0x1000_0000 (size 0x20000 = 128 KB)
    let heap_base: u64 = 0x1000_0000;
    let mut heap = vec![0u8; 0x20000];

    let put_u64 = |buf: &mut [u8], addr: u64, val: u64| {
        let off = (addr - heap_base) as usize;
        buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
    };
    let put_i32 = |buf: &mut [u8], addr: u64, val: i32| {
        let off = (addr - heap_base) as usize;
        buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    };
    let put_string = |buf: &mut [u8], addr: u64, s: &str| {
        let off = (addr - heap_base) as usize;
        buf[off..off + 8].copy_from_slice(&type_addrs[4].to_le_bytes());
        let u16s: Vec<u16> = s.encode_utf16().collect();
        buf[off + 16..off + 20].copy_from_slice(&(u16s.len() as i32).to_le_bytes());
        for (idx, ch) in u16s.into_iter().enumerate() {
            let p = off + 20 + idx * 2;
            buf[p..p + 2].copy_from_slice(&ch.to_le_bytes());
        }
    };
    let put_byte_array = |buf: &mut [u8], addr: u64, len: usize, fill: u8| {
        let off = (addr - heap_base) as usize;
        buf[off..off + 8].copy_from_slice(&type_addrs[5].to_le_bytes());
        // bounds_ptr at +16 == 0, length at +24
        buf[off + 24..off + 28].copy_from_slice(&(len as i32).to_le_bytes());
        for b in &mut buf[off + 32..off + 32 + len] {
            *b = fill;
        }
    };

    // Object 1: BattleManager at 0x1000_0100 (linked to NativeObject #2 at 0x5000_0300)
    let bm_addr = 0x1000_0100u64;
    let str_title_addr = 0x1000_0200u64;
    let cache_buf_addr = 0x1000_1000u64;
    let active_enemy_addr = 0x1000_0400u64;
    let leaked_enemy_addr = 0x1000_0500u64; // m_CachedPtr == 0 -> Leaked Managed Shell!
    let enemy_arr_addr = 0x1000_0600u64;
    let str_boss_addr = 0x1000_0700u64;
    let str_leaked_addr = 0x1000_0800u64;
    let leaked_loot_addr = 0x1000_9000u64;

    let cache_len = if variant_b { 24_576 } else { 8_192 };
    let leaked_loot_len = if variant_b { 32_768 } else { 12_288 };

    put_string(&mut heap, str_title_addr, "Arena Wave Controller");
    put_string(&mut heap, str_boss_addr, "Boss_DragonKnight");
    put_string(&mut heap, str_leaked_addr, "Destroyed_Goblin_LeakedShell");
    put_byte_array(&mut heap, cache_buf_addr, cache_len, 0xAB);
    put_byte_array(&mut heap, leaked_loot_addr, leaked_loot_len, 0xFE);

    // Active EnemyController (linked to NativeObject #3 at 0x5000_0400)
    put_u64(&mut heap, active_enemy_addr, type_addrs[11]);
    put_u64(&mut heap, active_enemy_addr + 16, 0x5000_0400); // m_CachedPtr -> valid native ptr
    put_u64(&mut heap, active_enemy_addr + 24, str_boss_addr);
    put_u64(&mut heap, active_enemy_addr + 32, 0);

    // Leaked EnemyController (m_CachedPtr == 0! Destroyed native C++ side, still held by BattleManager.m_LeakedEnemy!)
    put_u64(&mut heap, leaked_enemy_addr, type_addrs[11]);
    put_u64(&mut heap, leaked_enemy_addr + 16, 0); // m_CachedPtr == NULL -> Leaked Managed Shell!
    put_u64(&mut heap, leaked_enemy_addr + 24, str_leaked_addr);
    put_u64(&mut heap, leaked_enemy_addr + 32, leaked_loot_addr);

    // EnemyController[] array of length 1 holding active_enemy_addr
    put_u64(&mut heap, enemy_arr_addr, type_addrs[12]);
    put_i32(&mut heap, enemy_arr_addr + 24, 1);
    put_u64(&mut heap, enemy_arr_addr + 32, active_enemy_addr);

    // BattleManager instance
    put_u64(&mut heap, bm_addr, type_addrs[10]);
    put_u64(&mut heap, bm_addr + 16, 0x5000_0300); // m_CachedPtr
    put_u64(&mut heap, bm_addr + 24, str_title_addr);
    put_u64(&mut heap, bm_addr + 32, cache_buf_addr);
    put_u64(&mut heap, bm_addr + 40, leaked_enemy_addr);
    put_u64(&mut heap, bm_addr + 48, enemy_arr_addr);

    // StaticFieldBytes for Type 10 (BattleManager.s_Instance = bm_addr)
    let mut static_bytes: Vec<Vec<u8>> = vec![Vec::new(); 14];
    static_bytes[10] = bm_addr.to_le_bytes().to_vec();

    w.set_i32_array(EntryType::TypeDescriptions_Flags, &type_flags);
    w.set_utf8_array(EntryType::TypeDescriptions_Name, &type_names);
    w.set_utf8_array(EntryType::TypeDescriptions_Assembly, &type_assemblies);
    w.set_dynamic_i32_nested(EntryType::TypeDescriptions_FieldIndices, &type_fields);
    w.set_dynamic_bytes_array(EntryType::TypeDescriptions_StaticFieldBytes, static_bytes);
    w.set_i32_array(
        EntryType::TypeDescriptions_BaseOrElementTypeIndex,
        &type_bases,
    );
    w.set_i32_array(EntryType::TypeDescriptions_Size, &type_sizes);
    w.set_u64_array(EntryType::TypeDescriptions_TypeInfoAddress, &type_addrs);
    w.set_i32_array(EntryType::TypeDescriptions_TypeIndex, &type_indices);

    // GCHandles: [bm_addr, active_enemy_addr]
    let gc_handles = [bm_addr, active_enemy_addr];
    w.set_u64_array(EntryType::GCHandles_Target, &gc_handles);

    w.set_u64_array(EntryType::ManagedHeapSections_StartAddress, &[heap_base]);
    w.set_dynamic_bytes_array(EntryType::ManagedHeapSections_Bytes, vec![heap]);
    w.set_u64_array(EntryType::ManagedStacks_StartAddress, &[0x7FFF_0000]);
    w.set_dynamic_bytes_array(EntryType::ManagedStacks_Bytes, vec![vec![0u8; 64]]);

    // --- Native Root References ---
    let root_ids = [0i64, 1, 2, 3];
    let root_areas = ["Invalid", "Asset", "Scene", "Scripting"];
    let root_names = ["Unrooted", "HeroAtlasAssets", "BattleArenaScene", "IL2CPP VM"];
    let root_accum = [0u64, 8_388_608, 4_194_304, 2_097_152];
    w.set_i64_array(EntryType::NativeRootReferences_Id, &root_ids);
    w.set_utf8_array(EntryType::NativeRootReferences_AreaName, &root_areas);
    w.set_utf8_array(EntryType::NativeRootReferences_ObjectName, &root_names);
    w.set_u64_array(EntryType::NativeRootReferences_AccumulatedSize, &root_accum);

    // --- Native Objects ---
    // 0: GameObject "BattleRoot" (instanceId 100)
    // 1: Transform "BattleRoot" (instanceId 101)
    // 2: MonoBehaviour "BattleManager" (instanceId 102, GCHandle 0)
    // 3: MonoBehaviour "Boss_DragonKnight" (instanceId 103, GCHandle 1)
    // 4: Texture2D "UI_HeroAtlas" (instanceId 104, 4 MB)
    // 5: Mesh "ArenaTerrainMesh" (instanceId 105, 2 MB)
    // 6 (if variant_b): Texture2D "UI_HeroAtlas" duplicate! (instanceId 106, 4 MB -> triggers duplicate asset detection!)
    let mut n_type_idx = vec![1, 3, 4, 4, 6, 7];
    let mut n_hide = vec![0, 0, 0, 0, HideFlags::NONE.bits(), 0];
    let mut n_flags = vec![
        ObjectFlags::IS_ROOT.bits(),
        0,
        0,
        0,
        ObjectFlags::IS_PERSISTENT.bits(),
        ObjectFlags::IS_PERSISTENT.bits(),
    ];
    let mut n_inst_id = vec![100, 101, 102, 103, 104, 105];
    let mut n_names = vec![
        "BattleRoot",
        "BattleRoot",
        "BattleManager",
        "Boss_DragonKnight",
        "UI_HeroAtlas",
        "ArenaTerrainMesh",
    ];
    let mut n_addrs = vec![
        0x5000_0100u64,
        0x5000_0200,
        0x5000_0300,
        0x5000_0400,
        0x5000_0500,
        0x5000_0600,
    ];
    let mut n_sizes = vec![
        128u64,
        192,
        256,
        256,
        4 * 1024 * 1024,
        2 * 1024 * 1024,
    ];
    let mut n_roots = vec![2i64, 2, 2, 2, 1, 1];
    let mut n_gchandles = vec![-1, -1, 0, 1, -1, -1];

    if variant_b {
        n_type_idx.push(6);
        n_hide.push(0);
        n_flags.push(ObjectFlags::IS_PERSISTENT.bits());
        n_inst_id.push(106);
        n_names.push("UI_HeroAtlas"); // Same name + same type + same size = Potential Duplicate!
        n_addrs.push(0x5000_0700);
        n_sizes.push(4 * 1024 * 1024);
        n_roots.push(1);
        n_gchandles.push(-1);
    }

    w.set_i32_array(EntryType::NativeObjects_NativeTypeArrayIndex, &n_type_idx);
    w.set_i32_array(EntryType::NativeObjects_HideFlags, &n_hide);
    w.set_i32_array(EntryType::NativeObjects_Flags, &n_flags);
    w.set_i32_array(EntryType::NativeObjects_InstanceId, &n_inst_id);
    w.set_utf8_array(EntryType::NativeObjects_Name, &n_names);
    w.set_u64_array(EntryType::NativeObjects_NativeObjectAddress, &n_addrs);
    w.set_u64_array(EntryType::NativeObjects_Size, &n_sizes);
    w.set_i64_array(EntryType::NativeObjects_RootReferenceId, &n_roots);
    w.set_i32_array(EntryType::NativeObjects_GCHandleIndex, &n_gchandles);

    // Connections (InstanceIds: 100 -> 101, 100 -> 102, 102 -> 104, 102 -> 105)
    let mut conn_from = vec![100, 100, 102, 102];
    let mut conn_to = vec![101, 102, 104, 105];
    if variant_b {
        conn_from.push(102);
        conn_to.push(106);
    }
    w.set_i32_array(EntryType::Connections_From, &conn_from);
    w.set_i32_array(EntryType::Connections_To, &conn_to);

    // --- ObjectMetaData (v15) ---
    let mut tex_meta = Vec::new();
    tex_meta.extend_from_slice(&1i32.to_le_bytes()); // version 1
    tex_meta.extend_from_slice(&4i32.to_le_bytes()); // RGBA32
    tex_meta.extend_from_slice(&8i32.to_le_bytes()); // graphicsFormat
    tex_meta.extend_from_slice(&1024i32.to_le_bytes()); // width
    tex_meta.extend_from_slice(&1024i32.to_le_bytes()); // height
    tex_meta.extend_from_slice(&1i32.to_le_bytes()); // mipCount
    tex_meta.extend_from_slice(&[1u8, 0, 0, 0]); // isReadable=true + 4B pad
    tex_meta.extend_from_slice(&0i32.to_le_bytes()); // streamingInfoSize
    tex_meta.extend_from_slice(&0u64.to_le_bytes()); // streamingInfoOffset
    tex_meta.extend_from_slice(&0i32.to_le_bytes()); // empty path

    let mut meta_indices = vec![-1, -1, -1, -1, 0, -1];
    let mut meta_buffers = vec![tex_meta.clone()];
    if variant_b {
        meta_indices.push(1);
        meta_buffers.push(tex_meta);
    }
    w.set_i32_array(EntryType::ObjectMetaData_MetaDataBufferIndicies, &meta_indices);
    w.set_dynamic_bytes_array(EntryType::ObjectMetaData_MetaDataBuffer, meta_buffers);

    // --- Native Memory Regions, Labels, Allocations, Callstacks, Gfx, Allocators ---
    w.set_utf8_array(
        EntryType::NativeMemoryRegions_Name,
        &["ALLOC_DEFAULT_MAIN", "ALLOC_GFX"],
    );
    w.set_i32_array(EntryType::NativeMemoryRegions_ParentIndex, &[-1, -1]);
    w.set_u64_array(
        EntryType::NativeMemoryRegions_AddressBase,
        &[0x5000_0000, 0x6000_0000],
    );
    w.set_u64_array(
        EntryType::NativeMemoryRegions_AddressSize,
        &[64 * 1024 * 1024, 128 * 1024 * 1024],
    );
    w.set_i32_array(EntryType::NativeMemoryRegions_FirstAllocationIndex, &[0, 1]);
    w.set_i32_array(EntryType::NativeMemoryRegions_NumAllocations, &[1, 1]);

    w.set_utf8_array(
        EntryType::NativeMemoryLabels_Name,
        &["Invalid", "Default", "Texture", "VertexData"],
    );
    w.set_u64_array(
        EntryType::NativeMemoryLabels_Size,
        &[
            0,
            2 * 1024 * 1024,
            if variant_b { 8 * 1024 * 1024 } else { 4 * 1024 * 1024 },
            2 * 1024 * 1024,
        ],
    );

    w.set_u64_array(EntryType::NativeCallstackSymbol_Symbol, &[0x4000_1111, 0x4000_2222]);
    w.set_utf8_array(
        EntryType::NativeCallstackSymbol_ReadableStackTrace,
        &[
            "Texture2D::AwakeFromLoad(AwakeFromLoadMode) (Texture2D.cpp:412)",
            "PersistentManager::ReadObjectThreaded(int) (PersistentManager.cpp:889)",
        ],
    );

    w.set_u64_array(EntryType::NativeAllocationSites_Id, &[1, 2]);
    w.set_i32_array(EntryType::NativeAllocationSites_MemoryLabelIndex, &[1, 2]);
    w.set_dynamic_u64_nested(
        EntryType::NativeAllocationSites_CallstackSymbols,
        &[vec![0x4000_1111], vec![0x4000_1111, 0x4000_2222]],
    );

    w.set_i32_array(EntryType::NativeAllocations_MemoryRegionIndex, &[0, 1]);
    w.set_i64_array(EntryType::NativeAllocations_RootReferenceId, &[2, 1]);
    w.set_u64_array(EntryType::NativeAllocations_AllocationSiteId, &[1, 2]);
    w.set_u64_array(
        EntryType::NativeAllocations_Address,
        &[0x5000_0100, 0x6000_1000],
    );
    w.set_u64_array(
        EntryType::NativeAllocations_Size,
        &[
            2 * 1024 * 1024,
            if variant_b { 8 * 1024 * 1024 } else { 4 * 1024 * 1024 },
        ],
    );
    w.set_i32_array(EntryType::NativeAllocations_OverheadSize, &[32, 64]);
    w.set_i32_array(EntryType::NativeAllocations_PaddingSize, &[16, 0]);

    // Gfx Resources & Allocators (v14)
    w.set_u64_array(EntryType::NativeGfxResourceReferences_Id, &[9001]);
    w.set_u64_array(
        EntryType::NativeGfxResourceReferences_Size,
        &[if variant_b { 8 * 1024 * 1024 } else { 4 * 1024 * 1024 }],
    );
    w.set_i64_array(EntryType::NativeGfxResourceReferences_RootId, &[1]);

    w.set_utf8_array(
        EntryType::NativeAllocatorInfo_AllocatorName,
        &["ALLOC_DEFAULT_MAIN", "ALLOC_GFX"],
    );
    w.set_u64_array(
        EntryType::NativeAllocatorInfo_UsedSize,
        &[18 * 1024 * 1024, 32 * 1024 * 1024],
    );
    w.set_u64_array(
        EntryType::NativeAllocatorInfo_ReservedSize,
        &[32 * 1024 * 1024, 64 * 1024 * 1024],
    );
    w.set_u64_array(EntryType::NativeAllocatorInfo_OverheadSize, &[65536, 131072]);
    w.set_u64_array(
        EntryType::NativeAllocatorInfo_PeakUsedSize,
        &[22 * 1024 * 1024, 40 * 1024 * 1024],
    );
    w.set_u64_array(EntryType::NativeAllocatorInfo_AllocationCount, &[1420, 310]);

    // Scene Objects (v13)
    w.set_utf8_array(EntryType::SceneObjects_Name, &["BattleArena"]);
    w.set_utf8_array(
        EntryType::SceneObjects_Path,
        &["Assets/Scenes/BattleArena.unity"],
    );
    w.set_utf8_array(
        EntryType::SceneObjects_AssetPath,
        &["Assets/Scenes/BattleArena.unity"],
    );
    w.set_i32_array(EntryType::SceneObjects_BuildIndex, &[1]);
    w.set_i32_array(EntryType::SceneObjects_RootIdCounts, &[1]);
    w.set_i32_array(EntryType::SceneObjects_RootIdOffsets, &[0]);
    w.set_i32_array(EntryType::SceneObjects_RootIds, &[101]);

    // System Memory Regions (v16) & Resident Pages (v17)
    let sys_addrs = [0x1000_0000u64, 0x5000_0000, 0x6000_0000, 0x7000_0000];
    let sys_sizes = [
        32 * 1024 * 1024u64,
        64 * 1024 * 1024,
        if variant_b { 96 * 1024 * 1024 } else { 64 * 1024 * 1024 },
        28 * 1024 * 1024,
    ];
    let sys_res = [
        if variant_b { 24 * 1024 * 1024u64 } else { 16 * 1024 * 1024 },
        48 * 1024 * 1024,
        if variant_b { 96 * 1024 * 1024 } else { 64 * 1024 * 1024 },
        24 * 1024 * 1024,
    ];
    let sys_types = [
        SystemMemoryType::Private as u16,
        SystemMemoryType::Private as u16,
        SystemMemoryType::Device as u16,
        SystemMemoryType::Mapped as u16,
    ];
    let sys_names = [
        "[anon:il2cpp_gc]",
        "[anon:unity_native]",
        "/dev/kgsl-3d0",
        "libil2cpp.so",
    ];
    w.set_u64_array(EntryType::SystemMemoryRegions_Address, &sys_addrs);
    w.set_u64_array(EntryType::SystemMemoryRegions_Size, &sys_sizes);
    w.set_u64_array(EntryType::SystemMemoryRegions_Resident, &sys_res);
    w.set_u16_array(EntryType::SystemMemoryRegions_Type, &sys_types);
    w.set_utf8_array(EntryType::SystemMemoryRegions_Name, &sys_names);

    w.set_single_u32(EntryType::SystemMemoryResidentPages_PageSize, 16384);
    w.set_u64_array(EntryType::SystemMemoryResidentPages_Address, &sys_addrs);
    w.set_i32_array(EntryType::SystemMemoryResidentPages_FirstPageIndex, &[0, 8, 16, 24]);
    w.set_i32_array(EntryType::SystemMemoryResidentPages_LastPageIndex, &[7, 15, 23, 31]);
    w.set_dynamic_bytes_array(
        EntryType::SystemMemoryResidentPages_PagesState,
        vec![vec![0xFF, 0xFF, 0xFF, 0x7F]],
    );

    w.finish()
}
