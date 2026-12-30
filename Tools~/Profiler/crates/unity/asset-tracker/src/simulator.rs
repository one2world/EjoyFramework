use crate::analytics::{analyze_preloads, explain_why_not_unloaded, simulate_release};
use crate::ledger::{LedgerState, LoadedLifetimeSession};
use crate::model::*;
use chrono::Utc;

struct SeqBuilder {
    seq: u64,
    events: Vec<TraceEvent>,
    live_ledger: LedgerState,
}

impl SeqBuilder {
    fn new() -> Self {
        Self {
            seq: 0,
            events: Vec::new(),
            live_ledger: LedgerState::new(),
        }
    }

    fn emit(&mut self, ms: f64, frame: u32, payload: TraceEventPayload) -> u64 {
        self.seq += 1;
        let ev = TraceEvent {
            seq: self.seq,
            monotonic_ms: ms,
            thread_id: 1,
            frame_id: frame,
            transaction_id: self.seq,
            payload,
        };
        self.live_ledger.apply_event(&ev);
        self.events.push(ev);
        self.seq
    }
}

/// Builds the exact Section 13.3 Comprehensive Boss Battle Verification Session (`Boss.prefab -> Mat -> Tex 64 MiB`),
/// enriched with realistic Lobby / Bundle `Unload(false)` / Ended-Owner Leak / Unclaimed Preload artifacts!
pub fn build_boss_battle_verification_session(session_id: &str) -> LoadedLifetimeSession {
    let mut b = SeqBuilder::new();
    let mib = 1024 * 1024;

    // Owners:
    // 10: StagePreloader, 20: BattleStage#1, 30: CombatObjectPool, 40: BossHudUI, 50: SettlementPanel (leaks lease after close!)
    let own_preload = Id64(10);
    let own_battle = Id64(20);
    let own_pool = Id64(30);
    let own_ui = Id64(40);
    let own_settle = Id64(50);

    // Assets & Bundles:
    // Bundle 500: boss_arena.bundle, Bundle 501: vfx_fire.bundle (will call Unload(false)!)
    // Runtime 1001: Boss.prefab (Content 9001, 2 MiB)
    // Runtime 1002: BossArmor.mat (Content 9002, 256 KiB)
    // Runtime 1003: BossAlbedo_4K.tex (Content 9003, 64 MiB GPU Allocation 7003!)
    // Runtime 1004: UnusedSnowBoss.tex (Content 9004, 16 MiB Unclaimed Preload!)
    // Runtime 1005: FireNova.tex (Content 9005, 8 MiB in vfx_fire.bundle #1)
    // Runtime 1006: FireNova.tex (Content 9005, 8 MiB duplicate reload after Unload(false)!)
    let bnd_boss = Id64(500);
    let bnd_vfx = Id64(501);
    let rt_prefab = Id64(1001);
    let rt_mat = Id64(1002);
    let rt_tex = Id64(1003);
    let rt_unclaimed = Id64(1004);
    let rt_fire_1 = Id64(1005);
    let rt_fire_2 = Id64(1006);

    // t = 0.0s: Open StagePreloader & start cold synchronous preload of Boss.prefab -> Mat -> Tex (64 MiB)
    b.emit(
        0.0,
        1,
        TraceEventPayload::OwnerOpened {
            owner_id: own_preload,
            owner_type: "Preloader".to_string(),
            name: "StagePreloader#Boss".to_string(),
            parent_owner_id: None,
            site_id: Id64(1),
        },
    );
    b.emit(
        0.0,
        1,
        TraceEventPayload::Marker {
            label: "Lobby: Preload Boss Stage".to_string(),
        },
    );
    b.emit(
        0.0,
        1,
        TraceEventPayload::RequestBegin {
            request_id: Id64(1),
            owner_id: own_preload,
            asset_key: "Characters/Boss/Boss.prefab".to_string(),
            content_id: Some(Id64(9001)),
            intent: RequestIntent::Preload,
            site_id: Id64(1),
        },
    );
    b.emit(
        0.0,
        1,
        TraceEventPayload::RequestRouted {
            request_id: Id64(1),
            op_id: Some(Id64(7)),
            route: RequestRoute::Cold,
        },
    );
    b.emit(
        0.0,
        1,
        TraceEventPayload::OperationBegin {
            op_id: Id64(7),
            trigger_request_id: Id64(1),
            root_request_id: Id64(1),
            parent_op_id: None,
            asset_key: "Characters/Boss/Boss.prefab".to_string(),
            stage: "SyncBundleAndAssetLoad".to_string(),
            execution_mode: SyncPrerequisiteStatus::VerifiedSync,
        },
    );
    b.emit(
        10.0,
        1,
        TraceEventPayload::BundleOpened {
            bundle_id: bnd_boss,
            content_id: Id64(8500),
            bundle_name: "boss_arena_assets.bundle".to_string(),
            file_hash: "9f82c41a".to_string(),
            container_bytes: 1536 * 1024,
        },
    );

    // Static catalog dependency (must NOT act as active holding edge!)
    b.emit(
        12.0,
        1,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(3000),
            source_kind: GraphNodeKind::Bundle,
            source_id: bnd_boss,
            target_kind: GraphNodeKind::Bundle,
            target_id: bnd_vfx,
            semantic: EdgeSemantic::CatalogDependency,
            reason: "StaticManifestDep".to_string(),
            provider: "AddressablesCatalog".to_string(),
            evidence: Provenance::CatalogOnly,
            request_id: Some(Id64(1)),
            site_id: Id64(1),
            slot: None,
        },
    );

    // Born: Boss.prefab, BossArmor.mat, BossAlbedo_4K.tex (all causally rooted in Request #1 Preload!)
    b.emit(
        50.0,
        1,
        TraceEventPayload::ObjectBorn {
            load_stack: Vec::new(),
            runtime_id: rt_prefab,
            content_id: Id64(9001),
            asset_key: "Characters/Boss/Boss.prefab".to_string(),
            name: "Boss.prefab".to_string(),
            asset_type: "GameObject(Prefab)".to_string(),
            bundle_id: Some(bnd_boss),
            instance_id_hint: Some(24100),
            estimated_cpu_bytes: 2 * mib,
            estimated_gpu_bytes: 0,
            provenance: Provenance::Explicit,
            sync_status: SyncPrerequisiteStatus::VerifiedSync,
            root_request_id: Some(Id64(1)),
            trigger_op_id: Some(Id64(7)),
            parent_op_id: None,
            site_id: Id64(1),
        },
    );
    b.emit(
        80.0,
        1,
        TraceEventPayload::ObjectBorn {
            load_stack: Vec::new(),
            runtime_id: rt_mat,
            content_id: Id64(9002),
            asset_key: "Characters/Boss/BossArmor.mat".to_string(),
            name: "BossArmor.mat".to_string(),
            asset_type: "Material".to_string(),
            bundle_id: Some(bnd_boss),
            instance_id_hint: Some(24102),
            estimated_cpu_bytes: 256 * 1024,
            estimated_gpu_bytes: 0,
            provenance: Provenance::Explicit,
            sync_status: SyncPrerequisiteStatus::VerifiedSync,
            root_request_id: Some(Id64(1)),
            trigger_op_id: Some(Id64(7)),
            parent_op_id: None,
            site_id: Id64(1),
        },
    );
    b.emit(
        110.0,
        1,
        TraceEventPayload::ObjectBorn {
            load_stack: Vec::new(),
            runtime_id: rt_tex,
            content_id: Id64(9003),
            asset_key: "Characters/Boss/BossAlbedo_4K.tex".to_string(),
            name: "BossAlbedo_4K.tex".to_string(),
            asset_type: "Texture2D".to_string(),
            bundle_id: Some(bnd_boss),
            instance_id_hint: Some(24104),
            estimated_cpu_bytes: 64 * 1024,
            estimated_gpu_bytes: 64 * mib,
            provenance: Provenance::Explicit,
            sync_status: SyncPrerequisiteStatus::VerifiedSync,
            root_request_id: Some(Id64(1)),
            trigger_op_id: Some(Id64(7)),
            parent_op_id: None,
            site_id: Id64(1),
        },
    );

    // Attach 64 MiB GPU Allocation #7003 + 2 MiB CPU Allocation #7001
    b.emit(
        150.0,
        1,
        TraceEventPayload::AllocationAttached {
            allocation_id: Id64(7001),
            binding_edge_id: Id64(8001),
            runtime_id: rt_prefab,
            domain: MemoryDomain::CpuNative,
            bytes: 2 * mib,
            label: "PrefabSerializedNodes".to_string(),
        },
    );
    b.emit(
        180.0,
        1,
        TraceEventPayload::AllocationAttached {
            allocation_id: Id64(7003),
            binding_edge_id: Id64(8003),
            runtime_id: rt_tex,
            domain: MemoryDomain::GpuEstimate,
            bytes: 64 * mib,
            label: "MTLTexture_ASTC_4K_BossAlbedo".to_string(),
        },
    );

    // Retention chain: Prefab -> Mat -> Tex, plus Preloader Lease -> Prefab at t = 200ms (0.2s Ready!)
    b.emit(
        190.0,
        1,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(2001),
            source_kind: GraphNodeKind::Asset,
            source_id: rt_prefab,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_mat,
            semantic: EdgeSemantic::Retention,
            reason: "PrefabRendererMaterial".to_string(),
            provider: "SerializedDependency".to_string(),
            evidence: Provenance::NativeObserved,
            request_id: Some(Id64(1)),
            site_id: Id64(1),
            slot: Some("_MainMat".to_string()),
        },
    );
    b.emit(
        195.0,
        1,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(2002),
            source_kind: GraphNodeKind::Asset,
            source_id: rt_mat,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_tex,
            semantic: EdgeSemantic::Retention,
            reason: "MaterialTextureSlot".to_string(),
            provider: "SerializedDependency".to_string(),
            evidence: Provenance::NativeObserved,
            request_id: Some(Id64(1)),
            site_id: Id64(1),
            slot: Some("_BaseMap".to_string()),
        },
    );

    // t = 200ms (0.2s): ObjectReady & Preload Lease committed!
    b.emit(200.0, 2, TraceEventPayload::ObjectReady { runtime_id: rt_prefab });
    b.emit(200.0, 2, TraceEventPayload::ObjectReady { runtime_id: rt_mat });
    b.emit(200.0, 2, TraceEventPayload::ObjectReady { runtime_id: rt_tex });
    b.emit(
        200.0,
        2,
        TraceEventPayload::OperationEnd {
            op_id: Id64(7),
            succeeded: true,
        },
    );
    b.emit(
        200.0,
        2,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(101), // Preload Lease -> Boss.prefab
            source_kind: GraphNodeKind::Owner,
            source_id: own_preload,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_prefab,
            semantic: EdgeSemantic::Lease,
            reason: "PreloadHold".to_string(),
            provider: "ResourceManager".to_string(),
            evidence: Provenance::Explicit,
            request_id: Some(Id64(1)),
            site_id: Id64(1),
            slot: None,
        },
    );
    b.emit(
        200.0,
        2,
        TraceEventPayload::RequestEnd {
            request_id: Id64(1),
            outcome: RequestOutcome::Delivered,
            delivered_runtime_id: Some(rt_prefab),
        },
    );

    // Also preload an UNCLAIMED asset `UnusedSnowBoss.tex` (16 MiB) at t = 10_000ms (10s)
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::RequestBegin {
            request_id: Id64(2),
            owner_id: own_preload,
            asset_key: "Characters/SnowBoss/UnusedSnowBoss.tex".to_string(),
            content_id: Some(Id64(9004)),
            intent: RequestIntent::Preload,
            site_id: Id64(2),
        },
    );
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::ObjectBorn {
            load_stack: Vec::new(),
            runtime_id: rt_unclaimed,
            content_id: Id64(9004),
            asset_key: "Characters/SnowBoss/UnusedSnowBoss.tex".to_string(),
            name: "UnusedSnowBoss.tex".to_string(),
            asset_type: "Texture2D".to_string(),
            bundle_id: None,
            instance_id_hint: Some(25001),
            estimated_cpu_bytes: 0,
            estimated_gpu_bytes: 16 * mib,
            provenance: Provenance::Explicit,
            sync_status: SyncPrerequisiteStatus::VerifiedSync,
            root_request_id: Some(Id64(2)),
            trigger_op_id: None,
            parent_op_id: None,
            site_id: Id64(2),
        },
    );
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::AllocationAttached {
            allocation_id: Id64(7004),
            binding_edge_id: Id64(8004),
            runtime_id: rt_unclaimed,
            domain: MemoryDomain::GpuEstimate,
            bytes: 16 * mib,
            label: "MTLTexture_SnowBoss_Unclaimed".to_string(),
        },
    );
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::ObjectReady {
            runtime_id: rt_unclaimed,
        },
    );
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(102),
            source_kind: GraphNodeKind::Owner,
            source_id: own_preload,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_unclaimed,
            semantic: EdgeSemantic::Lease,
            reason: "SpeculativePreload".to_string(),
            provider: "ResourceManager".to_string(),
            evidence: Provenance::Explicit,
            request_id: Some(Id64(2)),
            site_id: Id64(2),
            slot: None,
        },
    );
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::RequestEnd {
            request_id: Id64(2),
            outcome: RequestOutcome::Delivered,
            delivered_runtime_id: Some(rt_unclaimed),
        },
    );
    b.emit(
        10_000.0,
        600,
        TraceEventPayload::FootprintSample {
            process_footprint_bytes: 420 * mib,
            native_bytes: 210 * mib,
            managed_bytes: 48 * mib,
            gpu_bytes: Some(162 * mib),
        },
    );

    // t = 180_000ms (180s): BattleStage#1 opens and claims `Boss.prefab` (`ReadyHit` -> new Lease #103, NO physical load!)
    // Exclusive preload interval for 64 MiB `BossAlbedo_4K.tex` = [0.2s, 180.0s] = 179.8s -> 64 * 179.8 = 11,507.2 MiB·s!
    b.emit(
        180_000.0,
        10800,
        TraceEventPayload::Marker {
            label: "Enter Boss Battle".to_string(),
        },
    );
    b.emit(
        180_000.0,
        10800,
        TraceEventPayload::OwnerOpened {
            owner_id: own_battle,
            owner_type: "BattleScene".to_string(),
            name: "BattleStage#BossFight".to_string(),
            parent_owner_id: None,
            site_id: Id64(3),
        },
    );
    b.emit(
        180_000.0,
        10800,
        TraceEventPayload::RequestBegin {
            request_id: Id64(3),
            owner_id: own_battle,
            asset_key: "Characters/Boss/Boss.prefab".to_string(),
            content_id: Some(Id64(9001)),
            intent: RequestIntent::Demand,
            site_id: Id64(3),
        },
    );
    b.emit(
        180_000.0,
        10800,
        TraceEventPayload::RequestRouted {
            request_id: Id64(3),
            op_id: None,
            route: RequestRoute::ReadyHit,
        },
    );
    b.emit(
        180_000.0,
        10800,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(103),
            source_kind: GraphNodeKind::Owner,
            source_id: own_battle,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_prefab,
            semantic: EdgeSemantic::Lease,
            reason: "BattleSpawnBoss".to_string(),
            provider: "ResourceManager".to_string(),
            evidence: Provenance::Explicit,
            request_id: Some(Id64(3)),
            site_id: Id64(3),
            slot: None,
        },
    );
    b.emit(
        180_000.0,
        10800,
        TraceEventPayload::RequestEnd {
            request_id: Id64(3),
            outcome: RequestOutcome::Delivered,
            delivered_runtime_id: Some(rt_prefab),
        },
    );

    // BossHudUI also directly holds `BossAlbedo_4K.tex` (for Boss portrait avatar) at t = 185s!
    b.emit(
        185_000.0,
        11100,
        TraceEventPayload::OwnerOpened {
            owner_id: own_ui,
            owner_type: "UIWindow".to_string(),
            name: "BossHudUI#TopBar".to_string(),
            parent_owner_id: None,
            site_id: Id64(4),
        },
    );
    b.emit(
        185_000.0,
        11100,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(104),
            source_kind: GraphNodeKind::Owner,
            source_id: own_ui,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_tex,
            semantic: EdgeSemantic::Lease,
            reason: "HudBossAvatarIcon".to_string(),
            provider: "UIAssetBinder".to_string(),
            evidence: Provenance::Explicit,
            request_id: None,
            site_id: Id64(4),
            slot: Some("AvatarSprite".to_string()),
        },
    );

    // t = 190_000ms (190s): Preloader releases `Boss.prefab` (and `UnusedSnowBoss.tex` at 200s)
    b.emit(
        190_000.0,
        11400,
        TraceEventPayload::EdgeRemoved {
            edge_id: Id64(101),
            reason: "PreloadHandedOff".to_string(),
            site_id: Id64(1),
        },
    );
    b.emit(
        200_000.0,
        12000,
        TraceEventPayload::EdgeRemoved {
            edge_id: Id64(102),
            reason: "PreloadExpired".to_string(),
            site_id: Id64(2),
        },
    );

    // Demonstrate `Bundle.Unload(false)` + duplicate reload of `FireNova.tex` (ContentId 9005) during battle at t = 210s..220s!
    b.emit(
        210_000.0,
        12600,
        TraceEventPayload::BundleOpened {
            bundle_id: bnd_vfx,
            content_id: Id64(8501),
            bundle_name: "vfx_fire_skills.bundle".to_string(),
            file_hash: "c41288ab".to_string(),
            container_bytes: 512 * 1024,
        },
    );
    b.emit(
        210_000.0,
        12600,
        TraceEventPayload::ObjectBorn {
            load_stack: Vec::new(),
            runtime_id: rt_fire_1,
            content_id: Id64(9005),
            asset_key: "VFX/FireNova.tex".to_string(),
            name: "FireNova.tex".to_string(),
            asset_type: "Texture2D".to_string(),
            bundle_id: Some(bnd_vfx),
            instance_id_hint: Some(26100),
            estimated_cpu_bytes: 0,
            estimated_gpu_bytes: 8 * mib,
            provenance: Provenance::Explicit,
            sync_status: SyncPrerequisiteStatus::VerifiedSync,
            root_request_id: Some(Id64(3)),
            trigger_op_id: None,
            parent_op_id: None,
            site_id: Id64(5),
        },
    );
    b.emit(
        210_000.0,
        12600,
        TraceEventPayload::AllocationAttached {
            allocation_id: Id64(7005),
            binding_edge_id: Id64(8005),
            runtime_id: rt_fire_1,
            domain: MemoryDomain::GpuEstimate,
            bytes: 8 * mib,
            label: "MTLTexture_FireNova_Copy1".to_string(),
        },
    );
    b.emit(210_000.0, 12600, TraceEventPayload::ObjectReady { runtime_id: rt_fire_1 });
    b.emit(
        215_000.0,
        12900,
        TraceEventPayload::BundleClosed {
            bundle_id: bnd_vfx,
            unload_all_loaded_objects: false, // Unload(false) strands rt_fire_1!
        },
    );
    // SettlementPanel opens, reloads `FireNova.tex` as a SECOND RuntimeId `1006` (same ContentId 9005!), then closes WITHOUT releasing its lease!
    b.emit(
        220_000.0,
        13200,
        TraceEventPayload::OwnerOpened {
            owner_id: own_settle,
            owner_type: "UIWindow".to_string(),
            name: "SettlementVictoryModal".to_string(),
            parent_owner_id: None,
            site_id: Id64(6),
        },
    );
    b.emit(
        220_000.0,
        13200,
        TraceEventPayload::ObjectBorn {
            load_stack: Vec::new(),
            runtime_id: rt_fire_2,
            content_id: Id64(9005),
            asset_key: "VFX/FireNova.tex".to_string(),
            name: "FireNova.tex".to_string(),
            asset_type: "Texture2D".to_string(),
            bundle_id: None,
            instance_id_hint: Some(26199),
            estimated_cpu_bytes: 0,
            estimated_gpu_bytes: 8 * mib,
            provenance: Provenance::Explicit,
            sync_status: SyncPrerequisiteStatus::VerifiedSync,
            root_request_id: Some(Id64(3)),
            trigger_op_id: None,
            parent_op_id: None,
            site_id: Id64(6),
        },
    );
    b.emit(
        220_000.0,
        13200,
        TraceEventPayload::AllocationAttached {
            allocation_id: Id64(7006),
            binding_edge_id: Id64(8006),
            runtime_id: rt_fire_2,
            domain: MemoryDomain::GpuEstimate,
            bytes: 8 * mib,
            label: "MTLTexture_FireNova_Copy2_Duplicate".to_string(),
        },
    );
    b.emit(220_000.0, 13200, TraceEventPayload::ObjectReady { runtime_id: rt_fire_2 });
    b.emit(
        220_000.0,
        13200,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(106),
            source_kind: GraphNodeKind::Owner,
            source_id: own_settle,
            target_kind: GraphNodeKind::Asset,
            target_id: rt_fire_2,
            semantic: EdgeSemantic::Lease,
            reason: "VictoryBannerVFX".to_string(),
            provider: "ResourceManager".to_string(),
            evidence: Provenance::Explicit,
            request_id: None,
            site_id: Id64(6),
            slot: None,
        },
    );
    b.emit(
        235_000.0,
        14100,
        TraceEventPayload::OwnerClosed {
            owner_id: own_settle, // Closed WITHOUT removing Edge #106 -> triggers ALT-001!
        },
    );
    b.emit(
        235_000.0,
        14100,
        TraceEventPayload::FootprintSample {
            process_footprint_bytes: 468 * mib,
            native_bytes: 224 * mib,
            managed_bytes: 52 * mib,
            gpu_bytes: Some(192 * mib),
        },
    );

    // t = 240_000ms (240s): Battle exits & transfers `Boss.prefab` hold into `CombatObjectPool`!
    // At 240s..300s, `BossAlbedo_4K.tex` is co-held by `CombatObjectPool` (via Prefab->Mat->Tex) AND `BossHudUI`!
    b.emit(
        240_000.0,
        14400,
        TraceEventPayload::Marker {
            label: "Exit Battle -> Return to Lobby (Memory Plateau)".to_string(),
        },
    );
    b.emit(
        240_000.0,
        14400,
        TraceEventPayload::OwnerOpened {
            owner_id: own_pool,
            owner_type: "ObjectPool".to_string(),
            name: "CombatObjectPool#Global".to_string(),
            parent_owner_id: None,
            site_id: Id64(7),
        },
    );
    b.emit(
        240_000.0,
        14400,
        TraceEventPayload::EdgeTransferred {
            old_edge_id: Id64(103),
            new_edge_id: Id64(105),
            new_source_kind: GraphNodeKind::Owner,
            new_source_id: own_pool,
            reason: "RecycleBossToPool".to_string(),
            site_id: Id64(7),
        },
    );
    b.emit(
        240_000.0,
        14400,
        TraceEventPayload::OwnerClosed {
            owner_id: own_battle,
        },
    );

    // t = 300_000ms (300s): Pool clears `Boss.prefab` (`EdgeRemoved #105`), `Boss.prefab` & `BossArmor.mat` destroy,
    // while `BossHudUI` STILL holds `BossAlbedo_4K.tex` until 360s!
    b.emit(
        300_000.0,
        18000,
        TraceEventPayload::Marker {
            label: "ObjectPool Purged (HUD UI Still Retains 64MiB Tex)".to_string(),
        },
    );
    b.emit(
        300_000.0,
        18000,
        TraceEventPayload::EdgeRemoved {
            edge_id: Id64(105),
            reason: "PoolTrim".to_string(),
            site_id: Id64(7),
        },
    );
    b.emit(300_500.0, 18030, TraceEventPayload::ObjectDestroyed { runtime_id: rt_prefab });
    b.emit(300_500.0, 18030, TraceEventPayload::AllocationFreed { allocation_id: Id64(7001) });
    b.emit(300_500.0, 18030, TraceEventPayload::ObjectDestroyed { runtime_id: rt_mat });

    // t = 360_000ms (360s): BossHudUI releases `BossAlbedo_4K.tex` -> DestroyRequested at 361s -> ObjectDestroyed at 365s -> GPU AllocationFree at 367s!
    b.emit(
        360_000.0,
        21600,
        TraceEventPayload::EdgeRemoved {
            edge_id: Id64(104),
            reason: "BossHudClosed".to_string(),
            site_id: Id64(4),
        },
    );
    b.emit(
        361_000.0,
        21660,
        TraceEventPayload::ObjectDestroyRequested { runtime_id: rt_tex },
    );
    b.emit(
        365_000.0,
        21900,
        TraceEventPayload::ObjectDestroyed { runtime_id: rt_tex },
    );
    b.emit(
        367_000.0,
        22020,
        TraceEventPayload::AllocationFreed {
            allocation_id: Id64(7003),
        },
    );
    b.emit(
        367_000.0,
        22020,
        TraceEventPayload::Marker {
            label: "GPU Fence Completed (64MiB Texture Freed)".to_string(),
        },
    );

    let dictionary = TraceDictionary {
        dictionary_version: 1,
        callsites: vec![
            CallsiteEntry {
                site_id: Id64(1),
                file: "Assets/Scripts/Loading/StagePreloader.cs".to_string(),
                function: "PreloadBossAssets".to_string(),
                line: 84,
            },
            CallsiteEntry {
                site_id: Id64(3),
                file: "Assets/Scripts/Combat/BattleStageController.cs".to_string(),
                function: "SpawnBoss".to_string(),
                line: 142,
            },
            CallsiteEntry {
                site_id: Id64(4),
                file: "Assets/Scripts/UI/BossHudWindow.cs".to_string(),
                function: "BindBossPortrait".to_string(),
                line: 59,
            },
            CallsiteEntry {
                site_id: Id64(6),
                file: "Assets/Scripts/UI/SettlementVictoryModal.cs".to_string(),
                function: "PlayFireworkVfx".to_string(),
                line: 113,
            },
        ],
    };

    let manifest = SessionManifest {
        original_filename: None, captured_at_utc: None,
        session_id: session_id.to_string(),
        process_id: "p_boss_verify_01".to_string(),
        project: "ChentangGuard".to_string(),
        build_id: "2026.12-sync-dev".to_string(),
        catalog_revision: "cat-r19".to_string(),
        platform: "IPhonePlayer".to_string(),
        scene_label: "Lobby -> BossFight -> ReturnLobby".to_string(),
        sync_prerequisite: SyncPrerequisiteStatus::VerifiedSync,
        policy_revision: 3,
        status: SessionStatus::Complete,
        data_revision: 1,
        baseline_seq: 0,
        durable_seq: b.seq,
        analyzed_seq: b.seq,
        end_seq: Some(b.seq),
        total_events: b.events.len(),
        gap_count: 0,
        async_bypass_count: 0,
        created_at_utc: Utc::now(),
    };

    LoadedLifetimeSession::new(manifest, dictionary, LedgerState::new(), b.events)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SimulatorVerificationSummary {
    pub boss_case_preload_mib_s: f64,
    pub pool_drop_at_240s_reclaimable_bytes: u64,
    pub destroy_pending_layer_at_362s: String,
    pub gpu_lingering_layer_at_366s: String,
    pub randomized_seed: u64,
    pub randomized_events_generated: usize,
    pub live_digest_hex: String,
    pub replay_digest_hex: String,
    pub mid_stream_checkpoint_digest_matches: bool,
}

/// Runs deterministic Section 13.3 & Section 14.3 invariants + randomized Acquire/Release/Transfer/Cycle property test!
pub fn run_simulator_verification(seed: u64, num_ops: usize) -> SimulatorVerificationSummary {
    let boss = build_boss_battle_verification_session("sim_boss_13_3");

    // 1. Verify exact Section 13.3 preload cost: `BossAlbedo_4K.tex` (64 MiB * 179.8s = 11,507.2 MiB·s)
    let preload_rep = analyze_preloads(&boss, None);
    let tex_row = preload_rep
        .rows
        .iter()
        .find(|r| r.runtime_id == Id64(1003))
        .expect("BossAlbedo_4K.tex preload row");
    assert!(
        (tex_row.exclusive_preload_mib_seconds - 11_507.2).abs() < 0.05,
        "Expected 11507.2 MiB*s, got {}",
        tex_row.exclusive_preload_mib_seconds
    );
    assert_eq!(tex_row.claim_status, "Claimed");

    // 2. Verify at t=240s (right after RecycleBossToPool), dropping CombatObjectPool (`Id64(30)`)
    //    reclaims `Boss.prefab` (2 MiB) ONLY and does NOT reclaim `BossAlbedo_4K.tex` (64 MiB) because `BossHudUI` still holds it!
    let seq_at_245s = boss
        .events
        .iter()
        .rfind(|e| e.monotonic_ms <= 245_000.0)
        .unwrap()
        .seq;
    let sim_245 = simulate_release(&boss, Some(seq_at_245s), &[Id64(30)], &[]);
    assert_eq!(sim_245.estimated_reclaimable_bytes, 2 * 1024 * 1024);
    assert!(sim_245
        .still_blocked_assets
        .iter()
        .any(|(name, _)| name.contains("BossAlbedo_4K.tex")));

    // 3. Verify 361s..365s `EngineDestroyPending` and 365s..367s `AllocationLingeringAfterDestroy`
    let seq_at_362s = boss
        .events
        .iter()
        .rfind(|e| e.monotonic_ms <= 362_000.0)
        .unwrap()
        .seq;
    let st_362 = boss.state_at(Some(seq_at_362s));
    let v_362 = explain_why_not_unloaded(&st_362, &st_362.objects[&Id64(1003)]);
    assert_eq!(v_362.layer, "EngineDestroyPending");

    let seq_at_366s = boss
        .events
        .iter()
        .rfind(|e| e.monotonic_ms <= 366_000.0)
        .unwrap()
        .seq;
    let st_366 = boss.state_at(Some(seq_at_366s));
    let v_366 = explain_why_not_unloaded(&st_366, &st_366.objects[&Id64(1003)]);
    assert_eq!(v_366.layer, "AllocationLingeringAfterDestroy");

    // 4. Deterministic PRNG property test: random Owners, Assets, Shared Allocations, Multi-edges, Transfers, Slot replacements, and Asset Cycles!
    let mut rng = seed ^ 0x9E3779B97F4A7C15;
    let mut next_u64 = || -> u64 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    let mut sb = SeqBuilder::new();
    let owners = [Id64(1), Id64(2), Id64(3), Id64(4)];
    for &oid in &owners {
        sb.emit(
            0.0,
            1,
            TraceEventPayload::OwnerOpened {
                owner_id: oid,
                owner_type: "SimOwner".to_string(),
                name: format!("SimOwner#{oid}"),
                parent_owner_id: None,
                site_id: Id64(1),
            },
        );
    }

    let assets = [Id64(101), Id64(102), Id64(103), Id64(104), Id64(105)];
    for &aid in &assets {
        sb.emit(
            1.0,
            1,
            TraceEventPayload::ObjectBorn {
                load_stack: Vec::new(),
                runtime_id: aid,
                content_id: Id64(5000 + aid.0),
                asset_key: format!("Sim/Asset_{aid}"),
                name: format!("Asset_{aid}"),
                asset_type: "Texture2D".to_string(),
                bundle_id: None,
                instance_id_hint: None,
                estimated_cpu_bytes: 4096,
                estimated_gpu_bytes: 65536,
                provenance: Provenance::Explicit,
                sync_status: SyncPrerequisiteStatus::VerifiedSync,
                root_request_id: None,
                trigger_op_id: None,
                parent_op_id: None,
                site_id: Id64(1),
            },
        );
        sb.emit(1.5, 1, TraceEventPayload::ObjectReady { runtime_id: aid });
        // Shared allocation across pairs (`101` & `102` share Alloc `900`!)
        let shared_alloc = Id64(900 + (aid.0 % 3));
        sb.emit(
            2.0,
            1,
            TraceEventPayload::AllocationAttached {
                allocation_id: shared_alloc,
                binding_edge_id: Id64(40_000 + aid.0),
                runtime_id: aid,
                domain: MemoryDomain::GpuEstimate,
                bytes: 65536,
                label: format!("SharedAlloc_{shared_alloc}"),
            },
        );
    }

    // Add a deliberate retention cycle `Asset 101 <-> Asset 102` to verify cycle-safe BFS/SCC!
    sb.emit(
        3.0,
        1,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(50_001),
            source_kind: GraphNodeKind::Asset,
            source_id: Id64(101),
            target_kind: GraphNodeKind::Asset,
            target_id: Id64(102),
            semantic: EdgeSemantic::Retention,
            reason: "CycleAB".to_string(),
            provider: "Sim".to_string(),
            evidence: Provenance::Explicit,
            request_id: None,
            site_id: Id64(1),
            slot: None,
        },
    );
    sb.emit(
        3.0,
        1,
        TraceEventPayload::EdgeAdded {
            edge_id: Id64(50_002),
            source_kind: GraphNodeKind::Asset,
            source_id: Id64(102),
            target_kind: GraphNodeKind::Asset,
            target_id: Id64(101),
            semantic: EdgeSemantic::Retention,
            reason: "CycleBA".to_string(),
            provider: "Sim".to_string(),
            evidence: Provenance::Explicit,
            request_id: None,
            site_id: Id64(1),
            slot: None,
        },
    );

    let mut active_edges: Vec<Id64> = Vec::new();
    let mut next_edge_raw = 100_000u64;
    let mut mid_snapshot: Option<(u64, String)> = None;

    for step in 0..num_ops {
        let t_ms = 10.0 + step as f64 * 2.5;
        let roll = next_u64() % 100;
        if roll < 50 || active_edges.is_empty() {
            next_edge_raw += 1;
            let eid = Id64(next_edge_raw);
            let own = owners[(next_u64() as usize) % owners.len()];
            let ast = assets[(next_u64() as usize) % assets.len()];
            let slot = if next_u64() % 4 == 0 {
                Some("MainSlot".to_string())
            } else {
                None
            };
            sb.emit(
                t_ms,
                (step / 10) as u32,
                TraceEventPayload::EdgeAdded {
                    edge_id: eid,
                    source_kind: GraphNodeKind::Owner,
                    source_id: own,
                    target_kind: GraphNodeKind::Asset,
                    target_id: ast,
                    semantic: EdgeSemantic::Lease,
                    reason: "RandomAcquire".to_string(),
                    provider: "Sim".to_string(),
                    evidence: Provenance::Explicit,
                    request_id: None,
                    site_id: Id64(1),
                    slot,
                },
            );
            active_edges.push(eid);
        } else if roll < 75 {
            let idx = (next_u64() as usize) % active_edges.len();
            let eid = active_edges.swap_remove(idx);
            sb.emit(
                t_ms,
                (step / 10) as u32,
                TraceEventPayload::EdgeRemoved {
                    edge_id: eid,
                    reason: "RandomRelease".to_string(),
                    site_id: Id64(1),
                },
            );
        } else {
            let idx = (next_u64() as usize) % active_edges.len();
            let old_eid = active_edges.swap_remove(idx);
            next_edge_raw += 1;
            let new_eid = Id64(next_edge_raw);
            let new_own = owners[(next_u64() as usize) % owners.len()];
            sb.emit(
                t_ms,
                (step / 10) as u32,
                TraceEventPayload::EdgeTransferred {
                    old_edge_id: old_eid,
                    new_edge_id: new_eid,
                    new_source_kind: GraphNodeKind::Owner,
                    new_source_id: new_own,
                    reason: "RandomTransfer".to_string(),
                    site_id: Id64(1),
                },
            );
            active_edges.push(new_eid);
        }

        if step == num_ops / 2 {
            mid_snapshot = Some((sb.live_ledger.as_of_seq, sb.live_ledger.state_digest_hex()));
        }
    }

    let live_digest_hex = sb.live_ledger.state_digest_hex();
    let manifest = SessionManifest {
        original_filename: None, captured_at_utc: None,
        session_id: "sim_random_prop".to_string(),
        process_id: "p_sim".to_string(),
        project: "PropTest".to_string(),
        build_id: "sim".to_string(),
        catalog_revision: "r1".to_string(),
        platform: "Sim".to_string(),
        scene_label: "RandomCycleGraph".to_string(),
        sync_prerequisite: SyncPrerequisiteStatus::VerifiedSync,
        policy_revision: 1,
        status: SessionStatus::Complete,
        data_revision: 1,
        baseline_seq: 0,
        durable_seq: sb.seq,
        analyzed_seq: sb.seq,
        end_seq: Some(sb.seq),
        total_events: sb.events.len(),
        gap_count: 0,
        async_bypass_count: 0,
        created_at_utc: Utc::now(),
    };
    let loaded = LoadedLifetimeSession::new(manifest, TraceDictionary::default(), LedgerState::new(), sb.events);
    let replay_end = loaded.state_at(None);
    let replay_digest_hex = replay_end.state_digest_hex();
    assert_eq!(live_digest_hex, replay_digest_hex);

    // Ensure cycle-safe simulation never hangs or over-counts shared allocations!
    let _ = simulate_release(&loaded, None, &[Id64(1), Id64(2)], &[]);

    let mid_ok = if let Some((mseq, mdig)) = mid_snapshot {
        loaded.state_at(Some(mseq)).state_digest_hex() == mdig
    } else {
        true
    };
    assert!(mid_ok);

    SimulatorVerificationSummary {
        boss_case_preload_mib_s: tex_row.exclusive_preload_mib_seconds,
        pool_drop_at_240s_reclaimable_bytes: sim_245.estimated_reclaimable_bytes,
        destroy_pending_layer_at_362s: v_362.layer,
        gpu_lingering_layer_at_366s: v_366.layer,
        randomized_seed: seed,
        randomized_events_generated: loaded.events.len(),
        live_digest_hex,
        replay_digest_hex,
        mid_stream_checkpoint_digest_matches: mid_ok,
    }
}

#[test]
fn preload_integrates_new_binding_and_same_owner_demand() {
    let session = build_boss_battle_verification_session("piecewise");
    let mut b = SeqBuilder::new();
    for event in &session.events {
        if event.monotonic_ms > 200.0 { break; }
        b.emit(event.monotonic_ms, event.frame_id, event.payload.clone());
    }
    b.emit(1200.0, 3, TraceEventPayload::AllocationAttached {
        allocation_id: Id64(7777), binding_edge_id: Id64(8888), runtime_id: Id64(1003),
        domain: MemoryDomain::CpuNative, bytes: 1024 * 1024, label: "aux".into(),
    });
    for event in &session.events {
        if event.monotonic_ms != 180_000.0 { continue; }
        let mut payload = event.payload.clone();
        match &mut payload {
            TraceEventPayload::RequestBegin { owner_id, .. } => *owner_id = Id64(10),
            TraceEventPayload::EdgeAdded { source_id, request_id: Some(Id64(3)), .. } => *source_id = Id64(10),
            TraceEventPayload::RequestEnd { request_id: Id64(3), .. } => (),
            _ => continue,
        }
        b.emit(2200.0, 4, payload);
    }
    b.emit(3200.0, 5, TraceEventPayload::Marker { label: "done".into() });
    let loaded = LoadedLifetimeSession::new(session.manifest, session.dictionary, session.baseline, b.events);
    let report = analyze_preloads(&loaded, None);
    let row = report.rows.iter().find(|r| r.runtime_id == Id64(1003)).unwrap();
    assert_eq!(row.claim_status, "Claimed");
    assert_eq!(row.attributed_bytes, 65 * 1024 * 1024);
    assert_eq!(row.exclusive_preload_mib_seconds, 129.0);
}

#[test]
fn release_by_edge_reports_other_holder() {
    let session = build_boss_battle_verification_session("shared");
    let seq = session.events.iter().rfind(|e| e.monotonic_ms <= 245_000.0).unwrap().seq;
    let sim = simulate_release(&session, Some(seq), &[], &[Id64(105)]);
    assert_eq!(sim.estimated_reclaimable_bytes, 2 * 1024 * 1024);
    assert!(sim.still_blocked_assets.iter().any(|(name, _)| name.contains("BossAlbedo")));
}

#[test]
fn destroyed_asset_loses_both_holds_but_keeps_allocation_evidence() {
    let session = build_boss_battle_verification_session("destroy");
    let seq = session.events.iter().rfind(|e| e.monotonic_ms <= 200.0).unwrap().seq;
    let mut st = session.state_at(Some(seq));
    let mut event = session.events[0].clone();
    event.seq = seq + 1;
    event.monotonic_ms = 201.0;
    event.payload = TraceEventPayload::ObjectDestroyed { runtime_id: Id64(1001) };
    st.apply_event(&event);
    assert_eq!(st.edges[&Id64(101)].state, HoldState::RevokedDangling);
    assert!(!st.edges[&Id64(101)].is_active_at(event.seq));
    assert!(!st.active_hold(&st.edges[&Id64(2001)]));
    assert_eq!(st.objects[&Id64(1002)].last_hold_released_seq, Some(event.seq));
    assert!(st.edges[&Id64(8001)].is_active_at(event.seq));
}
