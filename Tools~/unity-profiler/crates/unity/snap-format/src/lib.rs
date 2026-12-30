pub mod entries;
pub mod reader;
pub mod types;
pub mod writer;

pub use entries::{EntryFormat, EntryType};
pub use reader::{ChapterInfo, DataBlock, ReadError, SnapshotReader};
pub use types::*;
pub use writer::{build_synthetic_unity_snapshot, SnapshotWriter};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_synthetic_v17_snapshot() {
        let bytes = build_synthetic_unity_snapshot(false);
        let reader = SnapshotReader::from_bytes(bytes).expect("open synthetic .snap");
        assert_eq!(reader.format_version(), format_version::SYSTEM_MEMORY_RESIDENT_PAGES);

        let vm_bytes = reader
            .read_single_bytes(EntryType::Metadata_VirtualMachineInformation)
            .unwrap()
            .unwrap();
        let vm = VirtualMachineInformation::from_le_bytes(&vm_bytes).unwrap();
        assert_eq!(vm.pointer_size, 8);
        assert_eq!(vm.object_header_size, 16);

        let info_bytes = reader
            .read_single_bytes(EntryType::ProfileTarget_Info)
            .unwrap()
            .unwrap();
        assert_eq!(info_bytes.len(), 520);
        let info = ProfileTargetInfo::from_le_bytes(&info_bytes).unwrap();
        assert_eq!(info.product_name, "StarArenaRPG");
        assert_eq!(info.unity_version, "2022.3.48f1");
        assert_eq!(info.platform_name(), "Android");

        let native_names = reader.read_utf8_array(EntryType::NativeObjects_Name).unwrap();
        assert_eq!(native_names.len(), 6);
        assert_eq!(native_names[4], "UI_HeroAtlas");

        let sys_names = reader
            .read_utf8_array(EntryType::SystemMemoryRegions_Name)
            .unwrap();
        assert_eq!(sys_names.len(), 4);
        assert_eq!(
            reader
                .read_single_u32(EntryType::SystemMemoryResidentPages_PageSize)
                .unwrap(),
            Some(16384)
        );
    }
}
