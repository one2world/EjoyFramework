pub mod analytics;
pub mod ledger;
pub mod model;
pub mod simulator;
pub mod store;

pub use analytics::{
    analyze_preloads, compare_lifetime_sessions, explain_why_not_unloaded, export_diagnostics_csv,
    query_asset_detail, query_assets, query_bundles, query_overview, query_owners, run_diagnostics,
    simulate_release, AssetDetailReport, AssetExplorerRow, BundleExplorerRow,
    LifetimeDiagnosticItem, LifetimeOverviewReport, LifetimeSessionCompareReport, OwnerExplorerRow,
    PreloadAuditReport, ReleaseSimulationReport, WhyNotUnloadedVerdict,
};
pub use ledger::{LedgerState, LoadedLifetimeSession};
pub use model::*;
pub use simulator::{
    build_boss_battle_verification_session, run_simulator_verification,
    SimulatorVerificationSummary,
};
pub use store::{ConnectedLifetimeAgent, LifetimeTraceStore, PortableLifetimeArchive};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id64_lossless_string_serialization_above_js_53_bit_limit() {
        let big = Id64(u64::MAX - 42);
        let json_str = serde_json::to_string(&big).unwrap();
        assert_eq!(json_str, format!("\"{}\"", u64::MAX - 42));
        let roundtrip: Id64 = serde_json::from_str(&json_str).unwrap();
        assert_eq!(roundtrip, big);
        let from_int: Id64 = serde_json::from_str("1024").unwrap();
        assert_eq!(from_int, Id64(1024));
    }

    #[test]
    fn boss_battle_case_and_randomized_cycle_property_simulator() {
        let summary = run_simulator_verification(20261206, 650);
        assert!((summary.boss_case_preload_mib_s - 11_507.2).abs() < 0.05);
        assert_eq!(summary.pool_drop_at_240s_reclaimable_bytes, 2 * 1024 * 1024);
        assert_eq!(summary.destroy_pending_layer_at_362s, "EngineDestroyPending");
        assert_eq!(
            summary.gpu_lingering_layer_at_366s,
            "AllocationLingeringAfterDestroy"
        );
        assert_eq!(summary.live_digest_hex, summary.replay_digest_hex);
        assert!(summary.mid_stream_checkpoint_digest_matches);
    }

    #[test]
    fn durable_chunk_store_idempotency_conflict_detection_and_portable_archive() {
        let tmp = std::env::temp_dir().join(format!("uprof_alt_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut store = LifetimeTraceStore::open_or_init(&tmp).unwrap();

        let boss = build_boss_battle_verification_session("boss_durable_01");
        let saved = store.save_loaded_session(&boss).unwrap();
        assert_eq!(saved.status, SessionStatus::Complete);
        assert_eq!(saved.total_events, boss.events.len());

        // Exact retry of the same batch must be accepted idempotently!
        let retry = store
            .ingest_event_batch("boss_durable_01", boss.events.clone(), true)
            .unwrap();
        assert_eq!(retry.total_events, boss.events.len());

        // Export portable `.alt.json` and re-import under a second session ID
        let archive_bytes = store.export_portable_archive_bytes("boss_durable_01").unwrap();
        let mut arch: PortableLifetimeArchive = serde_json::from_slice(&archive_bytes).unwrap();
        arch.manifest.session_id = "boss_imported_02".to_string();
        let reimported = store
            .import_portable_archive_bytes(&serde_json::to_vec(&arch).unwrap())
            .unwrap();
        assert_eq!(reimported.session_id, "boss_imported_02");

        let loaded_1 = store.load_session("boss_durable_01").unwrap();
        let loaded_2 = store.load_session("boss_imported_02").unwrap();
        assert_eq!(
            loaded_1.state_at(None).state_digest_hex(),
            loaded_2.state_at(None).state_digest_hex()
        );

        let diags = run_diagnostics(&loaded_1, None);
        assert!(diags.iter().any(|d| d.rule_id == "ALT-001-ENDED-OWNER-LEASE"));
        assert!(diags
            .iter()
            .any(|d| d.rule_id == "ALT-002-DUPLICATE-CONTENT-INSTANCE"));
        assert!(diags.iter().any(|d| d.rule_id == "ALT-003-BUNDLE-UNLOAD-FALSE"));

        let csv = export_diagnostics_csv("boss_durable_01", loaded_1.max_seq(), &diags);
        assert!(csv.contains("ALT-001-ENDED-OWNER-LEASE"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
