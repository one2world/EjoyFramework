use serde::{Deserialize, Serialize};

/// Exact binary chapter indices matching `Unity.MemoryProfiler.Editor.Format.QueriedSnapshot.EntryType` in 1.1.12.
#[repr(u16)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[allow(non_camel_case_types)]
pub enum EntryType {
    Metadata_Version = 0,
    Metadata_RecordDate = 1,
    Metadata_UserMetadata = 2,
    Metadata_CaptureFlags = 3,
    Metadata_VirtualMachineInformation = 4,
    NativeTypes_Name = 5,
    NativeTypes_NativeBaseTypeArrayIndex = 6,
    NativeObjects_NativeTypeArrayIndex = 7,
    NativeObjects_HideFlags = 8,
    NativeObjects_Flags = 9,
    NativeObjects_InstanceId = 10,
    NativeObjects_Name = 11,
    NativeObjects_NativeObjectAddress = 12,
    NativeObjects_Size = 13,
    NativeObjects_RootReferenceId = 14,
    GCHandles_Target = 15,
    Connections_From = 16,
    Connections_To = 17,
    ManagedHeapSections_StartAddress = 18,
    ManagedHeapSections_Bytes = 19,
    ManagedStacks_StartAddress = 20,
    ManagedStacks_Bytes = 21,
    TypeDescriptions_Flags = 22,
    TypeDescriptions_Name = 23,
    TypeDescriptions_Assembly = 24,
    TypeDescriptions_FieldIndices = 25,
    TypeDescriptions_StaticFieldBytes = 26,
    TypeDescriptions_BaseOrElementTypeIndex = 27,
    TypeDescriptions_Size = 28,
    TypeDescriptions_TypeInfoAddress = 29,
    TypeDescriptions_TypeIndex = 30,
    FieldDescriptions_Offset = 31,
    FieldDescriptions_TypeIndex = 32,
    FieldDescriptions_Name = 33,
    FieldDescriptions_IsStatic = 34,
    NativeRootReferences_Id = 35,
    NativeRootReferences_AreaName = 36,
    NativeRootReferences_ObjectName = 37,
    NativeRootReferences_AccumulatedSize = 38,
    NativeAllocations_MemoryRegionIndex = 39,
    NativeAllocations_RootReferenceId = 40,
    NativeAllocations_AllocationSiteId = 41,
    NativeAllocations_Address = 42,
    NativeAllocations_Size = 43,
    NativeAllocations_OverheadSize = 44,
    NativeAllocations_PaddingSize = 45,
    NativeMemoryRegions_Name = 46,
    NativeMemoryRegions_ParentIndex = 47,
    NativeMemoryRegions_AddressBase = 48,
    NativeMemoryRegions_AddressSize = 49,
    NativeMemoryRegions_FirstAllocationIndex = 50,
    NativeMemoryRegions_NumAllocations = 51,
    NativeMemoryLabels_Name = 52,
    NativeAllocationSites_Id = 53,
    NativeAllocationSites_MemoryLabelIndex = 54,
    NativeAllocationSites_CallstackSymbols = 55,
    NativeCallstackSymbol_Symbol = 56,
    NativeCallstackSymbol_ReadableStackTrace = 57,
    NativeObjects_GCHandleIndex = 58,
    ProfileTarget_Info = 59,
    ProfileTarget_MemoryStats = 60,
    NativeMemoryLabels_Size = 61,
    SceneObjects_Name = 62,
    SceneObjects_Path = 63,
    SceneObjects_AssetPath = 64,
    SceneObjects_BuildIndex = 65,
    SceneObjects_RootIdCounts = 66,
    SceneObjects_RootIdOffsets = 67,
    SceneObjects_RootIds = 68,
    // GfxResourceReferencesAndAllocatorsVersion = 14
    NativeMemoryLabels_AllocatorIdentifier = 69,
    NativeGfxResourceReferences_Id = 70,
    NativeGfxResourceReferences_Size = 71,
    NativeGfxResourceReferences_RootId = 72,
    NativeAllocatorInfo_AllocatorName = 73,
    NativeAllocatorInfo_Identifier = 74,
    NativeAllocatorInfo_UsedSize = 75,
    NativeAllocatorInfo_ReservedSize = 76,
    NativeAllocatorInfo_OverheadSize = 77,
    NativeAllocatorInfo_PeakUsedSize = 78,
    NativeAllocatorInfo_AllocationCount = 79,
    NativeAllocatorInfo_Flags = 80,
    // NativeObjectMetaDataVersion = 15
    ObjectMetaData_MetaDataBufferIndicies = 81,
    ObjectMetaData_MetaDataBuffer = 82,
    // SystemMemoryRegionsVersion = 16
    SystemMemoryRegions_Address = 83,
    SystemMemoryRegions_Size = 84,
    SystemMemoryRegions_Resident = 85,
    SystemMemoryRegions_Type = 86,
    SystemMemoryRegions_Name = 87,
    // SystemMemoryResidentPagesVersion = 17
    SystemMemoryResidentPages_Address = 88,
    SystemMemoryResidentPages_FirstPageIndex = 89,
    SystemMemoryResidentPages_LastPageIndex = 90,
    SystemMemoryResidentPages_PagesState = 91,
    SystemMemoryResidentPages_PageSize = 92,
    // Unity 6 (6000.x) FormatVersion = 19
    ManagedObjects_Address = 93,
    ManagedObjects_TypeIndex = 94,
    ManagedRoots_ObjectIndex = 95,
    ManagedRoots_RootType = 96,
    ManagedRoots_Address = 97,
    ManagedReferences_FromObjectIndex = 98,
    ManagedReferences_ToObjectIndex = 99,
    FieldDescriptions_Flags = 100,
    NativeObjects_PersistentObjectHandle = 101,
}

impl EntryType {
    pub const COUNT: usize = 102;

    pub fn from_index(idx: usize) -> Option<Self> {
        if idx < Self::COUNT {
            // SAFETY: EntryType is repr(u16) with contiguous variants 0..=101.
            Some(unsafe { std::mem::transmute::<u16, EntryType>(idx as u16) })
        } else {
            None
        }
    }

    /// Exact chapter format per `EntryType` matching Unity 6000.6 `MemorySnapshotFileWriter::OpenChapter`.
    pub const fn default_format(self) -> EntryFormat {
        match self {
            Self::Metadata_Version
            | Self::Metadata_RecordDate
            | Self::Metadata_UserMetadata
            | Self::Metadata_CaptureFlags
            | Self::Metadata_VirtualMachineInformation
            | Self::ProfileTarget_Info
            | Self::ProfileTarget_MemoryStats
            | Self::SystemMemoryResidentPages_PageSize => EntryFormat::SingleElement,

            Self::NativeTypes_Name
            | Self::NativeObjects_Name
            | Self::ManagedHeapSections_Bytes
            | Self::ManagedStacks_Bytes
            | Self::TypeDescriptions_Name
            | Self::TypeDescriptions_Assembly
            | Self::TypeDescriptions_FieldIndices
            | Self::TypeDescriptions_StaticFieldBytes
            | Self::FieldDescriptions_Name
            | Self::NativeRootReferences_AreaName
            | Self::NativeRootReferences_ObjectName
            | Self::NativeMemoryRegions_Name
            | Self::NativeMemoryLabels_Name
            | Self::NativeAllocationSites_CallstackSymbols
            | Self::NativeCallstackSymbol_ReadableStackTrace
            | Self::SceneObjects_Name
            | Self::SceneObjects_Path
            | Self::SceneObjects_AssetPath
            | Self::NativeAllocatorInfo_AllocatorName
            | Self::ObjectMetaData_MetaDataBuffer
            | Self::SystemMemoryRegions_Name
            | Self::SystemMemoryResidentPages_PagesState => EntryFormat::DynamicSizeElementArray,

            _ => EntryFormat::ConstantSizeElementArray,
        }
    }
}

#[repr(u16)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryFormat {
    Undefined = 0,
    SingleElement = 1,
    ConstantSizeElementArray = 2,
    DynamicSizeElementArray = 3,
}

impl EntryFormat {
    pub fn from_u16(val: u16) -> Option<Self> {
        match val {
            0 => Some(Self::Undefined),
            1 => Some(Self::SingleElement),
            2 => Some(Self::ConstantSizeElementArray),
            3 => Some(Self::DynamicSizeElementArray),
            _ => None,
        }
    }
}
