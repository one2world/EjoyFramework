use anyhow::Result;
use byteorder::{LittleEndian, ReadBytesExt};
use chrono::{DateTime, Utc};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::Path;
use unity_snap_format::{
    dotnet_ticks_to_utc, format_version, CaptureFlags, EntryType, HideFlags, NativeObjectMeta,
    ObjectFlags, ProfileTargetInfo, ProfileTargetMemoryStats, SnapshotReader, SystemMemoryType,
    TypeFlags, UserMetadata, VirtualMachineInformation,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeType {
    pub index: usize,
    pub name: String,
    pub base_type_index: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeObject {
    pub index: usize,
    pub name: String,
    pub instance_id: i64,
    pub native_type_index: usize,
    pub address: u64,
    pub size: u64,
    pub root_reference_id: i64,
    pub flags: ObjectFlags,
    pub hide_flags: HideFlags,
    pub gc_handle_index: Option<usize>,
    pub managed_object_index: Option<usize>,
    pub metadata: Option<NativeObjectMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeRootReference {
    pub index: usize,
    pub id: i64,
    pub area_name: String,
    pub object_name: String,
    pub accumulated_size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeAllocation {
    pub index: usize,
    pub memory_region_index: i32,
    pub root_reference_id: i64,
    pub allocation_site_id: u64,
    pub address: u64,
    pub size: u64,
    pub overhead_size: i32,
    pub padding_size: i32,
}

impl NativeAllocation {
    pub fn full_size(&self) -> u64 {
        self.size
            .saturating_add(self.overhead_size.max(0) as u64)
            .saturating_add(self.padding_size.max(0) as u64)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeMemoryRegion {
    pub index: usize,
    pub name: String,
    pub parent_index: Option<usize>,
    pub address_base: u64,
    pub address_size: u64,
    pub first_allocation_index: i32,
    pub num_allocations: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeMemoryLabel {
    pub index: usize,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeAllocationSite {
    pub id: u64,
    pub memory_label_index: Option<usize>,
    pub callstack_symbols: Vec<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeAllocatorInfo {
    pub name: String,
    pub used_size: u64,
    pub reserved_size: u64,
    pub overhead_size: u64,
    pub peak_used_size: u64,
    pub allocation_count: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GfxResourceReference {
    pub id: u64,
    pub size: u64,
    pub root_id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneObject {
    pub name: String,
    pub path: String,
    pub asset_path: String,
    pub build_index: i32,
    pub root_ids: Vec<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemMemoryRegion {
    pub index: usize,
    pub name: String,
    pub address: u64,
    pub size: u64,
    pub resident: u64,
    pub memory_type: SystemMemoryType,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResidentPages {
    pub page_size: u32,
    pub region_addresses: Vec<u64>,
    pub first_page_indices: Vec<i32>,
    pub last_page_indices: Vec<i32>,
    pub pages_bitset: Vec<u8>,
}

impl ResidentPages {
    pub fn is_page_resident(&self, page_idx: usize) -> bool {
        let byte_idx = page_idx >> 3;
        let bit_idx = page_idx & 7;
        self.pages_bitset
            .get(byte_idx)
            .map(|b| (b & (1 << bit_idx)) != 0)
            .unwrap_or(false)
    }

    pub fn resident_page_count(&self) -> usize {
        self.pages_bitset.iter().map(|b| b.count_ones() as usize).sum()
    }

    /// Computes resident bytes for `region_idx` from the v17 `PagesState` bitset (`SystemMemoryResidentPagesEntriesCache.cs`).
    pub fn region_resident_bytes(&self, region_idx: usize, region_size: u64) -> Option<u64> {
        let first = *self.first_page_indices.get(region_idx)?;
        let last = *self.last_page_indices.get(region_idx)?;
        if first < 0 || last < first || self.page_size == 0 {
            return None;
        }
        let mut pages = 0u64;
        for p in (first as usize)..=(last as usize) {
            if self.is_page_resident(p) {
                pages += 1;
            }
        }
        Some((pages * (self.page_size as u64)).min(region_size))
    }

    /// Computes resident bytes for a sub-interval `[address, address + size)` inside `region_idx`
    /// matching Unity 1.1.12 `SystemMemoryResidentPagesEntriesCache.CalculateResidentMemory`.
    pub fn subrange_resident_bytes(
        &self,
        region_idx: usize,
        address: u64,
        size: u64,
    ) -> Option<u64> {
        if size == 0 || self.page_size == 0 {
            return Some(0);
        }
        let region_addr = *self.region_addresses.get(region_idx)?;
        let first = *self.first_page_indices.get(region_idx)?;
        let last = *self.last_page_indices.get(region_idx)?;
        if first < 0 || last < first || address < region_addr {
            return None;
        }
        let page_sz = self.page_size as u64;
        let addr_delta = address - region_addr;
        let beg_page = (addr_delta / page_sz) as i64 + (first as i64);
        let end_page = ((addr_delta + size - 1) / page_sz) as i64 + (first as i64);
        if beg_page < (first as i64) || end_page > (last as i64) {
            return None;
        }
        let mut res = 0u64;
        for p in (beg_page as usize)..=(end_page as usize) {
            if self.is_page_resident(p) {
                res += page_sz;
            }
        }
        if self.is_page_resident(beg_page as usize) {
            let head = address % page_sz;
            res = res.saturating_sub(head);
        }
        if self.is_page_resident(end_page as usize) {
            let tail = (address + size) % page_sz;
            if tail > 0 {
                res = res.saturating_sub(page_sz - tail);
            }
        }
        Some(res.min(size))
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemorySectionKind {
    GarbageCollector,
    VirtualMachine,
    ManagedStack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemorySection {
    pub index: usize,
    pub start_address: u64,
    pub kind: MemorySectionKind,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

impl MemorySection {
    pub fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    pub fn end_address(&self) -> u64 {
        self.start_address + self.size()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ManagedField {
    pub index: usize,
    pub name: String,
    pub offset: i32,
    pub type_index: usize,
    pub is_static: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ManagedType {
    pub index: usize,
    pub name: String,
    pub assembly: String,
    pub flags: TypeFlags,
    pub array_rank: usize,
    pub size: i32,
    pub base_or_element_type_index: Option<usize>,
    pub type_info_address: u64,
    pub declared_field_indices: Vec<usize>,
    pub instance_field_indices: Vec<usize>,
    pub static_field_indices: Vec<usize>,
    #[serde(skip)]
    pub static_field_bytes: Vec<u8>,
    pub is_unity_object: bool,
}

impl ManagedType {
    pub fn is_value_type(&self) -> bool {
        self.flags.contains(TypeFlags::VALUE_TYPE)
    }

    pub fn is_array(&self) -> bool {
        self.flags.contains(TypeFlags::ARRAY)
    }
}

/// Fully parsed & indexed in-memory representation of a Unity `.snap` file.
pub struct RawSnapshotData {
    pub source_name: String,
    pub file_size: usize,
    pub format_version: u32,
    pub record_date: Option<DateTime<Utc>>,
    pub user_metadata: UserMetadata,
    pub capture_flags: CaptureFlags,
    pub vm_info: VirtualMachineInformation,
    pub target_info: Option<ProfileTargetInfo>,
    pub memory_stats: Option<ProfileTargetMemoryStats>,

    pub native_types: Vec<NativeType>,
    pub native_objects: Vec<NativeObject>,
    pub native_roots: Vec<NativeRootReference>,
    pub native_connections: Vec<(i64, i64)>,

    pub native_allocations: Vec<NativeAllocation>,
    pub native_regions: Vec<NativeMemoryRegion>,
    pub native_labels: Vec<NativeMemoryLabel>,
    pub native_sites: FxHashMap<u64, NativeAllocationSite>,
    pub native_symbols: FxHashMap<u64, String>,
    pub gfx_resources: Vec<GfxResourceReference>,
    pub native_allocators: Vec<NativeAllocatorInfo>,
    pub scene_objects: Vec<SceneObject>,
    pub system_regions: Vec<SystemMemoryRegion>,
    pub resident_pages: Option<ResidentPages>,

    pub managed_types: Vec<ManagedType>,
    pub managed_fields: Vec<ManagedField>,
    pub gc_handles: Vec<u64>,
    pub heap_sections: Vec<MemorySection>,
    pub stack_sections: Vec<MemorySection>,
    /// Unity 6 (`v19`) pre-crawled managed object table `(address, optional_type_index)`, preserving 1:1 slot indices.
    pub v19_managed_objects: Vec<(u64, Option<usize>)>,
    /// Unity 6 (`v19`) pre-crawled managed reference edges `(from_object_index, to_object_index)`.
    pub v19_managed_references: Vec<(usize, usize)>,
    /// Unity 6 (`v19`) pre-crawled managed roots `(object_index, root_type, root_address)`.
    pub v19_managed_roots: Vec<(usize, u32, u64)>,

    pub type_info_to_index: FxHashMap<u64, usize>,
    pub string_type_index: Option<usize>,
    pub unity_object_type_index: Option<usize>,
    pub cached_ptr_offset: Option<usize>,
}

impl RawSnapshotData {
    pub fn load_file<P: AsRef<Path>>(path: P) -> Result<Self> {
        let name = path.as_ref().display().to_string();
        let reader = SnapshotReader::open(path)?;
        Self::from_reader(name, &reader)
    }

    pub fn load_bytes(source_name: impl Into<String>, bytes: Vec<u8>) -> Result<Self> {
        let reader = SnapshotReader::from_bytes(bytes)?;
        Self::from_reader(source_name.into(), &reader)
    }

    pub fn from_reader(source_name: String, reader: &SnapshotReader) -> Result<Self> {
        let fv = reader.format_version();
        let record_date = reader
            .read_single_i64(EntryType::Metadata_RecordDate)?
            .and_then(dotnet_ticks_to_utc);

        let user_metadata = reader
            .read_single_bytes(EntryType::Metadata_UserMetadata)?
            .map(|b| UserMetadata::parse(&b, fv))
            .unwrap_or_default();

        let capture_flags = reader
            .read_single_u32(EntryType::Metadata_CaptureFlags)?
            .map(CaptureFlags::from_bits_truncate)
            .unwrap_or_default();

        let vm_info = reader
            .read_single_bytes(EntryType::Metadata_VirtualMachineInformation)?
            .and_then(|b| VirtualMachineInformation::from_le_bytes(&b))
            .unwrap_or_else(VirtualMachineInformation::il2cpp_64);

        let target_info = if fv >= format_version::PROFILE_TARGET_INFO_AND_MEM_STATS {
            reader
                .read_single_bytes(EntryType::ProfileTarget_Info)?
                .and_then(|b| ProfileTargetInfo::from_le_bytes(&b))
        } else {
            None
        };

        let memory_stats = if fv >= format_version::PROFILE_TARGET_INFO_AND_MEM_STATS {
            reader
                .read_single_bytes(EntryType::ProfileTarget_MemoryStats)?
                .and_then(|b| ProfileTargetMemoryStats::from_le_bytes(&b))
        } else {
            None
        };

        // Native Types
        let nt_names = reader.read_utf8_array(EntryType::NativeTypes_Name)?;
        let nt_bases = reader.read_i32_array(EntryType::NativeTypes_NativeBaseTypeArrayIndex)?;
        let native_types: Vec<NativeType> = nt_names
            .into_iter()
            .enumerate()
            .map(|(i, name)| NativeType {
                index: i,
                name,
                base_type_index: nt_bases
                    .get(i)
                    .copied()
                    .and_then(|b| (b >= 0).then_some(b as usize)),
            })
            .collect();

        // ObjectMetaData (v15)
        let meta_indices = if fv >= format_version::NATIVE_OBJECT_META_DATA {
            reader.read_i32_array(EntryType::ObjectMetaData_MetaDataBufferIndicies)?
        } else {
            Vec::new()
        };
        let meta_buffers = if fv >= format_version::NATIVE_OBJECT_META_DATA {
            reader.read_dynamic_bytes_array(EntryType::ObjectMetaData_MetaDataBuffer)?
        } else {
            Vec::new()
        };

        // Native Objects
        let no_names = reader.read_utf8_array(EntryType::NativeObjects_Name)?;
        let no_types = reader.read_i32_array(EntryType::NativeObjects_NativeTypeArrayIndex)?;
        let no_hide = reader.read_i32_array(EntryType::NativeObjects_HideFlags)?;
        let no_flags = reader.read_i32_array(EntryType::NativeObjects_Flags)?;
        let no_ids = reader.read_entity_id_array(EntryType::NativeObjects_InstanceId)?;
        let no_addrs = reader.read_u64_array(EntryType::NativeObjects_NativeObjectAddress)?;
        let no_sizes = reader.read_u64_array(EntryType::NativeObjects_Size)?;
        let no_roots = reader.read_i64_array(EntryType::NativeObjects_RootReferenceId)?;
        let no_gch = if fv >= format_version::NATIVE_CONNECTIONS_AS_INSTANCE_IDS {
            reader.read_i32_array(EntryType::NativeObjects_GCHandleIndex)?
        } else {
            Vec::new()
        };

        let no_count = no_ids.len().max(no_names.len());
        let mut native_objects = Vec::with_capacity(no_count);
        for i in 0..no_count {
            let native_type_index = no_types.get(i).copied().unwrap_or(0).max(0) as usize;
            let type_name = native_types
                .get(native_type_index)
                .map(|t| t.name.as_str())
                .unwrap_or("");
            let metadata = meta_indices
                .get(i)
                .copied()
                .and_then(|m_idx| (m_idx >= 0).then_some(m_idx as usize))
                .and_then(|m_idx| meta_buffers.get(m_idx))
                .and_then(|buf| NativeObjectMeta::decode(type_name, buf));

            native_objects.push(NativeObject {
                index: i,
                name: no_names.get(i).cloned().unwrap_or_default(),
                instance_id: no_ids.get(i).copied().unwrap_or(0),
                native_type_index,
                address: no_addrs.get(i).copied().unwrap_or(0),
                size: no_sizes.get(i).copied().unwrap_or(0),
                root_reference_id: no_roots.get(i).copied().unwrap_or(0),
                flags: ObjectFlags::from_bits_truncate(no_flags.get(i).copied().unwrap_or(0)),
                hide_flags: HideFlags::from_bits_truncate(no_hide.get(i).copied().unwrap_or(0)),
                gc_handle_index: no_gch
                    .get(i)
                    .copied()
                    .and_then(|g| (g >= 0).then_some(g as usize)),
                managed_object_index: None,
                metadata,
            });
        }

        // Native Root References
        let nr_ids = reader.read_i64_array(EntryType::NativeRootReferences_Id)?;
        let nr_areas = reader.read_utf8_array(EntryType::NativeRootReferences_AreaName)?;
        let nr_names = reader.read_utf8_array(EntryType::NativeRootReferences_ObjectName)?;
        let nr_accum = reader.read_u64_array(EntryType::NativeRootReferences_AccumulatedSize)?;
        let mut native_roots = Vec::with_capacity(nr_ids.len());
        for (i, id) in nr_ids.into_iter().enumerate() {
            native_roots.push(NativeRootReference {
                index: i,
                id,
                area_name: nr_areas.get(i).cloned().unwrap_or_default(),
                object_name: nr_names.get(i).cloned().unwrap_or_default(),
                accumulated_size: nr_accum.get(i).copied().unwrap_or(0),
            });
        }

        let conn_from = reader.read_entity_id_array(EntryType::Connections_From)?;
        let conn_to = reader.read_entity_id_array(EntryType::Connections_To)?;
        let native_connections: Vec<(i64, i64)> = conn_from.into_iter().zip(conn_to).collect();

        // Native Regions, Labels, Sites, Symbols, Allocations
        let reg_names = reader.read_utf8_array(EntryType::NativeMemoryRegions_Name)?;
        let reg_parents = reader.read_i32_array(EntryType::NativeMemoryRegions_ParentIndex)?;
        let reg_bases = reader.read_u64_array(EntryType::NativeMemoryRegions_AddressBase)?;
        let reg_sizes = reader.read_u64_array(EntryType::NativeMemoryRegions_AddressSize)?;
        let reg_first = reader.read_i32_array(EntryType::NativeMemoryRegions_FirstAllocationIndex)?;
        let reg_num = reader.read_i32_array(EntryType::NativeMemoryRegions_NumAllocations)?;
        let native_regions: Vec<NativeMemoryRegion> = reg_names
            .into_iter()
            .enumerate()
            .map(|(i, name)| NativeMemoryRegion {
                index: i,
                name,
                parent_index: reg_parents
                    .get(i)
                    .copied()
                    .and_then(|p| (p >= 0).then_some(p as usize)),
                address_base: reg_bases.get(i).copied().unwrap_or(0),
                address_size: reg_sizes.get(i).copied().unwrap_or(0),
                first_allocation_index: reg_first.get(i).copied().unwrap_or(0),
                num_allocations: reg_num.get(i).copied().unwrap_or(0),
            })
            .collect();

        let lbl_names = reader.read_utf8_array(EntryType::NativeMemoryLabels_Name)?;
        let lbl_sizes = if fv >= format_version::MEM_LABEL_SIZE_AND_HEAP_ID {
            reader.read_u64_array(EntryType::NativeMemoryLabels_Size)?
        } else {
            Vec::new()
        };
        let native_labels: Vec<NativeMemoryLabel> = lbl_names
            .into_iter()
            .enumerate()
            .map(|(i, name)| NativeMemoryLabel {
                index: i,
                name,
                size: lbl_sizes.get(i).copied().unwrap_or(0),
            })
            .collect();

        let sym_addrs = reader.read_u64_array(EntryType::NativeCallstackSymbol_Symbol)?;
        let sym_traces =
            reader.read_utf8_array(EntryType::NativeCallstackSymbol_ReadableStackTrace)?;
        let native_symbols: FxHashMap<u64, String> =
            sym_addrs.into_iter().zip(sym_traces).collect();

        let site_ids = reader.read_u64_array(EntryType::NativeAllocationSites_Id)?;
        let site_labels =
            reader.read_i32_array(EntryType::NativeAllocationSites_MemoryLabelIndex)?;
        let site_syms =
            reader.read_dynamic_u64_nested(EntryType::NativeAllocationSites_CallstackSymbols)?;
        let mut native_sites = FxHashMap::default();
        for (i, id) in site_ids.into_iter().enumerate() {
            native_sites.insert(
                id,
                NativeAllocationSite {
                    id,
                    memory_label_index: site_labels
                        .get(i)
                        .copied()
                        .and_then(|l| (l >= 0).then_some(l as usize)),
                    callstack_symbols: site_syms.get(i).cloned().unwrap_or_default(),
                },
            );
        }

        let na_addrs = reader.read_u64_array(EntryType::NativeAllocations_Address)?;
        let na_sizes = reader.read_u64_array(EntryType::NativeAllocations_Size)?;
        let na_regs = reader.read_i32_array(EntryType::NativeAllocations_MemoryRegionIndex)?;
        let na_roots = reader.read_i64_array(EntryType::NativeAllocations_RootReferenceId)?;
        let na_sites = reader.read_u64_array(EntryType::NativeAllocations_AllocationSiteId)?;
        let na_over = reader.read_i32_array(EntryType::NativeAllocations_OverheadSize)?;
        let na_pad = reader.read_i32_array(EntryType::NativeAllocations_PaddingSize)?;
        let native_allocations: Vec<NativeAllocation> = na_addrs
            .into_iter()
            .enumerate()
            .map(|(i, address)| NativeAllocation {
                index: i,
                memory_region_index: na_regs.get(i).copied().unwrap_or(-1),
                root_reference_id: na_roots.get(i).copied().unwrap_or(0),
                allocation_site_id: na_sites.get(i).copied().unwrap_or(0),
                address,
                size: na_sizes.get(i).copied().unwrap_or(0),
                overhead_size: na_over.get(i).copied().unwrap_or(0),
                padding_size: na_pad.get(i).copied().unwrap_or(0),
            })
            .collect();

        // Gfx & Allocators (v14)
        let gfx_resources = if fv >= format_version::GFX_RESOURCE_REFERENCES_AND_ALLOCATORS {
            let ids = reader.read_u64_array(EntryType::NativeGfxResourceReferences_Id)?;
            let sizes = reader.read_u64_array(EntryType::NativeGfxResourceReferences_Size)?;
            let roots = reader.read_i64_array(EntryType::NativeGfxResourceReferences_RootId)?;
            ids.into_iter()
                .enumerate()
                .map(|(i, id)| GfxResourceReference {
                    id,
                    size: sizes.get(i).copied().unwrap_or(0),
                    root_id: roots.get(i).copied().unwrap_or(0),
                })
                .collect()
        } else {
            Vec::new()
        };

        let native_allocators = if fv >= format_version::GFX_RESOURCE_REFERENCES_AND_ALLOCATORS {
            let names = reader.read_utf8_array(EntryType::NativeAllocatorInfo_AllocatorName)?;
            let used = reader.read_u64_array(EntryType::NativeAllocatorInfo_UsedSize)?;
            let res = reader.read_u64_array(EntryType::NativeAllocatorInfo_ReservedSize)?;
            let over = reader.read_u64_array(EntryType::NativeAllocatorInfo_OverheadSize)?;
            let peak = reader.read_u64_array(EntryType::NativeAllocatorInfo_PeakUsedSize)?;
            let cnt = reader.read_u64_array(EntryType::NativeAllocatorInfo_AllocationCount)?;
            names
                .into_iter()
                .enumerate()
                .map(|(i, name)| NativeAllocatorInfo {
                    name,
                    used_size: used.get(i).copied().unwrap_or(0),
                    reserved_size: res.get(i).copied().unwrap_or(0),
                    overhead_size: over.get(i).copied().unwrap_or(0),
                    peak_used_size: peak.get(i).copied().unwrap_or(0),
                    allocation_count: cnt.get(i).copied().unwrap_or(0),
                })
                .collect()
        } else {
            Vec::new()
        };

        // Scene Objects (v13)
        let scene_objects = if fv >= format_version::SCENE_ROOTS_AND_ASSET_BUNDLES {
            let names = reader.read_utf8_array(EntryType::SceneObjects_Name)?;
            let paths = reader.read_utf8_array(EntryType::SceneObjects_Path)?;
            let apaths = reader.read_utf8_array(EntryType::SceneObjects_AssetPath)?;
            let bidx = reader.read_i32_array(EntryType::SceneObjects_BuildIndex)?;
            let counts = reader.read_i32_array(EntryType::SceneObjects_RootIdCounts)?;
            let offsets = reader.read_i32_array(EntryType::SceneObjects_RootIdOffsets)?;
            let rids = reader.read_entity_id_array(EntryType::SceneObjects_RootIds)?;
            names
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    let off = offsets.get(i).copied().unwrap_or(0).max(0) as usize;
                    let cnt = counts.get(i).copied().unwrap_or(0).max(0) as usize;
                    let end = (off + cnt).min(rids.len());
                    let root_ids = if off <= end {
                        rids[off..end].to_vec()
                    } else {
                        Vec::new()
                    };
                    SceneObject {
                        name,
                        path: paths.get(i).cloned().unwrap_or_default(),
                        asset_path: apaths.get(i).cloned().unwrap_or_default(),
                        build_index: bidx.get(i).copied().unwrap_or(-1),
                        root_ids,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        // System Memory Regions (v16) & Resident Pages (v17)
        let mut system_regions = if fv >= format_version::SYSTEM_MEMORY_REGIONS {
            let addrs = reader.read_u64_array(EntryType::SystemMemoryRegions_Address)?;
            let sizes = reader.read_u64_array(EntryType::SystemMemoryRegions_Size)?;
            let res = reader.read_u64_array(EntryType::SystemMemoryRegions_Resident)?;
            let types = reader.read_u16_array(EntryType::SystemMemoryRegions_Type)?;
            let names = reader.read_utf8_array(EntryType::SystemMemoryRegions_Name)?;
            addrs
                .into_iter()
                .enumerate()
                .map(|(i, address)| SystemMemoryRegion {
                    index: i,
                    name: names.get(i).cloned().unwrap_or_default(),
                    address,
                    size: sizes.get(i).copied().unwrap_or(0),
                    resident: res.get(i).copied().unwrap_or(0),
                    memory_type: SystemMemoryType::from_u16(types.get(i).copied().unwrap_or(0)),
                })
                .collect()
        } else {
            Vec::new()
        };

        let resident_pages = if fv >= format_version::SYSTEM_MEMORY_RESIDENT_PAGES {
            if let Some(page_size) =
                reader.read_single_u32(EntryType::SystemMemoryResidentPages_PageSize)?
            {
                let region_addresses =
                    reader.read_u64_array(EntryType::SystemMemoryResidentPages_Address)?;
                let first_page_indices =
                    reader.read_i32_array(EntryType::SystemMemoryResidentPages_FirstPageIndex)?;
                let last_page_indices =
                    reader.read_i32_array(EntryType::SystemMemoryResidentPages_LastPageIndex)?;
                let mut bitset_chunks =
                    reader.read_dynamic_bytes_array(EntryType::SystemMemoryResidentPages_PagesState)?;
                let pages_bitset = bitset_chunks.pop().unwrap_or_default();
                Some(ResidentPages {
                    page_size,
                    region_addresses,
                    first_page_indices,
                    last_page_indices,
                    pages_bitset,
                })
            } else {
                None
            }
        } else {
            None
        };

        // Backfill per-region resident bytes from v17 bitset whenever v16 `Resident` column reported 0
        if let Some(rp) = &resident_pages {
            for reg in &mut system_regions {
                if reg.resident == 0 {
                    if let Some(calc_res) = rp.region_resident_bytes(reg.index, reg.size) {
                        reg.resident = calc_res;
                    }
                }
            }
        }

        // Managed Fields
        let fd_names = reader.read_utf8_array(EntryType::FieldDescriptions_Name)?;
        let fd_offsets = reader.read_i32_array(EntryType::FieldDescriptions_Offset)?;
        let fd_types = reader.read_i32_array(EntryType::FieldDescriptions_TypeIndex)?;
        let fd_static = reader.read_u8_array(EntryType::FieldDescriptions_IsStatic)?;
        let managed_fields: Vec<ManagedField> = fd_names
            .into_iter()
            .enumerate()
            .map(|(i, name)| ManagedField {
                index: i,
                name,
                offset: fd_offsets.get(i).copied().unwrap_or(0),
                type_index: fd_types.get(i).copied().unwrap_or(0).max(0) as usize,
                is_static: fd_static.get(i).copied().unwrap_or(0) != 0,
            })
            .collect();

        // Managed Types
        let td_flags = reader.read_i32_array(EntryType::TypeDescriptions_Flags)?;
        let td_names = reader.read_utf8_array(EntryType::TypeDescriptions_Name)?;
        let td_asms = reader.read_utf8_array(EntryType::TypeDescriptions_Assembly)?;
        let td_fids = reader.read_dynamic_i32_nested(EntryType::TypeDescriptions_FieldIndices)?;
        let td_sbytes =
            reader.read_dynamic_bytes_array(EntryType::TypeDescriptions_StaticFieldBytes)?;
        let td_bases =
            reader.read_i32_array(EntryType::TypeDescriptions_BaseOrElementTypeIndex)?;
        let td_sizes = reader.read_i32_array(EntryType::TypeDescriptions_Size)?;
        let td_addrs = reader.read_u64_array(EntryType::TypeDescriptions_TypeInfoAddress)?;

        let mut managed_types = Vec::with_capacity(td_names.len());
        let mut type_info_to_index = FxHashMap::default();
        let mut string_type_index = None;
        let mut unity_object_type_index = None;

        for (i, name) in td_names.into_iter().enumerate() {
            let raw_f = td_flags.get(i).copied().unwrap_or(0);
            let (flags, array_rank) = TypeFlags::from_raw_with_rank(raw_f);
            let base_raw = td_bases.get(i).copied().unwrap_or(-1);
            let mut size = td_sizes.get(i).copied().unwrap_or(0);
            if size < 0 && base_raw < 0 {
                size += vm_info.object_header_size as i32;
            }
            let type_info_address = td_addrs.get(i).copied().unwrap_or(0);
            if type_info_address != 0 {
                type_info_to_index.insert(type_info_address, i);
            }
            if name == "System.String" {
                string_type_index = Some(i);
            } else if name == "UnityEngine.Object" {
                unity_object_type_index = Some(i);
            }
            let declared_field_indices: Vec<usize> = td_fids
                .get(i)
                .map(|v| {
                    v.iter()
                        .copied()
                        .filter(|&fid| fid >= 0 && (fid as usize) < managed_fields.len())
                        .map(|fid| fid as usize)
                        .collect()
                })
                .unwrap_or_default();

            managed_types.push(ManagedType {
                index: i,
                name,
                assembly: td_asms.get(i).cloned().unwrap_or_default(),
                flags,
                array_rank,
                size,
                base_or_element_type_index: (base_raw >= 0).then_some(base_raw as usize),
                type_info_address,
                declared_field_indices,
                instance_field_indices: Vec::new(),
                static_field_indices: Vec::new(),
                static_field_bytes: td_sbytes.get(i).cloned().unwrap_or_default(),
                is_unity_object: false,
            });
        }

        // Populate inherited instance fields, static fields, and `is_unity_object`
        let mut cached_ptr_offset = None;
        for t_idx in 0..managed_types.len() {
            let mut inst_fields = Vec::new();
            collect_instance_fields(t_idx, &managed_types, &managed_fields, &mut inst_fields, 0);
            let stat_fields: Vec<usize> = managed_types[t_idx]
                .declared_field_indices
                .iter()
                .copied()
                .filter(|&fid| managed_fields[fid].is_static && managed_fields[fid].offset >= 0)
                .collect();

            let is_uobj = if let Some(uobj_idx) = unity_object_type_index {
                derives_from(t_idx, uobj_idx, &managed_types)
            } else {
                false
            };

            if Some(t_idx) == unity_object_type_index {
                for &fid in &managed_types[t_idx].declared_field_indices {
                    if managed_fields[fid].name == "m_CachedPtr" && managed_fields[fid].offset >= 0
                    {
                        cached_ptr_offset = Some(managed_fields[fid].offset as usize);
                    }
                }
            }

            managed_types[t_idx].instance_field_indices = inst_fields;
            managed_types[t_idx].static_field_indices = stat_fields;
            managed_types[t_idx].is_unity_object = is_uobj;
        }

        let gc_handles = reader.read_u64_array(EntryType::GCHandles_Target)?;

        // Managed Heap Sections (strip bit 63 VM flag in >= v12 and sort ascending)
        let hs_addrs = reader.read_u64_array(EntryType::ManagedHeapSections_StartAddress)?;
        let hs_bytes = reader.read_dynamic_bytes_array(EntryType::ManagedHeapSections_Bytes)?;
        let mut heap_sections: Vec<MemorySection> = hs_addrs
            .into_iter()
            .zip(hs_bytes)
            .enumerate()
            .map(|(i, (raw_addr, bytes))| {
                let is_vm = fv >= format_version::MEM_LABEL_SIZE_AND_HEAP_ID
                    && (raw_addr & (1u64 << 63)) != 0;
                let start_address = if fv >= format_version::MEM_LABEL_SIZE_AND_HEAP_ID {
                    raw_addr & !(1u64 << 63)
                } else {
                    raw_addr
                };
                MemorySection {
                    index: i,
                    start_address,
                    kind: if is_vm {
                        MemorySectionKind::VirtualMachine
                    } else {
                        MemorySectionKind::GarbageCollector
                    },
                    bytes,
                }
            })
            .collect();
        heap_sections.sort_by_key(|s| s.start_address);
        for (idx, sec) in heap_sections.iter_mut().enumerate() {
            sec.index = idx;
        }

        let ss_addrs = reader.read_u64_array(EntryType::ManagedStacks_StartAddress)?;
        let ss_bytes = reader.read_dynamic_bytes_array(EntryType::ManagedStacks_Bytes)?;
        let mut stack_sections: Vec<MemorySection> = ss_addrs
            .into_iter()
            .zip(ss_bytes)
            .enumerate()
            .map(|(i, (start_address, bytes))| MemorySection {
                index: i,
                start_address,
                kind: MemorySectionKind::ManagedStack,
                bytes,
            })
            .collect();
        stack_sections.sort_by_key(|s| s.start_address);
        for (idx, sec) in stack_sections.iter_mut().enumerate() {
            sec.index = idx;
        }

        // Unity 6 (`v19`) pre-crawled managed object/reference/root tables
        // IMPORTANT: preserve exact 1:1 slot alignment with `ManagedObjects_Address` so `FromObjectIndex`,
        // `ToObjectIndex`, and `ManagedRoots_ObjectIndex` never shift if an entry has `None` (`0xFFFF`) type index!
        let (v19_managed_objects, v19_managed_references, v19_managed_roots) =
            if fv >= format_version::MANAGED_OBJECTS_AND_REFERENCES {
                let m_addrs = reader.read_u64_array(EntryType::ManagedObjects_Address)?;
                let m_tidxs = reader.read_packed_index_array(EntryType::ManagedObjects_TypeIndex)?;
                let objs: Vec<(u64, Option<usize>)> = m_addrs
                    .into_iter()
                    .enumerate()
                    .map(|(i, addr)| {
                        let tidx = m_tidxs
                            .get(i)
                            .copied()
                            .flatten()
                            .filter(|&t| t < managed_types.len());
                        (addr, tidx)
                    })
                    .collect();

                let ref_from =
                    reader.read_packed_index_array(EntryType::ManagedReferences_FromObjectIndex)?;
                let ref_to =
                    reader.read_packed_index_array(EntryType::ManagedReferences_ToObjectIndex)?;
                let refs: Vec<(usize, usize)> = ref_from
                    .into_iter()
                    .zip(ref_to)
                    .filter_map(|(f, t)| Some((f?, t?)))
                    .collect();

                let root_objs =
                    reader.read_packed_index_array(EntryType::ManagedRoots_ObjectIndex)?;
                let root_types = reader.read_u32_array(EntryType::ManagedRoots_RootType)?;
                let root_addrs = reader.read_u64_array(EntryType::ManagedRoots_Address)?;
                let roots: Vec<(usize, u32, u64)> = root_objs
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, oidx)| {
                        Some((
                            oidx?,
                            root_types.get(i).copied().unwrap_or(0),
                            root_addrs.get(i).copied().unwrap_or(0),
                        ))
                    })
                    .collect();
                (objs, refs, roots)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };

        Ok(Self {
            source_name,
            file_size: reader.file_size(),
            format_version: fv,
            record_date,
            user_metadata,
            capture_flags,
            vm_info,
            target_info,
            memory_stats,
            native_types,
            native_objects,
            native_roots,
            native_connections,
            native_allocations,
            native_regions,
            native_labels,
            native_sites,
            native_symbols,
            gfx_resources,
            native_allocators,
            scene_objects,
            system_regions,
            resident_pages,
            managed_types,
            managed_fields,
            gc_handles,
            heap_sections,
            stack_sections,
            v19_managed_objects,
            v19_managed_references,
            v19_managed_roots,
            type_info_to_index,
            string_type_index,
            unity_object_type_index,
            cached_ptr_offset,
        })
    }

    pub fn find_heap_slice(&self, addr: u64) -> Option<(&MemorySection, &[u8])> {
        if addr == 0 || self.heap_sections.is_empty() {
            return None;
        }
        let idx = match self
            .heap_sections
            .binary_search_by_key(&addr, |s| s.start_address)
        {
            Ok(i) => i,
            Err(0) => return None,
            Err(i) => i - 1,
        };
        let sec = &self.heap_sections[idx];
        if addr < sec.end_address() {
            let off = (addr - sec.start_address) as usize;
            Some((sec, &sec.bytes[off..]))
        } else {
            None
        }
    }

    pub fn find_any_section_slice(&self, addr: u64) -> Option<(&MemorySection, &[u8])> {
        if let Some(hit) = self.find_heap_slice(addr) {
            return Some(hit);
        }
        if addr == 0 || self.stack_sections.is_empty() {
            return None;
        }
        let idx = match self
            .stack_sections
            .binary_search_by_key(&addr, |s| s.start_address)
        {
            Ok(i) => i,
            Err(0) => return None,
            Err(i) => i - 1,
        };
        let sec = &self.stack_sections[idx];
        if addr < sec.end_address() {
            let off = (addr - sec.start_address) as usize;
            Some((sec, &sec.bytes[off..]))
        } else {
            None
        }
    }

    pub fn read_ptr(&self, slice: &[u8]) -> Option<u64> {
        match self.vm_info.pointer_size {
            8 if slice.len() >= 8 => Cursor::new(&slice[..8]).read_u64::<LittleEndian>().ok(),
            4 if slice.len() >= 4 => Cursor::new(&slice[..4])
                .read_u32::<LittleEndian>()
                .ok()
                .map(|v| v as u64),
            _ => None,
        }
    }

    /// Searches all managed heap & stack sections for a byte sequence (`MemorySnapshotAnalyzer` `find` command).
    pub fn find_pattern(&self, needle: &[u8], max_hits: usize) -> Vec<PatternMatch> {
        if needle.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for sec in self.heap_sections.iter().chain(self.stack_sections.iter()) {
            if sec.bytes.len() < needle.len() {
                continue;
            }
            for pos in 0..=(sec.bytes.len() - needle.len()) {
                if &sec.bytes[pos..pos + needle.len()] == needle {
                    hits.push(PatternMatch {
                        address: sec.start_address + pos as u64,
                        section_kind: sec.kind,
                        section_index: sec.index,
                    });
                    if hits.len() >= max_hits {
                        return hits;
                    }
                }
            }
        }
        hits
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PatternMatch {
    pub address: u64,
    pub section_kind: MemorySectionKind,
    pub section_index: usize,
}

fn collect_instance_fields(
    t_idx: usize,
    types: &[ManagedType],
    fields: &[ManagedField],
    out: &mut Vec<usize>,
    depth: usize,
) {
    if depth > 64 || t_idx >= types.len() {
        return;
    }
    let ty = &types[t_idx];
    if !ty.is_value_type() && !ty.is_array() {
        if let Some(base_idx) = ty.base_or_element_type_index {
            if base_idx != t_idx {
                collect_instance_fields(base_idx, types, fields, out, depth + 1);
            }
        }
    }
    for &fid in &ty.declared_field_indices {
        let f = &fields[fid];
        if f.is_static || f.offset < 0 {
            continue;
        }
        // Skip self-referential primitive value types (e.g. System.Int32.m_value)
        if ty.is_value_type() && f.type_index == t_idx {
            continue;
        }
        out.push(fid);
    }
}

fn derives_from(mut t_idx: usize, target_base: usize, types: &[ManagedType]) -> bool {
    for _ in 0..64 {
        if t_idx == target_base {
            return true;
        }
        let Some(ty) = types.get(t_idx) else {
            return false;
        };
        if ty.is_value_type() || ty.is_array() {
            return false;
        }
        let Some(base) = ty.base_or_element_type_index else {
            return false;
        };
        if base == t_idx {
            return false;
        }
        t_idx = base;
    }
    false
}
