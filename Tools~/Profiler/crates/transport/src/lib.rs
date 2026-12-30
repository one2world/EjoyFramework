pub mod preflight;
pub mod device_lock;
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
    capture_snapshot_from_endpoint, capture_snapshot_from_player, capture_via_native_unity_player,
    spawn_mock_player_once, CaptureOptions,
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
    discover_unity_players, DiscoveredPlayer, UNITY_MULTICAST_GROUP, UNITY_MULTICAST_PORTS,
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

        // Even after the full payload, a missing end marker must fail and disconnect.
        let mut cut = DuplexMock {
            rx: Cursor::new(server_wire[..server_wire.len()-24].to_vec()), tx: Vec::new()
        };
        assert!(capture_via_native_unity_player(&mut cut, &CaptureOptions::default(),
            &mut |_,_,_| {}).is_err());
        assert_eq!(cut.tx.len(), 28+24);
        let mut duplex = DuplexMock {
            rx: Cursor::new(server_wire),
            tx: Vec::new(),
        };
        let opts = CaptureOptions::default();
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
        let raw = "[IP] 192.168.1.42 [Port] 55012 [Flags] 3 [Guid] 2575380029 [EditorId] 4264788666 [Version] 1048832 [Id] AndroidPlayer(Pixel_8):55012 [Debug] 1 [PackageName] com.studio.stararena";
        let player = DiscoveredPlayer::parse_beacon(raw, None, 54997).expect("parse beacon");
        assert_eq!(player.ip, "192.168.1.42");
        assert_eq!(player.profiler_port, 55012);
        assert_eq!(player.guid, 2575380029);
        assert_eq!(player.package_name.as_deref(), Some("com.studio.stararena"));
        assert!(player.debug_enabled);

        let id = Uuid::parse_str("d8a1c740-5b2e-4f91-9a3c-112233445566").unwrap();
        let dotnet_bytes = uuid_to_dotnet_guid_bytes(id);
        assert_eq!(dotnet_guid_bytes_to_uuid(&dotnet_bytes), id);
    }

    #[test]
    fn object_sample_rejects_reproduced_mobile_build_before_any_write() {
        let info = string_to_unity_guid(UNITY_GUID_PROFILER_PLAYER_INFO).unwrap();
        for (platform, patch, blocked) in [(8, 5, true), (11, 5, true), (8, 6, false), (2, 5, false)] {
            let mut hello = vec![2, 0, 0, 0, 0, 0, 1];
            for word in [platform, 6000u32, 6, patch, 2, 1] {
                hello.extend_from_slice(&word.to_le_bytes());
            }
            let mut wire = vec![];
            write_general_connection_message(&mut wire, &info, &hello).unwrap();
            let mut duplex = DuplexMock { rx: Cursor::new(wire), tx: vec![] };
            let err = capture_object_memory_via_stream(
                &mut duplex,
                &ObjectMemoryCaptureOptions::default(),
                |_, _| panic!("unexpected request"),
            ).unwrap_err();
            assert_eq!(err.to_string().contains("6000.6.5f1"), blocked);
            assert_eq!(duplex.tx.is_empty(), blocked);
        }
    }

    #[test]
    fn object_sample_waits_for_player_info_before_any_write() {
        for (kind, bytes) in [
            (UNITY_GUID_PROFILER_PLAYER_INFO, &[2u8, 0, 0][..]),
            (UNITY_GUID_PROFILER_PLAYER_INFO, &[2, 0, 0, 0][..]),
            (UNITY_GUID_PROFILER_PLAYER_INFO, &[2, 0, 0, 0, 1, 0, 1][..]),
            (UNITY_GUID_PROFILER_DATA, &b"PD3U"[..]),
            (UNITY_GUID_OBJECT_MEMORY_DATA, &[0; 20][..]),
            (UNITY_GUID_DISCONNECT, &[][..]),
        ] {
            let mut wire = vec![];
            write_general_connection_message(&mut wire, &string_to_unity_guid(kind).unwrap(), bytes)
                .unwrap();
            let mut duplex = DuplexMock { rx: Cursor::new(wire), tx: vec![] };
            let result = capture_object_memory_via_stream(
                &mut duplex, &ObjectMemoryCaptureOptions::default(), |_, _| panic!("early capture"),
            );
            assert!(result.is_err());
            assert!(duplex.tx.is_empty(), "{kind}");
        }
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
        let mut hello = [0; 31];
        hello[0] = 2;
        hello[7] = 2; // desktop Player
        write_general_connection_message(&mut omem_wire, &info_guid, &hello).unwrap();
        // A hello from Unity is also sent during initialization. No sample
        // must leave the client before main-thread frame boundaries advance.
        let prof_data_guid = string_to_unity_guid(UNITY_GUID_PROFILER_DATA).unwrap();
        let wire_id = |id| string_to_unity_guid(id).unwrap();
        let mut pd = vec![0u8; 56];
        pd[..5].copy_from_slice(b"PD3U\x01");
        pd[8..12].copy_from_slice(&0x2025_0101u32.to_le_bytes());
        pd[28..36].copy_from_slice(&7u64.to_le_bytes());
        for (thread, frame, ticks) in [(8u64,1u32,1u64),(8,2,2),(7,3,3),(7,3,3),(7,4,4)] {
            pd.extend_from_slice(&0xB10C_7EADu32.to_le_bytes());
            pd.extend_from_slice(&frame.to_le_bytes());
            pd.extend_from_slice(&thread.to_le_bytes());
            pd.extend_from_slice(&14u32.to_le_bytes());
            pd.extend_from_slice(&0x22u16.to_le_bytes());
            pd.extend_from_slice(&frame.to_le_bytes());
            pd.extend_from_slice(&ticks.to_le_bytes());
            pd.extend_from_slice(&42u32.to_le_bytes());
            pd.extend_from_slice(&0xB10C_F007u32.to_le_bytes());
        }
        // Buffered data following a session boundary must not trigger a request
        // or be accepted as the response to an earlier request.
        for (boundary, payload) in [
            (wire_id(UNITY_GUID_DISCONNECT), &[][..]),
            (info_guid, &hello[..]),
        ] {
            for after_request in [false, true] {
                let mut wire = omem_wire.clone();
                let split = if after_request { pd.len() } else { pd.len() - 42 };
                write_general_connection_message(&mut wire, &prof_data_guid, &pd[..split]).unwrap();
                write_general_connection_message(&mut wire, &boundary, payload).unwrap();
                let stop = wire.len();
                if !after_request {
                    write_general_connection_message(&mut wire, &prof_data_guid, &pd[split..]).unwrap();
                }
                write_general_connection_message(&mut wire, &omem_data_guid, &fake_omem).unwrap();
                let mut duplex = DuplexMock { rx: Cursor::new(wire), tx: vec![] };
                let mut progress = vec![];
                let result = capture_object_memory_via_stream(
                    &mut duplex,
                    &ObjectMemoryCaptureOptions::default(),
                    |n, _| progress.push(n),
                );
                assert!(result.is_err());
                assert_eq!(duplex.rx.position() as usize, stop);
                assert_eq!(progress, vec![0; usize::from(after_request)]);
                let mut sent = Cursor::new(duplex.tx);
                let mut requests = 0;
                while sent.position() < sent.get_ref().len() as u64 {
                    let (guid, _) = read_general_connection_message(&mut sent).unwrap();
                    if guid == wire_id(UNITY_GUID_OBJECT_MEMORY_REQUEST) {
                        requests += 1;
                    }
                }
                assert_eq!(requests, usize::from(after_request));
            }
        }
        for len in [0, 56 + 84, pd.len()-42, pd.len()-1, pd.len()] {
            let mut wire = omem_wire.clone();
            for chunk in pd[..len].chunks(37) {
                write_general_connection_message(&mut wire, &prof_data_guid, chunk).unwrap();
            }
            write_general_connection_message(&mut wire, &omem_data_guid, &fake_omem).unwrap();
            for refs in [false, true] {
                let mut duplex = DuplexMock { rx: Cursor::new(wire.clone()), tx: vec![] };
                let opts = ObjectMemoryCaptureOptions { include_object_references: refs, ..Default::default() };
                let mut progress = vec![];
                let got = capture_object_memory_via_stream(&mut duplex, &opts, |n,_| progress.push(n));
                let mut sent = Cursor::new(duplex.tx);
                let enable = wire_id(UNITY_GUID_PROFILER_ENABLE_CAPTURE);
                assert_eq!(read_general_connection_message(&mut sent).unwrap(), (enable,1u32.to_le_bytes().to_vec()));
                if len == pd.len() {
                    assert_eq!(got.unwrap(), fake_omem);
                    assert_eq!(progress, [0, fake_omem.len()]);
                    // Independent wire fixture, not a round trip through the same GUID
                    // converter. Editor 6000.6.5f1 sends the bool as a 4-byte word.
                    // The header here is from the workbench loopback, not an Editor trace.
                    let mut sample = [0u8; 28];
                    sent.read_exact(&mut sample).unwrap();
                    assert_eq!(sample, [
                        0x8f, 0x4e, 0xa5, 0x67,
                        0x41, 0x74, 0x63, 0x49, 0xbe, 0xa0, 0x94, 0x36,
                        0x78, 0xa0, 0xaa, 0x6b, 0xe3, 0xbf, 0x57, 0x70,
                        4, 0, 0, 0, u8::from(refs), 0, 0, 0,
                    ]);
                } else {
                    assert!(got.is_err() && progress.is_empty());
                }
                assert_eq!(read_general_connection_message(&mut sent).unwrap(), (enable,0u32.to_le_bytes().to_vec()));
                assert_eq!(read_general_connection_message(&mut sent).unwrap(), (wire_id(UNITY_GUID_DISCONNECT),vec![]));
                assert_eq!(sent.position() as usize, sent.get_ref().len());
            }
        }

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
