pub mod connection;
pub mod discovery;
pub mod unity;
pub mod usb;

pub use unity::{capture, native_stream, object_memory, profiler};

pub use object_memory::{
    capture_object_memory_from_endpoint, capture_object_memory_via_stream,
    ObjectMemoryCaptureOptions,
};
pub use profiler::{
    capture_profiler_from_endpoint, capture_profiler_via_stream, ProfilerCaptureOptions,
};

pub use capture::{
    capture_snapshot_from_endpoint, capture_snapshot_from_player, capture_via_direct_agent,
    capture_via_native_unity_player, capture_via_player_connection, spawn_mock_player_once,
    CaptureOptions, CaptureProtocol, GUID_CAPTURE_CHUNK, GUID_CAPTURE_COMPLETE, GUID_CAPTURE_ERROR,
    GUID_CAPTURE_REQUEST, UMP_MAGIC,
};
pub use connection::{
    connect_to_unity_target, dotnet_guid_bytes_to_uuid, read_general_connection_message,
    string_to_unity_guid, unity_guid_to_string, uuid_to_dotnet_guid_bytes,
    write_general_connection_message, ProfilerPlayerInfo, TargetEndpoint, UnityGeneralConnection,
    UnityTransportStream, GENERAL_CONNECTION_MAGIC, UNITY_GUID_DISCONNECT,
    UNITY_GUID_OBJECT_MEMORY_DATA, UNITY_GUID_OBJECT_MEMORY_REQUEST, UNITY_GUID_PROFILER_DATA,
    UNITY_GUID_PROFILER_ENABLE_CAPTURE, UNITY_GUID_PROFILER_FUNCTIONS_DATA,
    UNITY_GUID_PROFILER_PLAYER_INFO, UNITY_GUID_PROFILER_QUERY_CALLEES,
    UNITY_GUID_PROFILER_SCREENSHOT_FRAMES, UNITY_GUID_PROFILER_SET_AUDIO_CAPTURE,
    UNITY_GUID_PROFILER_SET_DEEP_PROFILER, UNITY_GUID_PROFILER_SET_ENABLED_CATEGORIES,
    UNITY_GUID_PROFILER_SET_MARKER_FILTERING, UNITY_GUID_PROFILER_SET_MEMORY_RECORD_MODE,
    UNITY_GUID_SNAPSHOT_DATA_BEGIN, UNITY_GUID_SNAPSHOT_DATA_CHUNK, UNITY_GUID_SNAPSHOT_DATA_END,
    UNITY_GUID_SNAPSHOT_REQUEST, UNITY_GUID_SNAPSHOT_TERMINATE,
};
pub use discovery::{
    discover_unity_players, DiscoveredPlayer, DEFAULT_DIRECT_AGENT_PORT, UNITY_MULTICAST_GROUP,
    UNITY_MULTICAST_PORTS,
};
pub use native_stream::{deserialize_unity_snapshot_stream, encode_snap_to_unity_stream};
pub use usb::{
    adb_connect_unity_player, discover_usb_unity_targets, parse_adb_devices_output,
    parse_proc_net_unix_unity_sockets, parse_usbmuxd_device_list_xml, setup_android_adb_tunnel,
    setup_ios_iproxy_tunnel, usbmuxd_connect, usbmuxd_list_devices, UsbPlatform, UsbPortTunnel,
    UsbUnityTarget, UsbmuxConnectError, UsbmuxDevice, UsbmuxSocket, DEFAULT_ADB_SERVER_PORT,
    DEFAULT_IOS_PROFILER_PORT, DEFAULT_USBMUXD_TCP_PORT, IOS_CANDIDATE_PORTS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use byteorder::{LittleEndian, WriteBytesExt};
    use std::io::{Cursor, Read, Write};
    use unity_snap_format::{
        build_synthetic_unity_snapshot, format_version, EntryType, SnapshotReader, SnapshotWriter,
    };
    use uuid::Uuid;

    struct DuplexMock {
        rx: Cursor<Vec<u8>>,
        tx: Vec<u8>,
    }

    impl Read for DuplexMock {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.rx.read(buf)
        }
    }

    impl Write for DuplexMock {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.tx.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn unity_guid_nibble_swap_and_adb_parsers() {
        // Verify exact nibble-swapped UnityGUID encoding (`StringToGUID` at `0x102eaca90`)
        let raw_guid = UNITY_GUID_SNAPSHOT_REQUEST; // "4b9386de901a4ae2bb70084edca4c7f4"
        let wire = string_to_unity_guid(raw_guid).expect("valid 32-hex guid");
        // First pair "4b" -> low nibble 4, high nibble 0xb -> 0xb4!
        assert_eq!(wire[0], 0xB4);
        // Second pair "93" -> low nibble 9, high nibble 3 -> 0x39!
        assert_eq!(wire[1], 0x39);
        assert_eq!(unity_guid_to_string(&wire), raw_guid);

        let adb_out = "List of devices attached\nR5CT912ABCD            device usb:1-1 product:dm3q model:SM_S918B device:dm3q transport_id:4\nemulator-5554          offline\n";
        let devs = parse_adb_devices_output(adb_out);
        assert_eq!(devs, vec![("R5CT912ABCD".to_string(), "SM_S918B".to_string())]);

        let unix_out = "00000000: 00000002 00000000 00010000 0001 01 12345 @Unity-com.studio.stararena\n00000000: 00000002 00000000 00010000 0001 01 12399 @jdwp-control\n";
        let socks = parse_proc_net_unix_unity_sockets(unix_out);
        assert_eq!(socks, vec!["Unity-com.studio.stararena".to_string()]);

        let mux_xml = "<plist version=\"1.0\"><dict><key>DeviceList</key><array>\
            <dict><key>DeviceID</key><integer>3265</integer><key>Properties</key><dict><key>ConnectionType</key><string>Network</string><key>DeviceID</key><integer>3265</integer><key>SerialNumber</key><string>26117ae2ad02</string></dict></dict>\
            <dict><key>DeviceID</key><integer>3266</integer><key>Properties</key><dict><key>ConnectionType</key><string>USB</string><key>DeviceID</key><integer>3266</integer><key>SerialNumber</key><string>26117ae2ad02</string></dict></dict>\
            </array></dict></plist>";
        let mux_devs = parse_usbmuxd_device_list_xml(mux_xml);
        assert_eq!(mux_devs.len(), 2);
        // USB entry MUST be sorted ahead of Network entry!
        assert_eq!(mux_devs[0].connection_type, "USB");
        assert_eq!(mux_devs[0].device_id, 3266);
    }

    #[test]
    fn native_unity_general_connection_and_v19_stream_roundtrip() {
        // Build a synthetic snapshot upgraded to Unity 6000.6 FormatVersion 19 with v19 entries!
        let base_snap = build_synthetic_unity_snapshot(true);
        let base_reader = SnapshotReader::from_bytes(base_snap).unwrap();
        let mut w19 = SnapshotWriter::new(4096);
        for idx in 0..EntryType::COUNT {
            let entry = EntryType::from_index(idx).unwrap();
            let ch = base_reader.chapter(entry);
            if ch.count() == 0 {
                continue;
            }
            match entry.default_format() {
                unity_snap_format::EntryFormat::SingleElement => {
                    if let Some(b) = base_reader.read_single_bytes(entry).unwrap() {
                        w19.set_single_bytes(entry, b);
                    }
                }
                unity_snap_format::EntryFormat::ConstantSizeElementArray => {
                    let stride = ch.entries_meta as usize;
                    let raw = base_reader
                        .read_block_range(ch.block_index as usize, 0, stride * ch.count())
                        .unwrap();
                    for elem in raw.chunks_exact(stride) {
                        w19.write_stream_entry(entry, elem);
                    }
                }
                unity_snap_format::EntryFormat::DynamicSizeElementArray => {
                    let elems = base_reader.read_dynamic_bytes_array(entry).unwrap();
                    w19.set_dynamic_bytes_array(entry, elems);
                }
                unity_snap_format::EntryFormat::Undefined => {}
            }
        }
        // Upgrade version to Unity 6000.6 v19, 8-byte EntityIds (v18+), and v19 chapters (93..=101)
        w19.set_single_u32(
            EntryType::Metadata_Version,
            format_version::MANAGED_OBJECTS_AND_REFERENCES,
        );
        for eid_entry in [
            EntryType::NativeObjects_InstanceId,
            EntryType::Connections_From,
            EntryType::Connections_To,
            EntryType::SceneObjects_RootIds,
        ] {
            let ids = base_reader.read_entity_id_array(eid_entry).unwrap();
            w19.set_i64_array(eid_entry, &ids);
        }
        let field_cnt = base_reader.entry_count(EntryType::FieldDescriptions_Name);
        w19.set_u16_array(EntryType::FieldDescriptions_Flags, &vec![0u16; field_cnt]);
        let nobj_cnt = base_reader.entry_count(EntryType::NativeObjects_Name);
        w19.set_u64_array(
            EntryType::NativeObjects_PersistentObjectHandle,
            &(0..nobj_cnt as u64).map(|i| 0x9000 + i).collect::<Vec<_>>(),
        );
        w19.set_u64_array(
            EntryType::ManagedObjects_Address,
            &[0x1000_0100, 0x1000_0500],
        );
        w19.set_u16_array(EntryType::ManagedObjects_TypeIndex, &[10, 11]);
        w19.set_u16_array(EntryType::ManagedReferences_FromObjectIndex, &[0]);
        w19.set_u16_array(EntryType::ManagedReferences_ToObjectIndex, &[1]);
        w19.set_u16_array(EntryType::ManagedRoots_ObjectIndex, &[0]);
        w19.set_u32_array(EntryType::ManagedRoots_RootType, &[1]);
        w19.set_u64_array(EntryType::ManagedRoots_Address, &[0x7FFF_0010]);

        let snap_v19 = w19.finish();
        let linear_stream =
            encode_snap_to_unity_stream(&snap_v19).expect("encode Mode-0 Unity 6 stream");

        // Wrap inside authentic `GeneralConnection` frames with unsolicited `kProfilerPlayerInfoMessage` noise
        let mut server_wire = Vec::new();
        let noise_guid = string_to_unity_guid("11223344556677889900aabbccddeeff").unwrap();
        write_general_connection_message(&mut server_wire, &noise_guid, &[0x42; 31]).unwrap();
        let begin_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_BEGIN).unwrap();
        let chunk_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_CHUNK).unwrap();
        let end_guid = string_to_unity_guid(UNITY_GUID_SNAPSHOT_DATA_END).unwrap();

        write_general_connection_message(&mut server_wire, &begin_guid, &[]).unwrap();
        for chunk in linear_stream.chunks(517) {
            write_general_connection_message(&mut server_wire, &chunk_guid, chunk).unwrap();
        }
        write_general_connection_message(&mut server_wire, &end_guid, &[]).unwrap();

        let mut duplex = DuplexMock {
            rx: Cursor::new(server_wire),
            tx: Vec::new(),
        };
        let opts = CaptureOptions {
            protocol: CaptureProtocol::NativeUnityPlayer,
            ..Default::default()
        };
        let mut progress_events = 0usize;
        let captured_snap =
            capture_via_native_unity_player(&mut duplex, &opts, &mut |_rx, _tot, _msg| {
                progress_events += 1;
            })
            .expect("zero-script native Unity 6 capture");

        assert!(progress_events >= 3);
        // Verify client sent 24B+4B `kMessageSnapshotRequest` + 24B `kMessageDisconnect`
        assert_eq!(duplex.tx.len(), 28 + 24);
        assert_eq!(
            u32::from_le_bytes(duplex.tx[0..4].try_into().unwrap()),
            GENERAL_CONNECTION_MAGIC
        );

        let decoded = SnapshotReader::from_bytes(captured_snap).expect("open decoded v19 .snap");
        assert_eq!(
            decoded.format_version(),
            format_version::MANAGED_OBJECTS_AND_REFERENCES
        );
        assert_eq!(
            decoded.read_utf8_array(EntryType::NativeObjects_Name).unwrap().len(),
            7
        );
        assert_eq!(
            decoded
                .read_packed_index_array(EntryType::ManagedObjects_TypeIndex)
                .unwrap(),
            vec![Some(10), Some(11)]
        );
        assert_eq!(
            decoded
                .read_single_u32(EntryType::SystemMemoryResidentPages_PageSize)
                .unwrap(),
            Some(16384)
        );
    }

    #[test]
    fn parse_unity_multicast_beacon_and_guid_roundtrip() {
        let raw = "[IP] 192.168.1.42 [Port] 55012 [Flags] 3 [Guid] 2575380029 [EditorId] 4264788666 [Version] 1048832 [Id] AndroidPlayer(Pixel_8):55012 [Debug] 1 [PackageName] com.studio.stararena [CustomPort] 56500";
        let player = DiscoveredPlayer::parse_beacon(raw, None, 54997).expect("parse beacon");
        assert_eq!(player.ip, "192.168.1.42");
        assert_eq!(player.profiler_port, 55012);
        assert_eq!(player.custom_agent_port, Some(56500));
        assert_eq!(player.guid, 2575380029);
        assert_eq!(player.package_name.as_deref(), Some("com.studio.stararena"));
        assert!(player.debug_enabled);

        let id = Uuid::parse_str(GUID_CAPTURE_REQUEST).unwrap();
        let dotnet_bytes = uuid_to_dotnet_guid_bytes(id);
        assert_eq!(dotnet_guid_bytes_to_uuid(&dotnet_bytes), id);
    }

    #[test]
    fn framing_roundtrip_direct_agent_and_player_connection_guid() {
        let snap = build_synthetic_unity_snapshot(false);

        // 1. Direct UMP1 framing stream test
        let mut server_resp = Vec::new();
        let mut prog = Vec::new();
        prog.write_u64::<LittleEndian>(snap.len() as u64).unwrap();
        prog.extend_from_slice(b"Streaming...");
        server_resp.extend_from_slice(UMP_MAGIC);
        server_resp.push(0);
        server_resp.write_u32::<LittleEndian>(prog.len() as u32).unwrap();
        server_resp.extend_from_slice(&prog);
        for chunk in snap.chunks(1024) {
            server_resp.extend_from_slice(UMP_MAGIC);
            server_resp.push(1);
            server_resp.write_u32::<LittleEndian>(chunk.len() as u32).unwrap();
            server_resp.extend_from_slice(chunk);
        }
        server_resp.extend_from_slice(UMP_MAGIC);
        server_resp.push(2);
        server_resp.write_u32::<LittleEndian>(0).unwrap();

        let mut duplex = DuplexMock {
            rx: Cursor::new(server_resp),
            tx: Vec::new(),
        };
        let opts = CaptureOptions::default();
        let mut cb_count = 0usize;
        let out_bytes =
            capture_via_direct_agent(&mut duplex, &opts, &mut |_rx, _tot, _m| cb_count += 1)
                .expect("UMP1 decode");
        assert_eq!(&duplex.tx[0..4], UMP_MAGIC);
        assert!(cb_count >= 2);
        assert_eq!(SnapshotReader::from_bytes(out_bytes).unwrap().format_version(), 17);

        // 2. Unity PlayerConnection GUID framing stream test
        let mut pc_resp = Vec::new();
        let chunk_guid = uuid_to_dotnet_guid_bytes(Uuid::parse_str(GUID_CAPTURE_CHUNK).unwrap());
        let done_guid = uuid_to_dotnet_guid_bytes(Uuid::parse_str(GUID_CAPTURE_COMPLETE).unwrap());
        for chunk in snap.chunks(2048) {
            let mut payload = Vec::new();
            payload.write_u64::<LittleEndian>(snap.len() as u64).unwrap();
            payload.extend_from_slice(chunk);
            capture::write_player_connection_frame(&mut pc_resp, &chunk_guid, &payload).unwrap();
        }
        capture::write_player_connection_frame(&mut pc_resp, &done_guid, &[]).unwrap();

        let mut pc_duplex = DuplexMock {
            rx: Cursor::new(pc_resp),
            tx: Vec::new(),
        };
        let pc_opts = CaptureOptions {
            protocol: CaptureProtocol::PlayerConnectionGuid,
            ..Default::default()
        };
        let pc_bytes =
            capture_via_player_connection(&mut pc_duplex, &pc_opts, &mut |_r, _t, _m| {})
                .expect("PlayerConnection GUID decode");
        assert_eq!(SnapshotReader::from_bytes(pc_bytes).unwrap().format_version(), 17);
    }

    #[test]
    fn multiplexed_object_memory_and_pd3u_profiler_wire_capture() {
        // 1. Test `capture_object_memory_via_stream` with unsolicited `kProfilerPlayerInfoMessage`
        let mut fake_omem = Vec::new();
        fake_omem.write_u32::<LittleEndian>(1).unwrap(); // LE
        fake_omem.write_u32::<LittleEndian>(3).unwrap(); // v3
        fake_omem.write_u32::<LittleEndian>(0).unwrap(); // 0 refs
        fake_omem.write_u32::<LittleEndian>(0).unwrap(); // 0 entries
        fake_omem.write_u32::<LittleEndian>(0xAFAF_AFAF).unwrap();

        let mut omem_wire = Vec::new();
        let info_guid = string_to_unity_guid(UNITY_GUID_PROFILER_PLAYER_INFO).unwrap();
        let omem_data_guid = string_to_unity_guid(UNITY_GUID_OBJECT_MEMORY_DATA).unwrap();
        write_general_connection_message(&mut omem_wire, &info_guid, &[2, 0, 0, 0, 1, 2, 3]).unwrap();
        write_general_connection_message(&mut omem_wire, &omem_data_guid, &fake_omem).unwrap();

        let mut duplex = DuplexMock {
            rx: Cursor::new(omem_wire),
            tx: Vec::new(),
        };
        let got_omem = capture_object_memory_via_stream(
            &mut duplex,
            &ObjectMemoryCaptureOptions::default(),
            |_, _| {},
        )
        .expect("capture omem");
        assert_eq!(got_omem, fake_omem);
        // Request (24+4=28B) + Disconnect (24B)
        assert_eq!(duplex.tx.len(), 52);

        // 2. Test `capture_profiler_via_stream` stopping cleanly after `max_frames = 2`
        let mut pd3u_stream = Vec::new();
        pd3u_stream.write_u32::<LittleEndian>(0x5533_4450).unwrap();
        pd3u_stream.extend_from_slice(&[1, 0, 8, 0]);
        pd3u_stream.write_u32::<LittleEndian>(0x2025_0101).unwrap();
        pd3u_stream.write_u64::<LittleEndian>(1).unwrap();
        pd3u_stream.write_u64::<LittleEndian>(1).unwrap();
        pd3u_stream.write_u64::<LittleEndian>(1).unwrap();
        pd3u_stream.extend_from_slice(&[0u8; 20]); // 56B header

        for fidx in [10u32, 11u32] {
            let mut blk = Vec::new();
            blk.write_u16::<LittleEndian>(0x0000).unwrap();
            blk.write_u32::<LittleEndian>(1).unwrap();
            blk.write_u64::<LittleEndian>(1000 * fidx as u64).unwrap();
            blk.write_u32::<LittleEndian>(fidx).unwrap();

            pd3u_stream.write_u32::<LittleEndian>(0xB10C_7EAD).unwrap();
            pd3u_stream.write_u32::<LittleEndian>(1).unwrap();
            pd3u_stream.write_u64::<LittleEndian>(u64::MAX).unwrap();
            pd3u_stream.write_u32::<LittleEndian>(blk.len() as u32).unwrap();
            pd3u_stream.extend_from_slice(&blk);
            pd3u_stream
                .write_u32::<LittleEndian>((28 + blk.len()) as u32)
                .unwrap();
            pd3u_stream.write_u32::<LittleEndian>(0xB10C_F007).unwrap();
        }

        let prof_data_guid = string_to_unity_guid(UNITY_GUID_PROFILER_DATA).unwrap();
        let mut prof_wire = Vec::new();
        write_general_connection_message(&mut prof_wire, &info_guid, &[2, 0, 0, 0]).unwrap();
        for chunk in pd3u_stream.chunks(37) {
            write_general_connection_message(&mut prof_wire, &prof_data_guid, chunk).unwrap();
        }

        let mut p_duplex = DuplexMock {
            rx: Cursor::new(prof_wire),
            tx: Vec::new(),
        };
        let p_opts = ProfilerCaptureOptions {
            max_frames: 2,
            ..Default::default()
        };
        let mut last_frames = 0usize;
        let got_pd3u = capture_profiler_via_stream(&mut p_duplex, &p_opts, |_, fc, _| {
            last_frames = fc;
        })
        .expect("capture pd3u");
        assert_eq!(last_frames, 2);
        assert_eq!(got_pd3u, pd3u_stream);
    }
}
