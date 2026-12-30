use anyhow::{bail, Context, Result};
use byteorder::{LittleEndian, ReadBytesExt, WriteBytesExt};
use std::io::{Read, Write};
use unity_snap_format::{format_version, EntryType, SnapshotReader, SnapshotWriter};

// Exact section magic markers reverse-engineered from Unity 6000.6.5f1 `MemorySnapshotProcess`:
pub const MAGIC_STREAM_HEADER: u32 = 0xFABC_ED01;
pub const MAGIC_SCRIPTING_HEAPS: u32 = 0x9111_DAAA;
pub const MAGIC_SCRIPTING_STACKS: u32 = 0x1473_58AA;
pub const MAGIC_SCRIPTING_METADATA: u32 = 0x4891_AEFD;
pub const MAGIC_GC_HANDLES: u32 = 0x3456_132C;
pub const MAGIC_MANAGED_OBJECTS_V19: u32 = 0xC1A2_B3D4;
pub const MAGIC_MANAGED_REFERENCES_V19: u32 = 0xD4B3_A2C1;
pub const MAGIC_MANAGED_ROOTS_V19: u32 = 0xD4C3_B2A1;
pub const MAGIC_NATIVE_TYPES: u32 = 0x7851_4753;
pub const MAGIC_NATIVE_OBJECTS: u32 = 0x6173_FAFE;
pub const MAGIC_SCENE_OBJECTS: u32 = 0x2913_BEEF;
pub const MAGIC_RUNTIME_INFO: u32 = 0x0183_EFAC;
pub const MAGIC_NATIVE_ALLOC_HDR_1: u32 = 0x0324_ABAA;
pub const MAGIC_NATIVE_ALLOC_HDR_2: u32 = 0x3734_BEEF;
pub const NATIVE_ALLOC_SUBVERSION: u32 = 0x2018_0124;
pub const MAGIC_MEM_LABELS_BEGIN: u32 = 0x1234_EFAB;
pub const MAGIC_MEM_LABELS_END: u32 = 0x4321_BAFE;
pub const MAGIC_ROOT_INFO_ID: u32 = 0x5674_AAAA;
pub const MAGIC_ROOT_INFO_AREA: u32 = 0x7589_AEAA;
pub const MAGIC_ROOT_INFO_OBJ: u32 = 0x4374_BEAA;
pub const MAGIC_ROOT_INFO_SIZE: u32 = 0x8883_CEAA;
pub const MAGIC_ROOT_INFO_END: u32 = 0x4638_AEEF;
pub const MAGIC_GFX_RESOURCES: u32 = 0x1638_EFAB;
pub const MAGIC_NATIVE_ALLOCATORS: u32 = 0xFD34_EFAB;
pub const TAG_BEGIN_MEMORY_REGION: u32 = 0x5674_AAEA;
pub const TAG_ALLOCATION_STATE: u32 = 0x2763_8EEF;
pub const TAG_END_MEMORY_REGION: u32 = 0x7653_AEEA;
pub const TAG_ALLOC_SITE_ITEM: u32 = 0x3283_AFAA;
pub const TAG_ALLOC_SITE_END: u32 = 0x2334_AADA;
pub const MAGIC_CALLSTACKS_BEGIN: u32 = 0x8738_ACAA;
pub const MAGIC_CALLSTACKS_END: u32 = 0x8376_ECAA;
pub const MAGIC_NATIVE_ALLOC_FOOTER: u32 = 0x4525_EDFF;
pub const MAGIC_SYS_REGIONS_BEGIN: u32 = 0x2203_0901;
pub const MAGIC_SYS_REGIONS_END: u32 = 0x2203_0902;
pub const MAGIC_RESIDENT_PAGES_BEGIN: u32 = 0x2206_3001;
pub const MAGIC_RESIDENT_PAGES_END: u32 = 0x2206_3002;
pub const MAGIC_STREAM_FOOTER: u32 = 0x865E_EAAF;

const MAX_VEC_BYTES: usize = 1024 * 1024 * 1024; // 1 GiB per single dynamic blob guard

fn expect_magic(r: &mut impl Read, expected: u32, label: &'static str) -> Result<()> {
    let got = r
        .read_u32::<LittleEndian>()
        .with_context(|| format!("EOF reading magic for {label}"))?;
    if got != expected {
        bail!("Unity snapshot stream magic mismatch at {label}: expected 0x{expected:08X}, got 0x{got:08X}");
    }
    Ok(())
}

fn read_vec_u8(r: &mut impl Read, label: &'static str) -> Result<Vec<u8>> {
    let len = r
        .read_u64::<LittleEndian>()
        .with_context(|| format!("EOF reading vector<u8> length for {label}"))? as usize;
    if len > MAX_VEC_BYTES {
        bail!("Refusing oversized vector<u8> ({len} bytes) in {label}");
    }
    let mut buf = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut buf)
            .with_context(|| format!("EOF reading vector<u8> body ({len}B) in {label}"))?;
    }
    Ok(buf)
}

fn stream_data_u32(r: &mut impl Read, w: &mut SnapshotWriter, entry: EntryType) -> Result<()> {
    let len = r.read_u32::<LittleEndian>()? as usize;
    if len > MAX_VEC_BYTES {
        bail!("Refusing oversized SerializeData<u32> ({len} bytes) for {entry:?}");
    }
    let mut buf = vec![0u8; len];
    if len > 0 {
        r.read_exact(&mut buf)?;
    }
    w.write_stream_entry(entry, &buf);
    Ok(())
}

fn deserialize_packed_index(
    r: &mut impl Read,
    w: &mut SnapshotWriter,
    max_count: u64,
    entry: EntryType,
) -> Result<()> {
    if max_count <= 0xFFFE {
        let v = r.read_u16::<LittleEndian>()?;
        w.write_stream_entry(entry, &v.to_le_bytes());
    } else if max_count <= 0xFFFF_FFFE {
        let v = r.read_u32::<LittleEndian>()?;
        w.write_stream_entry(entry, &v.to_le_bytes());
    } else {
        let v = r.read_u64::<LittleEndian>()?;
        w.write_stream_entry(entry, &v.to_le_bytes());
    }
    Ok(())
}

/// Deserializes Unity's native C++ `MemorySnapshotProcess` (`Mode == 1`) linear byte stream
/// (received inside `kMessageSnapshotDataChunk` packets over `GeneralConnection`) into a
/// standard `.snap` binary image (`v8..=v19`) using `SnapshotWriter`.
pub fn deserialize_unity_snapshot_stream<R: Read>(mut r: R, chunk_size: u64) -> Result<Vec<u8>> {
    let mut w = SnapshotWriter::new(chunk_size.max(4096));

    // 1. ProcessHeader
    expect_magic(&mut r, MAGIC_STREAM_HEADER, "ProcessHeader")?;
    let version = r.read_u32::<LittleEndian>()?;
    if !(format_version::SNAPSHOT_MIN_SUPPORTED..=format_version::SNAPSHOT_MAX_SUPPORTED + 2)
        .contains(&version)
    {
        bail!("Unsupported Unity live snapshot stream version: {version}");
    }
    w.write_stream_entry(EntryType::Metadata_Version, &version.to_le_bytes());

    let record_date = r.read_u64::<LittleEndian>()?;
    w.write_stream_entry(EntryType::Metadata_RecordDate, &record_date.to_le_bytes());

    // 2. ProcessMetadata
    let user_meta = read_vec_u8(&mut r, "ProcessMetadata")?;
    w.write_stream_entry(EntryType::Metadata_UserMetadata, &user_meta);

    // 3. ProcessCaptureFlags
    let capture_flags = r.read_u32::<LittleEndian>()?;
    w.write_stream_entry(
        EntryType::Metadata_CaptureFlags,
        &capture_flags.to_le_bytes(),
    );

    // 4. Managed Objects (`capture_flags & 0x01`)
    if (capture_flags & 0x01) != 0 {
        // 4a. ProcessScriptingHeaps
        expect_magic(&mut r, MAGIC_SCRIPTING_HEAPS, "ProcessScriptingHeaps")?;
        let heap_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..heap_count {
            let start_addr = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::ManagedHeapSections_StartAddress,
                &start_addr.to_le_bytes(),
            );
            stream_data_u32(&mut r, &mut w, EntryType::ManagedHeapSections_Bytes)?;
        }

        // 4b. ProcessScriptingStacks
        expect_magic(&mut r, MAGIC_SCRIPTING_STACKS, "ProcessScriptingStacks")?;
        let stack_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..stack_count {
            let start_addr = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::ManagedStacks_StartAddress,
                &start_addr.to_le_bytes(),
            );
            stream_data_u32(&mut r, &mut w, EntryType::ManagedStacks_Bytes)?;
        }

        // 4c. ProcessScriptingMetadata
        expect_magic(&mut r, MAGIC_SCRIPTING_METADATA, "ProcessScriptingMetadata")?;
        let type_count = r.read_u32::<LittleEndian>()?;
        let mut running_field_idx: u32 = 0;
        for type_i in 0..type_count {
            let flags = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(EntryType::TypeDescriptions_Flags, &flags.to_le_bytes());

            let base_or_elem = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::TypeDescriptions_BaseOrElementTypeIndex,
                &base_or_elem.to_le_bytes(),
            );

            if (flags & 0x02) == 0 {
                // Non-array type
                let field_count = r.read_u32::<LittleEndian>()?;
                for _ in 0..field_count {
                    let offset = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::FieldDescriptions_Offset,
                        &offset.to_le_bytes(),
                    );
                    let f_type_idx = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::FieldDescriptions_TypeIndex,
                        &f_type_idx.to_le_bytes(),
                    );
                    if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
                        let f_flags = r.read_u16::<LittleEndian>()?;
                        w.write_stream_entry(
                            EntryType::FieldDescriptions_Flags,
                            &f_flags.to_le_bytes(),
                        );
                    }
                    stream_data_u32(&mut r, &mut w, EntryType::FieldDescriptions_Name)?;
                    let is_static = r.read_u8()?;
                    w.write_stream_entry(EntryType::FieldDescriptions_IsStatic, &[is_static]);
                }

                stream_data_u32(
                    &mut r,
                    &mut w,
                    EntryType::TypeDescriptions_StaticFieldBytes,
                )?;

                if field_count == 0 {
                    w.write_stream_entry(EntryType::TypeDescriptions_FieldIndices, &[]);
                } else {
                    let mut fbytes = Vec::with_capacity((field_count as usize) * 4);
                    for k in 0..field_count {
                        fbytes.extend_from_slice(&(running_field_idx + k).to_le_bytes());
                    }
                    running_field_idx = running_field_idx.wrapping_add(field_count);
                    w.write_stream_entry(EntryType::TypeDescriptions_FieldIndices, &fbytes);
                }
            } else {
                // Array type: synthesize empty StaticFieldBytes & FieldIndices entries
                w.write_stream_entry(EntryType::TypeDescriptions_StaticFieldBytes, &[]);
                w.write_stream_entry(EntryType::TypeDescriptions_FieldIndices, &[]);
            }

            stream_data_u32(&mut r, &mut w, EntryType::TypeDescriptions_Name)?;
            stream_data_u32(&mut r, &mut w, EntryType::TypeDescriptions_Assembly)?;

            let type_info_addr = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::TypeDescriptions_TypeInfoAddress,
                &type_info_addr.to_le_bytes(),
            );

            let size = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(EntryType::TypeDescriptions_Size, &size.to_le_bytes());

            w.write_stream_entry(
                EntryType::TypeDescriptions_TypeIndex,
                &type_i.to_le_bytes(),
            );
        }

        // 4d. ProcessGCHandles
        expect_magic(&mut r, MAGIC_GC_HANDLES, "ProcessGCHandles")?;
        let gch_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..gch_count {
            let target = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(EntryType::GCHandles_Target, &target.to_le_bytes());
        }

        // 4e..4g. Unity 6 (`v19`) ManagedObjects, ManagedReferences, ManagedRoots
        if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
            expect_magic(&mut r, MAGIC_MANAGED_OBJECTS_V19, "ProcessManagedObjects")?;
            let mobj_count = r.read_u64::<LittleEndian>()?;
            for _ in 0..mobj_count {
                let addr = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(EntryType::ManagedObjects_Address, &addr.to_le_bytes());
                deserialize_packed_index(
                    &mut r,
                    &mut w,
                    u64::from(type_count),
                    EntryType::ManagedObjects_TypeIndex,
                )?;
            }

            expect_magic(
                &mut r,
                MAGIC_MANAGED_REFERENCES_V19,
                "ProcessManagedReferences",
            )?;
            let mref_count = r.read_u64::<LittleEndian>()?;
            for _ in 0..mref_count {
                deserialize_packed_index(
                    &mut r,
                    &mut w,
                    mobj_count,
                    EntryType::ManagedReferences_FromObjectIndex,
                )?;
                deserialize_packed_index(
                    &mut r,
                    &mut w,
                    mobj_count,
                    EntryType::ManagedReferences_ToObjectIndex,
                )?;
            }

            expect_magic(&mut r, MAGIC_MANAGED_ROOTS_V19, "ProcessManagedRoots")?;
            let mroot_count = r.read_u64::<LittleEndian>()?;
            for _ in 0..mroot_count {
                deserialize_packed_index(
                    &mut r,
                    &mut w,
                    mobj_count,
                    EntryType::ManagedRoots_ObjectIndex,
                )?;
                let root_type = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(EntryType::ManagedRoots_RootType, &root_type.to_le_bytes());
                let root_addr = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(EntryType::ManagedRoots_Address, &root_addr.to_le_bytes());
            }
        }
    }

    // 5. Native Objects (`capture_flags & 0x02`)
    if (capture_flags & 0x02) != 0 {
        // 5a. ProcessNativeTypes
        expect_magic(&mut r, MAGIC_NATIVE_TYPES, "ProcessNativeTypes")?;
        let ntype_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..ntype_count {
            let _wire_type_idx = r.read_u32::<LittleEndian>()?;
            let base_idx = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::NativeTypes_NativeBaseTypeArrayIndex,
                &base_idx.to_le_bytes(),
            );
            stream_data_u32(&mut r, &mut w, EntryType::NativeTypes_Name)?;
        }

        // 5b. ProcessNativeObjectsData
        expect_magic(&mut r, MAGIC_NATIVE_OBJECTS, "ProcessNativeObjectsData")?;
        let nobj_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..nobj_count {
            stream_data_u32(&mut r, &mut w, EntryType::NativeObjects_Name)?;
            if version >= format_version::ENTITY_ID_AS_8_BYTE_STRUCTS {
                let inst_id = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(EntryType::NativeObjects_InstanceId, &inst_id.to_le_bytes());
            } else {
                let inst_id = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(EntryType::NativeObjects_InstanceId, &inst_id.to_le_bytes());
            }

            let size = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(EntryType::NativeObjects_Size, &size.to_le_bytes());

            let ntype_idx = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::NativeObjects_NativeTypeArrayIndex,
                &ntype_idx.to_le_bytes(),
            );

            let hide_flags = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(EntryType::NativeObjects_HideFlags, &hide_flags.to_le_bytes());

            let flags = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(EntryType::NativeObjects_Flags, &flags.to_le_bytes());

            let native_addr = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::NativeObjects_NativeObjectAddress,
                &native_addr.to_le_bytes(),
            );

            let root_ref_id = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::NativeObjects_RootReferenceId,
                &root_ref_id.to_le_bytes(),
            );

            if version >= format_version::NATIVE_CONNECTIONS_AS_INSTANCE_IDS {
                let gch_idx = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeObjects_GCHandleIndex,
                    &gch_idx.to_le_bytes(),
                );
            }

            if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
                let handle_v19 = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeObjects_PersistentObjectHandle,
                    &handle_v19.to_le_bytes(),
                );
            }

            let ref_count = r.read_u32::<LittleEndian>()?;
            if version >= format_version::ENTITY_ID_AS_8_BYTE_STRUCTS {
                for _ in 0..ref_count {
                    let from_id = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(EntryType::Connections_From, &from_id.to_le_bytes());
                    let to_id = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(EntryType::Connections_To, &to_id.to_le_bytes());
                }
            } else {
                for _ in 0..ref_count {
                    let from_id = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(EntryType::Connections_From, &from_id.to_le_bytes());
                    let to_id = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(EntryType::Connections_To, &to_id.to_le_bytes());
                }
            }

            if version >= format_version::NATIVE_OBJECT_META_DATA {
                let meta_idx = r.read_i32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::ObjectMetaData_MetaDataBufferIndicies,
                    &meta_idx.to_le_bytes(),
                );
                if meta_idx != -1 {
                    stream_data_u32(&mut r, &mut w, EntryType::ObjectMetaData_MetaDataBuffer)?;
                }
            }
        }

        // 5c. ProcessSceneObjects (`version >= 13`)
        if version >= format_version::SCENE_ROOTS_AND_ASSET_BUNDLES {
            expect_magic(&mut r, MAGIC_SCENE_OBJECTS, "ProcessSceneObjects")?;
            let scene_count = r.read_u32::<LittleEndian>()?;
            for _ in 0..scene_count {
                stream_data_u32(&mut r, &mut w, EntryType::SceneObjects_Name)?;
                let build_idx = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(EntryType::SceneObjects_BuildIndex, &build_idx.to_le_bytes());
                stream_data_u32(&mut r, &mut w, EntryType::SceneObjects_Path)?;
                stream_data_u32(&mut r, &mut w, EntryType::SceneObjects_AssetPath)?;
                let root_off = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::SceneObjects_RootIdOffsets,
                    &root_off.to_le_bytes(),
                );
                let root_cnt = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::SceneObjects_RootIdCounts,
                    &root_cnt.to_le_bytes(),
                );
                if version >= format_version::ENTITY_ID_AS_8_BYTE_STRUCTS {
                    for _ in 0..root_cnt {
                        let rid = r.read_u64::<LittleEndian>()?;
                        w.write_stream_entry(EntryType::SceneObjects_RootIds, &rid.to_le_bytes());
                    }
                } else {
                    for _ in 0..root_cnt {
                        let rid = r.read_u32::<LittleEndian>()?;
                        w.write_stream_entry(EntryType::SceneObjects_RootIds, &rid.to_le_bytes());
                    }
                }
            }
        }
    }

    // 6. ProcessRuntimeInformation
    expect_magic(&mut r, MAGIC_RUNTIME_INFO, "ProcessRuntimeInformation")?;
    let mut vm_bytes = [0u8; 24];
    r.read_exact(&mut vm_bytes)
        .context("EOF reading VirtualMachineInformation")?;
    w.write_stream_entry(EntryType::Metadata_VirtualMachineInformation, &vm_bytes);

    // 7. Native Allocations (`capture_flags & 0x04`)
    if (capture_flags & 0x04) != 0 {
        expect_magic(
            &mut r,
            MAGIC_NATIVE_ALLOC_HDR_1,
            "ProcessNativeAllocHeader(1)",
        )?;
        expect_magic(
            &mut r,
            MAGIC_NATIVE_ALLOC_HDR_2,
            "ProcessNativeAllocHeader(2)",
        )?;
        let alloc_subver = r.read_u32::<LittleEndian>()?;
        if alloc_subver > NATIVE_ALLOC_SUBVERSION {
            bail!(
                "Unsupported Unity NativeAllocations subversion: 0x{alloc_subver:08X}"
            );
        }

        // 7a. ProcessNativeMemoryLabels
        expect_magic(
            &mut r,
            MAGIC_MEM_LABELS_BEGIN,
            "ProcessNativeMemoryLabels(begin)",
        )?;
        let label_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..label_count {
            stream_data_u32(&mut r, &mut w, EntryType::NativeMemoryLabels_Name)?;
            if version >= format_version::MEM_LABEL_SIZE_AND_HEAP_ID {
                let lsize = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(EntryType::NativeMemoryLabels_Size, &lsize.to_le_bytes());
            }
            if version >= format_version::GFX_RESOURCE_REFERENCES_AND_ALLOCATORS {
                let alloc_id = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeMemoryLabels_AllocatorIdentifier,
                    &alloc_id.to_le_bytes(),
                );
            }
        }
        expect_magic(
            &mut r,
            MAGIC_MEM_LABELS_END,
            "ProcessNativeMemoryLabels(end)",
        )?;

        // 7b. ProcessNativeRootReferences
        let root_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..root_count {
            expect_magic(&mut r, MAGIC_ROOT_INFO_ID, "RootAllocationInfo(id)")?;
            let id = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(EntryType::NativeRootReferences_Id, &id.to_le_bytes());

            expect_magic(&mut r, MAGIC_ROOT_INFO_AREA, "RootAllocationInfo(area)")?;
            stream_data_u32(&mut r, &mut w, EntryType::NativeRootReferences_AreaName)?;

            expect_magic(&mut r, MAGIC_ROOT_INFO_OBJ, "RootAllocationInfo(obj)")?;
            stream_data_u32(&mut r, &mut w, EntryType::NativeRootReferences_ObjectName)?;

            expect_magic(&mut r, MAGIC_ROOT_INFO_SIZE, "RootAllocationInfo(size)")?;
            let accum = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::NativeRootReferences_AccumulatedSize,
                &accum.to_le_bytes(),
            );

            expect_magic(&mut r, MAGIC_ROOT_INFO_END, "RootAllocationInfo(end)")?;
        }

        // 7c..7d. ProcessNativeGfxResourceReferences & ProcessNativeAllocators (`version >= 14`)
        if version >= format_version::GFX_RESOURCE_REFERENCES_AND_ALLOCATORS {
            expect_magic(
                &mut r,
                MAGIC_GFX_RESOURCES,
                "ProcessNativeGfxResourceReferences",
            )?;
            let gfx_count = r.read_u32::<LittleEndian>()?;
            for _ in 0..gfx_count {
                let gid = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeGfxResourceReferences_Id,
                    &gid.to_le_bytes(),
                );
                let gsize = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeGfxResourceReferences_Size,
                    &gsize.to_le_bytes(),
                );
                let groot = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeGfxResourceReferences_RootId,
                    &groot.to_le_bytes(),
                );
            }

            expect_magic(&mut r, MAGIC_NATIVE_ALLOCATORS, "ProcessNativeAllocators")?;
            let allocator_count = r.read_u32::<LittleEndian>()?;
            for _ in 0..allocator_count {
                stream_data_u32(
                    &mut r,
                    &mut w,
                    EntryType::NativeAllocatorInfo_AllocatorName,
                )?;
                let ident = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_Identifier,
                    &ident.to_le_bytes(),
                );
                let used = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_UsedSize,
                    &used.to_le_bytes(),
                );
                let reserved = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_ReservedSize,
                    &reserved.to_le_bytes(),
                );
                let overhead = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_OverheadSize,
                    &overhead.to_le_bytes(),
                );
                let peak = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_PeakUsedSize,
                    &peak.to_le_bytes(),
                );
                let acount = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_AllocationCount,
                    &acount.to_le_bytes(),
                );
                let aflags = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocatorInfo_Flags,
                    &aflags.to_le_bytes(),
                );
            }
        }

        // 7e. ProcessNativeMemoryRegions (hierarchical stack state machine)
        let mut region_stack: Vec<(usize, u32)> = Vec::new();
        let mut region_num_allocs: Vec<u32> = Vec::new();
        let mut total_allocs: u32 = 0;

        loop {
            let tag = r.read_u32::<LittleEndian>()?;
            match tag {
                TAG_BEGIN_MEMORY_REGION => {
                    let parent_idx: i32 = region_stack
                        .last()
                        .map(|&(idx, _)| idx as i32)
                        .unwrap_or(-1);
                    let first_alloc = total_allocs;

                    stream_data_u32(&mut r, &mut w, EntryType::NativeMemoryRegions_Name)?;
                    let addr_base = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeMemoryRegions_AddressBase,
                        &addr_base.to_le_bytes(),
                    );
                    let addr_size = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeMemoryRegions_AddressSize,
                        &addr_size.to_le_bytes(),
                    );
                    w.write_stream_entry(
                        EntryType::NativeMemoryRegions_ParentIndex,
                        &parent_idx.to_le_bytes(),
                    );
                    w.write_stream_entry(
                        EntryType::NativeMemoryRegions_FirstAllocationIndex,
                        &first_alloc.to_le_bytes(),
                    );

                    let this_region_idx = region_num_allocs.len();
                    region_num_allocs.push(0);
                    region_stack.push((this_region_idx, first_alloc));
                }
                TAG_ALLOCATION_STATE => {
                    let cur_region_idx: i32 = region_stack
                        .last()
                        .map(|&(idx, _)| idx as i32)
                        .unwrap_or(-1);

                    let addr = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeAllocations_Address,
                        &addr.to_le_bytes(),
                    );
                    let size = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(EntryType::NativeAllocations_Size, &size.to_le_bytes());
                    let root_id = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeAllocations_RootReferenceId,
                        &root_id.to_le_bytes(),
                    );
                    let overhead = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeAllocations_OverheadSize,
                        &overhead.to_le_bytes(),
                    );
                    let padding = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeAllocations_PaddingSize,
                        &padding.to_le_bytes(),
                    );
                    let site_id = r.read_u64::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeAllocations_AllocationSiteId,
                        &site_id.to_le_bytes(),
                    );
                    // Callstack short id serialized on wire (`[sp,#0x24]`), not stored as separate chapter
                    let _wire_callstack_id = r.read_u32::<LittleEndian>()?;
                    w.write_stream_entry(
                        EntryType::NativeAllocations_MemoryRegionIndex,
                        &cur_region_idx.to_le_bytes(),
                    );
                    total_allocs = total_allocs.wrapping_add(1);
                }
                TAG_END_MEMORY_REGION => {
                    let Some((reg_idx, start_alloc)) = region_stack.pop() else {
                        bail!("Underflow in ProcessNativeMemoryRegions region stack");
                    };
                    region_num_allocs[reg_idx] = total_allocs.wrapping_sub(start_alloc);
                    if region_stack.is_empty() {
                        break;
                    }
                }
                other => {
                    bail!("Unexpected tag 0x{other:08X} in ProcessNativeMemoryRegions");
                }
            }
        }

        for num in region_num_allocs {
            w.write_stream_entry(
                EntryType::NativeMemoryRegions_NumAllocations,
                &num.to_le_bytes(),
            );
        }

        // 7f. ProcessNativeAllocationSites (`(capture_flags & 0x0C) == 0x0C`)
        if (capture_flags & 0x0C) == 0x0C {
            loop {
                let site_tag = r.read_u32::<LittleEndian>()?;
                if site_tag == TAG_ALLOC_SITE_END {
                    break;
                }
                if site_tag != TAG_ALLOC_SITE_ITEM {
                    bail!(
                        "Unexpected tag 0x{site_tag:08X} in ProcessNativeAllocationSites"
                    );
                }
                let site_id = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocationSites_Id,
                    &site_id.to_le_bytes(),
                );
                let mem_label_idx = r.read_u32::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeAllocationSites_MemoryLabelIndex,
                    &mem_label_idx.to_le_bytes(),
                );
                let _num_symbols = r.read_u32::<LittleEndian>()?;
                stream_data_u32(
                    &mut r,
                    &mut w,
                    EntryType::NativeAllocationSites_CallstackSymbols,
                )?;
            }
        }

        // 7g. ProcessCallstacks (`(capture_flags & 0x14) == 0x14`)
        if (capture_flags & 0x14) == 0x14 {
            expect_magic(
                &mut r,
                MAGIC_CALLSTACKS_BEGIN,
                "ProcessCallstacks(begin)",
            )?;
            let sym_count = r.read_u32::<LittleEndian>()?;
            for _ in 0..sym_count {
                let sym = r.read_u64::<LittleEndian>()?;
                w.write_stream_entry(
                    EntryType::NativeCallstackSymbol_Symbol,
                    &sym.to_le_bytes(),
                );
                stream_data_u32(
                    &mut r,
                    &mut w,
                    EntryType::NativeCallstackSymbol_ReadableStackTrace,
                )?;
            }
            expect_magic(&mut r, MAGIC_CALLSTACKS_END, "ProcessCallstacks(end)")?;
        }

        // 7h. ProcessNativeAllocFooter
        expect_magic(
            &mut r,
            MAGIC_NATIVE_ALLOC_FOOTER,
            "ProcessNativeAllocFooter",
        )?;
    }

    // 8. ProcessProfileTargetInfo & ProcessProfilerTargetMemoryStats (`version >= 11`)
    if version >= format_version::PROFILE_TARGET_INFO_AND_MEM_STATS {
        let target_info = read_vec_u8(&mut r, "ProcessProfileTargetInfo")?;
        w.write_stream_entry(EntryType::ProfileTarget_Info, &target_info);

        let mem_stats = read_vec_u8(&mut r, "ProcessProfilerTargetMemoryStats")?;
        w.write_stream_entry(EntryType::ProfileTarget_MemoryStats, &mem_stats);
    }

    // 9. ProcessSystemMemoryRegions (`version >= 16`)
    if version >= format_version::SYSTEM_MEMORY_REGIONS {
        expect_magic(
            &mut r,
            MAGIC_SYS_REGIONS_BEGIN,
            "ProcessSystemMemoryRegions(begin)",
        )?;
        let sreg_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..sreg_count {
            let addr = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(EntryType::SystemMemoryRegions_Address, &addr.to_le_bytes());
            let size = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(EntryType::SystemMemoryRegions_Size, &size.to_le_bytes());
            let res = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(EntryType::SystemMemoryRegions_Resident, &res.to_le_bytes());
            let mtype = r.read_u16::<LittleEndian>()?;
            w.write_stream_entry(EntryType::SystemMemoryRegions_Type, &mtype.to_le_bytes());
            stream_data_u32(&mut r, &mut w, EntryType::SystemMemoryRegions_Name)?;
        }
        expect_magic(
            &mut r,
            MAGIC_SYS_REGIONS_END,
            "ProcessSystemMemoryRegions(end)",
        )?;
    }

    // 10. ProcessSystemMemoryResidentPages (`version >= 17`)
    if version >= format_version::SYSTEM_MEMORY_RESIDENT_PAGES {
        expect_magic(
            &mut r,
            MAGIC_RESIDENT_PAGES_BEGIN,
            "ProcessSystemMemoryResidentPages(begin)",
        )?;
        let rpage_count = r.read_u32::<LittleEndian>()?;
        for _ in 0..rpage_count {
            let addr = r.read_u64::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::SystemMemoryResidentPages_Address,
                &addr.to_le_bytes(),
            );
            let first = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::SystemMemoryResidentPages_FirstPageIndex,
                &first.to_le_bytes(),
            );
            let last = r.read_u32::<LittleEndian>()?;
            w.write_stream_entry(
                EntryType::SystemMemoryResidentPages_LastPageIndex,
                &last.to_le_bytes(),
            );
        }
        let page_size = r.read_u32::<LittleEndian>()?;
        w.write_stream_entry(
            EntryType::SystemMemoryResidentPages_PageSize,
            &page_size.to_le_bytes(),
        );
        stream_data_u32(
            &mut r,
            &mut w,
            EntryType::SystemMemoryResidentPages_PagesState,
        )?;
        expect_magic(
            &mut r,
            MAGIC_RESIDENT_PAGES_END,
            "ProcessSystemMemoryResidentPages(end)",
        )?;
    }

    // 11. Stream Footer
    expect_magic(&mut r, MAGIC_STREAM_FOOTER, "StreamFooter")?;

    Ok(w.finish())
}

fn write_vec_u8(out: &mut impl Write, data: &[u8]) -> Result<()> {
    out.write_u64::<LittleEndian>(data.len() as u64)?;
    out.write_all(data)?;
    Ok(())
}

fn write_data_u32(out: &mut impl Write, data: &[u8]) -> Result<()> {
    out.write_u32::<LittleEndian>(data.len() as u32)?;
    out.write_all(data)?;
    Ok(())
}

fn serialize_packed_index(out: &mut impl Write, val: Option<usize>, max_count: u64) -> Result<()> {
    if max_count <= 0xFFFE {
        let v = val.map(u16::try_from).transpose()?.unwrap_or(u16::MAX);
        anyhow::ensure!(val.is_none() || v != u16::MAX, "packed index aliases null");
        out.write_u16::<LittleEndian>(v)?;
    } else if max_count <= 0xFFFF_FFFE {
        let v = val.map(u32::try_from).transpose()?.unwrap_or(u32::MAX);
        anyhow::ensure!(val.is_none() || v != u32::MAX, "packed index aliases null");
        out.write_u32::<LittleEndian>(v)?;
    } else {
        let v = val.map(|x| x as u64).unwrap_or(u64::MAX);
        out.write_u64::<LittleEndian>(v)?;
    }
    Ok(())
}

/// Encodes a `.snap` image into Unity's linear C++ `MemorySnapshotProcess` (`Mode == 0`) wire stream
/// for mock Unity 6 Player testing and round-trip protocol verification.
pub fn encode_snap_to_unity_stream(snap_bytes: &[u8]) -> Result<Vec<u8>> {
    let r = SnapshotReader::from_bytes(snap_bytes.to_vec())?;
    let version = r.format_version();
    let record_date = r
        .read_single_i64(EntryType::Metadata_RecordDate)?
        .unwrap_or(0) as u64;
    let user_meta = r
        .read_single_bytes(EntryType::Metadata_UserMetadata)?
        .unwrap_or_default();
    let capture_flags = r
        .read_single_u32(EntryType::Metadata_CaptureFlags)?
        .unwrap_or(0);

    let mut out = Vec::with_capacity(snap_bytes.len());

    // 1. Header + Metadata + CaptureFlags
    out.write_u32::<LittleEndian>(MAGIC_STREAM_HEADER)?;
    out.write_u32::<LittleEndian>(version)?;
    out.write_u64::<LittleEndian>(record_date)?;
    write_vec_u8(&mut out, &user_meta)?;
    out.write_u32::<LittleEndian>(capture_flags)?;

    // 2. Managed Objects (`capture_flags & 0x01`)
    if (capture_flags & 0x01) != 0 {
        let hs_addrs = r.read_u64_array(EntryType::ManagedHeapSections_StartAddress)?;
        let hs_bytes = r.read_dynamic_bytes_array(EntryType::ManagedHeapSections_Bytes)?;
        out.write_u32::<LittleEndian>(MAGIC_SCRIPTING_HEAPS)?;
        out.write_u32::<LittleEndian>(hs_addrs.len() as u32)?;
        for (addr, b) in hs_addrs.iter().zip(hs_bytes.iter()) {
            out.write_u64::<LittleEndian>(*addr)?;
            write_data_u32(&mut out, b)?;
        }

        let ss_addrs = r.read_u64_array(EntryType::ManagedStacks_StartAddress)?;
        let ss_bytes = r.read_dynamic_bytes_array(EntryType::ManagedStacks_Bytes)?;
        out.write_u32::<LittleEndian>(MAGIC_SCRIPTING_STACKS)?;
        out.write_u32::<LittleEndian>(ss_addrs.len() as u32)?;
        for (addr, b) in ss_addrs.iter().zip(ss_bytes.iter()) {
            out.write_u64::<LittleEndian>(*addr)?;
            write_data_u32(&mut out, b)?;
        }

        let td_flags = r.read_u32_array(EntryType::TypeDescriptions_Flags)?;
        let td_bases = r.read_u32_array(EntryType::TypeDescriptions_BaseOrElementTypeIndex)?;
        let td_fids = r.read_dynamic_i32_nested(EntryType::TypeDescriptions_FieldIndices)?;
        let td_sbytes = r.read_dynamic_bytes_array(EntryType::TypeDescriptions_StaticFieldBytes)?;
        let td_names = r.read_dynamic_bytes_array(EntryType::TypeDescriptions_Name)?;
        let td_asms = r.read_dynamic_bytes_array(EntryType::TypeDescriptions_Assembly)?;
        let td_addrs = r.read_u64_array(EntryType::TypeDescriptions_TypeInfoAddress)?;
        let td_sizes = r.read_u32_array(EntryType::TypeDescriptions_Size)?;

        let fd_offsets = r.read_u32_array(EntryType::FieldDescriptions_Offset)?;
        let fd_types = r.read_u32_array(EntryType::FieldDescriptions_TypeIndex)?;
        let fd_flags = if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
            r.read_u16_array(EntryType::FieldDescriptions_Flags)?
        } else {
            Vec::new()
        };
        let fd_names = r.read_dynamic_bytes_array(EntryType::FieldDescriptions_Name)?;
        let fd_static = r.read_u8_array(EntryType::FieldDescriptions_IsStatic)?;

        out.write_u32::<LittleEndian>(MAGIC_SCRIPTING_METADATA)?;
        out.write_u32::<LittleEndian>(td_flags.len() as u32)?;
        for i in 0..td_flags.len() {
            let flags = td_flags[i];
            out.write_u32::<LittleEndian>(flags)?;
            out.write_u32::<LittleEndian>(td_bases.get(i).copied().unwrap_or(u32::MAX))?;
            if (flags & 0x02) == 0 {
                let fids = td_fids.get(i).map(|v| v.as_slice()).unwrap_or(&[]);
                out.write_u32::<LittleEndian>(fids.len() as u32)?;
                for &fid in fids {
                    let fu = fid as usize;
                    out.write_u32::<LittleEndian>(fd_offsets[fu])?;
                    out.write_u32::<LittleEndian>(fd_types[fu])?;
                    if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
                        out.write_u16::<LittleEndian>(fd_flags.get(fu).copied().unwrap_or(0))?;
                    }
                    write_data_u32(&mut out, &fd_names[fu])?;
                    out.write_u8(fd_static[fu])?;
                }
                write_data_u32(
                    &mut out,
                    td_sbytes.get(i).map(|v| v.as_slice()).unwrap_or(&[]),
                )?;
            }
            write_data_u32(&mut out, &td_names[i])?;
            write_data_u32(&mut out, &td_asms[i])?;
            out.write_u64::<LittleEndian>(td_addrs[i])?;
            out.write_u32::<LittleEndian>(td_sizes[i])?;
        }

        let gchs = r.read_u64_array(EntryType::GCHandles_Target)?;
        out.write_u32::<LittleEndian>(MAGIC_GC_HANDLES)?;
        out.write_u32::<LittleEndian>(gchs.len() as u32)?;
        for &t in &gchs {
            out.write_u64::<LittleEndian>(t)?;
        }

        if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
            let m_addrs = r.read_u64_array(EntryType::ManagedObjects_Address)?;
            let m_types = r.read_packed_index_array(EntryType::ManagedObjects_TypeIndex)?;
            let m_cnt = m_addrs.len() as u64;
            out.write_u32::<LittleEndian>(MAGIC_MANAGED_OBJECTS_V19)?;
            out.write_u64::<LittleEndian>(m_cnt)?;
            for i in 0..m_addrs.len() {
                out.write_u64::<LittleEndian>(m_addrs[i])?;
                serialize_packed_index(&mut out, m_types.get(i).copied().flatten(), td_flags.len() as u64)?;
            }

            let rf_from =
                r.read_packed_index_array(EntryType::ManagedReferences_FromObjectIndex)?;
            let rf_to = r.read_packed_index_array(EntryType::ManagedReferences_ToObjectIndex)?;
            let rf_cnt = rf_from.len() as u64;
            out.write_u32::<LittleEndian>(MAGIC_MANAGED_REFERENCES_V19)?;
            out.write_u64::<LittleEndian>(rf_cnt)?;
            for i in 0..rf_from.len() {
                serialize_packed_index(&mut out, rf_from[i], m_cnt)?;
                serialize_packed_index(&mut out, rf_to.get(i).copied().flatten(), m_cnt)?;
            }

            let rt_objs = r.read_packed_index_array(EntryType::ManagedRoots_ObjectIndex)?;
            let rt_types = r.read_u32_array(EntryType::ManagedRoots_RootType)?;
            let rt_addrs = r.read_u64_array(EntryType::ManagedRoots_Address)?;
            let rt_cnt = rt_objs.len() as u64;
            out.write_u32::<LittleEndian>(MAGIC_MANAGED_ROOTS_V19)?;
            out.write_u64::<LittleEndian>(rt_cnt)?;
            for i in 0..rt_objs.len() {
                serialize_packed_index(&mut out, rt_objs[i], m_cnt)?;
                out.write_u32::<LittleEndian>(rt_types.get(i).copied().unwrap_or(0))?;
                out.write_u64::<LittleEndian>(rt_addrs.get(i).copied().unwrap_or(0))?;
            }
        }
    }

    // 3. Native Objects (`capture_flags & 0x02`)
    if (capture_flags & 0x02) != 0 {
        let nt_names = r.read_dynamic_bytes_array(EntryType::NativeTypes_Name)?;
        let nt_bases = r.read_u32_array(EntryType::NativeTypes_NativeBaseTypeArrayIndex)?;
        out.write_u32::<LittleEndian>(MAGIC_NATIVE_TYPES)?;
        out.write_u32::<LittleEndian>(nt_names.len() as u32)?;
        for i in 0..nt_names.len() {
            out.write_u32::<LittleEndian>(i as u32)?;
            out.write_u32::<LittleEndian>(nt_bases[i])?;
            write_data_u32(&mut out, &nt_names[i])?;
        }

        let no_names = r.read_dynamic_bytes_array(EntryType::NativeObjects_Name)?;
        let no_ids = r.read_entity_id_array(EntryType::NativeObjects_InstanceId)?;
        let no_sizes = r.read_u64_array(EntryType::NativeObjects_Size)?;
        let no_tidxs = r.read_u32_array(EntryType::NativeObjects_NativeTypeArrayIndex)?;
        let no_hide = r.read_u32_array(EntryType::NativeObjects_HideFlags)?;
        let no_flags = r.read_u32_array(EntryType::NativeObjects_Flags)?;
        let no_addrs = r.read_u64_array(EntryType::NativeObjects_NativeObjectAddress)?;
        let no_roots = r.read_u64_array(EntryType::NativeObjects_RootReferenceId)?;
        let no_gch = r.read_u32_array(EntryType::NativeObjects_GCHandleIndex)?;
        let no_hv19 = if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
            r.read_u64_array(EntryType::NativeObjects_PersistentObjectHandle)?
        } else {
            Vec::new()
        };
        let conn_from = r.read_entity_id_array(EntryType::Connections_From)?;
        let conn_to = r.read_entity_id_array(EntryType::Connections_To)?;
        let meta_idxs = r.read_i32_array(EntryType::ObjectMetaData_MetaDataBufferIndicies)?;
        let meta_bufs = r.read_dynamic_bytes_array(EntryType::ObjectMetaData_MetaDataBuffer)?;

        out.write_u32::<LittleEndian>(MAGIC_NATIVE_OBJECTS)?;
        out.write_u32::<LittleEndian>(no_names.len() as u32)?;
        for i in 0..no_names.len() {
            write_data_u32(&mut out, &no_names[i])?;
            let inst_id = no_ids[i];
            if version >= format_version::ENTITY_ID_AS_8_BYTE_STRUCTS {
                out.write_u64::<LittleEndian>(inst_id as u64)?;
            } else {
                out.write_u32::<LittleEndian>(inst_id as u32)?;
            }
            out.write_u64::<LittleEndian>(no_sizes[i])?;
            out.write_u32::<LittleEndian>(no_tidxs[i])?;
            out.write_u32::<LittleEndian>(no_hide[i])?;
            out.write_u32::<LittleEndian>(no_flags[i])?;
            out.write_u64::<LittleEndian>(no_addrs[i])?;
            out.write_u64::<LittleEndian>(no_roots[i])?;
            if version >= format_version::NATIVE_CONNECTIONS_AS_INSTANCE_IDS {
                out.write_u32::<LittleEndian>(no_gch.get(i).copied().unwrap_or(u32::MAX))?;
            }
            if version >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
                out.write_u64::<LittleEndian>(no_hv19.get(i).copied().unwrap_or(0))?;
            }

            // Attach all connections on the last object (or matching `from == inst_id`)
            let my_conns: Vec<(i64, i64)> = if i + 1 < no_names.len() {
                conn_from
                    .iter()
                    .copied()
                    .zip(conn_to.iter().copied())
                    .filter(|&(f, _)| f == inst_id)
                    .collect()
            } else {
                conn_from
                    .iter()
                    .copied()
                    .zip(conn_to.iter().copied())
                    .filter(|&(f, _)| f == inst_id || !no_ids.contains(&f))
                    .collect()
            };
            out.write_u32::<LittleEndian>(my_conns.len() as u32)?;
            for (f, t) in my_conns {
                if version >= format_version::ENTITY_ID_AS_8_BYTE_STRUCTS {
                    out.write_u64::<LittleEndian>(f as u64)?;
                    out.write_u64::<LittleEndian>(t as u64)?;
                } else {
                    out.write_u32::<LittleEndian>(f as u32)?;
                    out.write_u32::<LittleEndian>(t as u32)?;
                }
            }

            if version >= format_version::NATIVE_OBJECT_META_DATA {
                let midx = meta_idxs.get(i).copied().unwrap_or(-1);
                out.write_i32::<LittleEndian>(midx)?;
                if midx >= 0 {
                    write_data_u32(
                        &mut out,
                        meta_bufs
                            .get(midx as usize)
                            .map(|v| v.as_slice())
                            .unwrap_or(&[]),
                    )?;
                }
            }
        }

        if version >= format_version::SCENE_ROOTS_AND_ASSET_BUNDLES {
            let sc_names = r.read_dynamic_bytes_array(EntryType::SceneObjects_Name)?;
            let sc_bidx = r.read_u32_array(EntryType::SceneObjects_BuildIndex)?;
            let sc_paths = r.read_dynamic_bytes_array(EntryType::SceneObjects_Path)?;
            let sc_apaths = r.read_dynamic_bytes_array(EntryType::SceneObjects_AssetPath)?;
            let sc_offs = r.read_u32_array(EntryType::SceneObjects_RootIdOffsets)?;
            let sc_cnts = r.read_u32_array(EntryType::SceneObjects_RootIdCounts)?;
            let sc_rids = r.read_entity_id_array(EntryType::SceneObjects_RootIds)?;

            out.write_u32::<LittleEndian>(MAGIC_SCENE_OBJECTS)?;
            out.write_u32::<LittleEndian>(sc_names.len() as u32)?;
            for i in 0..sc_names.len() {
                write_data_u32(&mut out, &sc_names[i])?;
                out.write_u32::<LittleEndian>(sc_bidx[i])?;
                write_data_u32(&mut out, &sc_paths[i])?;
                write_data_u32(&mut out, &sc_apaths[i])?;
                let off = sc_offs[i] as usize;
                let cnt = sc_cnts[i] as usize;
                out.write_u32::<LittleEndian>(off as u32)?;
                out.write_u32::<LittleEndian>(cnt as u32)?;
                for k in 0..cnt {
                    let rid = sc_rids.get(off + k).copied().unwrap_or(0);
                    if version >= format_version::ENTITY_ID_AS_8_BYTE_STRUCTS {
                        out.write_u64::<LittleEndian>(rid as u64)?;
                    } else {
                        out.write_u32::<LittleEndian>(rid as u32)?;
                    }
                }
            }
        }
    }

    // 4. RuntimeInfo
    out.write_u32::<LittleEndian>(MAGIC_RUNTIME_INFO)?;
    let vm = r
        .read_single_bytes(EntryType::Metadata_VirtualMachineInformation)?
        .unwrap_or_else(|| vec![0u8; 24]);
    out.write_all(&vm[..24])?;

    // 5. Native Allocations (`capture_flags & 0x04`)
    if (capture_flags & 0x04) != 0 {
        out.write_u32::<LittleEndian>(MAGIC_NATIVE_ALLOC_HDR_1)?;
        out.write_u32::<LittleEndian>(MAGIC_NATIVE_ALLOC_HDR_2)?;
        out.write_u32::<LittleEndian>(NATIVE_ALLOC_SUBVERSION)?;

        let lbl_names = r.read_dynamic_bytes_array(EntryType::NativeMemoryLabels_Name)?;
        let lbl_sizes = r.read_u64_array(EntryType::NativeMemoryLabels_Size)?;
        let lbl_aids = r.read_u32_array(EntryType::NativeMemoryLabels_AllocatorIdentifier)?;
        out.write_u32::<LittleEndian>(MAGIC_MEM_LABELS_BEGIN)?;
        out.write_u32::<LittleEndian>(lbl_names.len() as u32)?;
        for i in 0..lbl_names.len() {
            write_data_u32(&mut out, &lbl_names[i])?;
            if version >= format_version::MEM_LABEL_SIZE_AND_HEAP_ID {
                out.write_u64::<LittleEndian>(lbl_sizes.get(i).copied().unwrap_or(0))?;
            }
            if version >= format_version::GFX_RESOURCE_REFERENCES_AND_ALLOCATORS {
                out.write_u32::<LittleEndian>(lbl_aids.get(i).copied().unwrap_or(0))?;
            }
        }
        out.write_u32::<LittleEndian>(MAGIC_MEM_LABELS_END)?;

        let rt_ids = r.read_u64_array(EntryType::NativeRootReferences_Id)?;
        let rt_areas = r.read_dynamic_bytes_array(EntryType::NativeRootReferences_AreaName)?;
        let rt_objs = r.read_dynamic_bytes_array(EntryType::NativeRootReferences_ObjectName)?;
        let rt_acc = r.read_u64_array(EntryType::NativeRootReferences_AccumulatedSize)?;
        out.write_u32::<LittleEndian>(rt_ids.len() as u32)?;
        for i in 0..rt_ids.len() {
            out.write_u32::<LittleEndian>(MAGIC_ROOT_INFO_ID)?;
            out.write_u64::<LittleEndian>(rt_ids[i])?;
            out.write_u32::<LittleEndian>(MAGIC_ROOT_INFO_AREA)?;
            write_data_u32(&mut out, &rt_areas[i])?;
            out.write_u32::<LittleEndian>(MAGIC_ROOT_INFO_OBJ)?;
            write_data_u32(&mut out, &rt_objs[i])?;
            out.write_u32::<LittleEndian>(MAGIC_ROOT_INFO_SIZE)?;
            out.write_u64::<LittleEndian>(rt_acc[i])?;
            out.write_u32::<LittleEndian>(MAGIC_ROOT_INFO_END)?;
        }

        if version >= format_version::GFX_RESOURCE_REFERENCES_AND_ALLOCATORS {
            let g_ids = r.read_u64_array(EntryType::NativeGfxResourceReferences_Id)?;
            let g_sizes = r.read_u64_array(EntryType::NativeGfxResourceReferences_Size)?;
            let g_roots = r.read_u64_array(EntryType::NativeGfxResourceReferences_RootId)?;
            out.write_u32::<LittleEndian>(MAGIC_GFX_RESOURCES)?;
            out.write_u32::<LittleEndian>(g_ids.len() as u32)?;
            for i in 0..g_ids.len() {
                out.write_u64::<LittleEndian>(g_ids[i])?;
                out.write_u64::<LittleEndian>(g_sizes[i])?;
                out.write_u64::<LittleEndian>(g_roots[i])?;
            }

            let al_names =
                r.read_dynamic_bytes_array(EntryType::NativeAllocatorInfo_AllocatorName)?;
            let al_ids = r.read_u32_array(EntryType::NativeAllocatorInfo_Identifier)?;
            let al_used = r.read_u64_array(EntryType::NativeAllocatorInfo_UsedSize)?;
            let al_res = r.read_u64_array(EntryType::NativeAllocatorInfo_ReservedSize)?;
            let al_over = r.read_u64_array(EntryType::NativeAllocatorInfo_OverheadSize)?;
            let al_peak = r.read_u64_array(EntryType::NativeAllocatorInfo_PeakUsedSize)?;
            let al_cnt = r.read_u64_array(EntryType::NativeAllocatorInfo_AllocationCount)?;
            let al_flg = r.read_u32_array(EntryType::NativeAllocatorInfo_Flags)?;
            out.write_u32::<LittleEndian>(MAGIC_NATIVE_ALLOCATORS)?;
            out.write_u32::<LittleEndian>(al_names.len() as u32)?;
            for i in 0..al_names.len() {
                write_data_u32(&mut out, &al_names[i])?;
                out.write_u32::<LittleEndian>(al_ids.get(i).copied().unwrap_or(i as u32))?;
                out.write_u64::<LittleEndian>(al_used.get(i).copied().unwrap_or(0))?;
                out.write_u64::<LittleEndian>(al_res.get(i).copied().unwrap_or(0))?;
                out.write_u64::<LittleEndian>(al_over.get(i).copied().unwrap_or(0))?;
                out.write_u64::<LittleEndian>(al_peak.get(i).copied().unwrap_or(0))?;
                out.write_u64::<LittleEndian>(al_cnt.get(i).copied().unwrap_or(0))?;
                out.write_u32::<LittleEndian>(al_flg.get(i).copied().unwrap_or(0))?;
            }
        }

        // Memory Regions + Allocations: emit a single root wrapper if multiple top-level regions exist,
        // or emit a single tree when region 0 wraps children.
        let mr_names = r.read_dynamic_bytes_array(EntryType::NativeMemoryRegions_Name)?;
        let mr_parents = r.read_i32_array(EntryType::NativeMemoryRegions_ParentIndex)?;
        let mr_bases = r.read_u64_array(EntryType::NativeMemoryRegions_AddressBase)?;
        let mr_sizes = r.read_u64_array(EntryType::NativeMemoryRegions_AddressSize)?;

        let na_reg = r.read_i32_array(EntryType::NativeAllocations_MemoryRegionIndex)?;
        let na_root = r.read_u64_array(EntryType::NativeAllocations_RootReferenceId)?;
        let na_site = r.read_u64_array(EntryType::NativeAllocations_AllocationSiteId)?;
        let na_addr = r.read_u64_array(EntryType::NativeAllocations_Address)?;
        let na_size = r.read_u64_array(EntryType::NativeAllocations_Size)?;
        let na_over = r.read_u32_array(EntryType::NativeAllocations_OverheadSize)?;
        let na_pad = r.read_u32_array(EntryType::NativeAllocations_PaddingSize)?;

        fn emit_region_subtree(
            reg_idx: usize,
            out: &mut Vec<u8>,
            mr_names: &[Vec<u8>],
            mr_parents: &[i32],
            mr_bases: &[u64],
            mr_sizes: &[u64],
            na_reg: &[i32],
            na_root: &[u64],
            na_site: &[u64],
            na_addr: &[u64],
            na_size: &[u64],
            na_over: &[u32],
            na_pad: &[u32],
        ) -> Result<()> {
            out.write_u32::<LittleEndian>(TAG_BEGIN_MEMORY_REGION)?;
            write_data_u32(out, &mr_names[reg_idx])?;
            out.write_u64::<LittleEndian>(mr_bases[reg_idx])?;
            out.write_u64::<LittleEndian>(mr_sizes[reg_idx])?;

            for a_i in 0..na_addr.len() {
                if na_reg.get(a_i).copied().unwrap_or(-1) == reg_idx as i32 {
                    out.write_u32::<LittleEndian>(TAG_ALLOCATION_STATE)?;
                    out.write_u64::<LittleEndian>(na_addr[a_i])?;
                    out.write_u64::<LittleEndian>(na_size[a_i])?;
                    out.write_u64::<LittleEndian>(na_root[a_i])?;
                    out.write_u32::<LittleEndian>(na_over[a_i])?;
                    out.write_u32::<LittleEndian>(na_pad[a_i])?;
                    out.write_u64::<LittleEndian>(na_site[a_i])?;
                    out.write_u32::<LittleEndian>(0)?;
                }
            }

            for child_idx in 0..mr_names.len() {
                if mr_parents.get(child_idx).copied().unwrap_or(-1) == reg_idx as i32 {
                    emit_region_subtree(
                        child_idx, out, mr_names, mr_parents, mr_bases, mr_sizes, na_reg, na_root,
                        na_site, na_addr, na_size, na_over, na_pad,
                    )?;
                }
            }

            out.write_u32::<LittleEndian>(TAG_END_MEMORY_REGION)?;
            Ok(())
        }

        let roots: Vec<usize> = (0..mr_names.len())
            .filter(|&i| mr_parents.get(i).copied().unwrap_or(-1) < 0)
            .collect();
        if roots.len() == 1 {
            emit_region_subtree(
                roots[0],
                &mut out,
                &mr_names,
                &mr_parents,
                &mr_bases,
                &mr_sizes,
                &na_reg,
                &na_root,
                &na_site,
                &na_addr,
                &na_size,
                &na_over,
                &na_pad,
            )?;
        } else {
            // Unity wraps all allocators inside a single top-level "MemoryManager" region so stack empties at end!
            out.write_u32::<LittleEndian>(TAG_BEGIN_MEMORY_REGION)?;
            write_data_u32(&mut out, b"MemoryManager")?;
            out.write_u64::<LittleEndian>(0)?;
            out.write_u64::<LittleEndian>(0)?;
            for root_idx in roots {
                emit_region_subtree(
                    root_idx,
                    &mut out,
                    &mr_names,
                    &mr_parents,
                    &mr_bases,
                    &mr_sizes,
                    &na_reg,
                    &na_root,
                    &na_site,
                    &na_addr,
                    &na_size,
                    &na_over,
                    &na_pad,
                )?;
            }
            out.write_u32::<LittleEndian>(TAG_END_MEMORY_REGION)?;
        }

        if (capture_flags & 0x0C) == 0x0C {
            let as_ids = r.read_u64_array(EntryType::NativeAllocationSites_Id)?;
            let as_lbls = r.read_u32_array(EntryType::NativeAllocationSites_MemoryLabelIndex)?;
            let as_syms =
                r.read_dynamic_bytes_array(EntryType::NativeAllocationSites_CallstackSymbols)?;
            for i in 0..as_ids.len() {
                out.write_u32::<LittleEndian>(TAG_ALLOC_SITE_ITEM)?;
                out.write_u64::<LittleEndian>(as_ids[i])?;
                out.write_u32::<LittleEndian>(as_lbls[i])?;
                let sym_bytes = &as_syms[i];
                out.write_u32::<LittleEndian>((sym_bytes.len() / 8) as u32)?;
                write_data_u32(&mut out, sym_bytes)?;
            }
            out.write_u32::<LittleEndian>(TAG_ALLOC_SITE_END)?;
        }

        if (capture_flags & 0x14) == 0x14 {
            let cs_syms = r.read_u64_array(EntryType::NativeCallstackSymbol_Symbol)?;
            let cs_strs =
                r.read_dynamic_bytes_array(EntryType::NativeCallstackSymbol_ReadableStackTrace)?;
            out.write_u32::<LittleEndian>(MAGIC_CALLSTACKS_BEGIN)?;
            out.write_u32::<LittleEndian>(cs_syms.len() as u32)?;
            for i in 0..cs_syms.len() {
                out.write_u64::<LittleEndian>(cs_syms[i])?;
                write_data_u32(&mut out, &cs_strs[i])?;
            }
            out.write_u32::<LittleEndian>(MAGIC_CALLSTACKS_END)?;
        }

        out.write_u32::<LittleEndian>(MAGIC_NATIVE_ALLOC_FOOTER)?;
    }

    // 6. Target Info & Memory Stats
    if version >= format_version::PROFILE_TARGET_INFO_AND_MEM_STATS {
        let info = r
            .read_single_bytes(EntryType::ProfileTarget_Info)?
            .unwrap_or_default();
        write_vec_u8(&mut out, &info)?;
        let stats = r
            .read_single_bytes(EntryType::ProfileTarget_MemoryStats)?
            .unwrap_or_default();
        write_vec_u8(&mut out, &stats)?;
    }

    // 7. System Memory Regions
    if version >= format_version::SYSTEM_MEMORY_REGIONS {
        let sr_addrs = r.read_u64_array(EntryType::SystemMemoryRegions_Address)?;
        let sr_sizes = r.read_u64_array(EntryType::SystemMemoryRegions_Size)?;
        let sr_res = r.read_u64_array(EntryType::SystemMemoryRegions_Resident)?;
        let sr_types = r.read_u16_array(EntryType::SystemMemoryRegions_Type)?;
        let sr_names = r.read_dynamic_bytes_array(EntryType::SystemMemoryRegions_Name)?;
        out.write_u32::<LittleEndian>(MAGIC_SYS_REGIONS_BEGIN)?;
        out.write_u32::<LittleEndian>(sr_addrs.len() as u32)?;
        for i in 0..sr_addrs.len() {
            out.write_u64::<LittleEndian>(sr_addrs[i])?;
            out.write_u64::<LittleEndian>(sr_sizes[i])?;
            out.write_u64::<LittleEndian>(sr_res[i])?;
            out.write_u16::<LittleEndian>(sr_types[i])?;
            write_data_u32(&mut out, &sr_names[i])?;
        }
        out.write_u32::<LittleEndian>(MAGIC_SYS_REGIONS_END)?;
    }

    // 8. System Memory Resident Pages
    if version >= format_version::SYSTEM_MEMORY_RESIDENT_PAGES {
        let rp_addrs = r.read_u64_array(EntryType::SystemMemoryResidentPages_Address)?;
        let rp_first = r.read_u32_array(EntryType::SystemMemoryResidentPages_FirstPageIndex)?;
        let rp_last = r.read_u32_array(EntryType::SystemMemoryResidentPages_LastPageIndex)?;
        let rp_psize = r
            .read_single_u32(EntryType::SystemMemoryResidentPages_PageSize)?
            .unwrap_or(4096);
        let rp_state = r
            .read_dynamic_bytes_array(EntryType::SystemMemoryResidentPages_PagesState)?
            .into_iter()
            .next()
            .unwrap_or_default();

        out.write_u32::<LittleEndian>(MAGIC_RESIDENT_PAGES_BEGIN)?;
        out.write_u32::<LittleEndian>(rp_addrs.len() as u32)?;
        for i in 0..rp_addrs.len() {
            out.write_u64::<LittleEndian>(rp_addrs[i])?;
            out.write_u32::<LittleEndian>(rp_first[i])?;
            out.write_u32::<LittleEndian>(rp_last[i])?;
        }
        out.write_u32::<LittleEndian>(rp_psize)?;
        write_data_u32(&mut out, &rp_state)?;
        out.write_u32::<LittleEndian>(MAGIC_RESIDENT_PAGES_END)?;
    }

    out.write_u32::<LittleEndian>(MAGIC_STREAM_FOOTER)?;
    Ok(out)
}

#[test]
fn v19_index_width_follows_target_table() -> Result<()> {
    use EntryType::*;
    for (objects, types, refs) in [(65534usize, 65537usize, 65537usize), (65537, 2, 1)] {
        let mut w = SnapshotWriter::new(4096);
        w.set_single_u32(Metadata_Version, format_version::MANAGED_OBJECTS_AND_REFERENCES);
        w.set_single_u32(Metadata_CaptureFlags, 1);
        w.set_u32_array(TypeDescriptions_Flags, &vec![0; types]);
        w.set_u32_array(TypeDescriptions_BaseOrElementTypeIndex, &vec![u32::MAX; types]);
        w.set_u32_array(TypeDescriptions_Size, &vec![16; types]);
        w.set_u64_array(TypeDescriptions_TypeInfoAddress, &(0..types as u64).map(|i| 0x800000+i*16).collect::<Vec<_>>());
        w.set_utf8_array(TypeDescriptions_Name, &(0..types).map(|i|format!("Type{i}")).collect::<Vec<_>>());
        w.set_utf8_array(TypeDescriptions_Assembly, &vec!["Game";types]);
        w.set_u64_array(ManagedObjects_Address, &(0..objects as u64).map(|i|0x10000+i*16).collect::<Vec<_>>());
        w.set_u32_array(ManagedObjects_TypeIndex, &vec![(types-1) as u32;objects]);
        w.set_u32_array(ManagedReferences_FromObjectIndex, &vec![0;refs]);
        w.set_u32_array(ManagedReferences_ToObjectIndex, &vec![(objects-1) as u32;refs]);
        w.set_u32_array(ManagedRoots_ObjectIndex, &[(objects-1) as u32]);
        w.set_u32_array(ManagedRoots_RootType, &[1]);
        w.set_u64_array(ManagedRoots_Address, &[0x4000]);
        let stream = encode_snap_to_unity_stream(&w.finish())?;
        let offset = |magic:u32| stream.windows(4).position(|s|s==magic.to_le_bytes()).unwrap();
        let tw = if types > 65534 {4} else {2};
        let ow = if objects > 65534 {4} else {2};
        assert_eq!(offset(MAGIC_MANAGED_REFERENCES_V19)-offset(MAGIC_MANAGED_OBJECTS_V19),12+objects*(8+tw));
        assert_eq!(offset(MAGIC_MANAGED_ROOTS_V19)-offset(MAGIC_MANAGED_REFERENCES_V19),12+refs*2*ow);
        assert_eq!(offset(MAGIC_RUNTIME_INFO)-offset(MAGIC_MANAGED_ROOTS_V19),24+ow);
        let r = SnapshotReader::from_bytes(deserialize_unity_snapshot_stream(&stream[..],4096)?)?;
        assert_eq!(r.read_packed_index_array(ManagedObjects_TypeIndex)?[0],Some(types-1));
        for entry in [ManagedReferences_ToObjectIndex,ManagedRoots_ObjectIndex] {
            assert_eq!(r.read_packed_index_array(entry)?[0],Some(objects-1));
        }
    }
    Ok(())
}
