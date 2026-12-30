mod platform_cpu;
pub mod completer;
pub mod editor;
pub mod i18n;
pub mod present;
pub mod repl;
pub mod tui;

use anyhow::{anyhow, bail, Result};
use clap::{Parser, Subcommand, ValueEnum};
use i18n::Lang;
use repl::{run_interactive_repl, ReplEngine};
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use unity_analysis::cpu_analysis::{analyze_cpu_deep, build_sandwich_view, CpuQueryFilter};
use unity_analysis::diff::compare_snapshots;
use unity_analysis::export::{
    build_treemap_data, export_backtrace_dot, export_diagnosis_report_html, export_dominator_dot,
    export_treemap_html, export_types_csv,
};
use unity_analysis::multi_compare::{
    compare_cpu_sessions, detect_scene_unload_leaks_omem, detect_scene_unload_leaks_snap,
};
use unity_analysis::object_memory::{
    build_synthetic_object_memory_snapshot, diff_object_memory, export_object_memory_html,
    ObjectMemorySnapshot,
};
use unity_analysis::profiler::{
    build_synthetic_pd3u_stream, export_cpu_profile_html, CpuProfileSession,
};
use unity_analysis::snap_deep::{
    audit_memory_waste, build_object_memory_deep_report, build_virtual_memory_map,
    compute_merged_backtraces, execute_snap_query,
};
use unity_analysis::store::{
    compute_historical_trends, evaluate_budget_gate, extract_artifact_summary, IngestMetaInput,
    PerformanceBudget, SessionFilter, UmpRepository,
};
use unity_analysis::unity_views::{format_bytes, format_signed_bytes};
use unity_analysis::AnalyzedSnapshot;
use unity_asset_tracker::{
    analyze_preloads, build_boss_battle_verification_session, export_diagnostics_csv,
    query_asset_detail, query_assets, query_overview, run_diagnostics, run_simulator_verification,
    simulate_release, Id64, LifetimeTraceStore, LoadedLifetimeSession, PortableLifetimeArchive,
};
use unity_bdwgc_tracker::{
    analyze_gca_session, build_synthetic_gca_bytes, GcaSession, GcaTrackMode,
};
use unity_snap_format::build_synthetic_unity_snapshot;
use profiler_transport::{
    capture_object_memory_from_endpoint, capture_profiler_from_endpoint,
    capture_snapshot_from_endpoint, discover_unity_players, discover_usb_unity_targets,
    CaptureOptions, ObjectMemoryCaptureOptions, ProfilerCaptureOptions, TargetEndpoint,
    DEFAULT_IOS_PROFILER_PORT,
};
use profiler_server::{push_file_to_server, run_server_blocking, ServerConfig};

#[derive(Parser)]
#[command(
    name = "unity-profiler",
    version,
    about = "Full-Suite Unity Performance Toolkit in Rust (Memory Snapshot .snap + ObjectMemory .omem + CPU Frame Profiler PD3U .raw)"
)]
struct Cli {
    /// UI and help language (`zh` / `en`), defaults to `UPROF_LANG` or `zh`
    #[arg(long, global = true, value_enum)]
    lang: Option<Lang>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum ExportFormat {
    ReportHtml,
    TreemapHtml,
    TreemapJson,
    DomDot,
    Csv,
    SummaryJson,
}

#[derive(Subcommand)]
enum Commands {
    /// Android Simpleperf offline event weights and call chains.
    Simpleperf(platform_cpu::OfflineCpu),
    /// Android Perfetto offline scheduling and thread states.
    SystemTrace(platform_cpu::OfflineCpu),
    /// ★ Audit memory health score, rank actionable Unity optimizations by MB saved, and optionally export HTML report
    Advise {
        snapshot: PathBuf,
        /// Optional baseline snapshot A to include net memory growth regression analysis
        #[arg(long)]
        compare: Option<PathBuf>,
        /// Also export an all-in-one visual HTML5 diagnosis & optimization report
        #[arg(long)]
        html: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Print Unity 1.1.12 memory summary breakdown, resident pages, and top snapshot issues
    Summary {
        snapshot: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Inspect Unity Objects grouped by NativeType & disambiguated Managed C# script class
    UnityObjects {
        snapshot: PathBuf,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Detect Leaked Managed Shells (`m_CachedPtr == 0`) and Potential Duplicate Assets
    Leaks {
        snapshot: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Compute the Heap Dominator Tree (`MemorySnapshotAnalyzer` `heapdom`) & Retained Sizes
    Heapdom {
        snapshot: PathBuf,
        #[arg(long, default_value_t = 25)]
        top: usize,
        #[arg(long)]
        by_type: bool,
        #[arg(long)]
        json: bool,
    },
    /// Trace shortest paths to root, lifeline dominators, or Eclipse MAT Merged Shortest Paths (`--merge-type`)
    Backtrace {
        snapshot: PathBuf,
        target: Option<String>,
        /// Aggregate shortest root paths across all instances matching type/name (`Texture2D`, `Atlas`, `leaked`)
        #[arg(long)]
        merge_type: Option<String>,
        #[arg(long, default_value_t = 6)]
        depth: usize,
        #[arg(long)]
        lifelines: bool,
        #[arg(long)]
        dot: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// ★ Run an OQL-style structured filter query on a `.snap` file (`type:Texture2D size:>1MB readable:true`)
    #[command(visible_alias = "oql")]
    Query {
        snapshot: PathBuf,
        /// Filter query expression, e.g. `"type:Texture2D size:>1MB readable:true limit:50"`
        query: String,
        #[arg(long)]
        json: bool,
    },
    /// ★ Audit managed & native memory waste (Duplicate Strings, Sparse `List`/`Dictionary`, Empty `T[]`, `Read/Write` Assets)
    Waste {
        snapshot: PathBuf,
        #[arg(long, default_value_t = 25)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
    /// ★ Analyze virtual memory layout, physical residency, and allocator/GC fragmentation (`Memory Map`)
    Memmap {
        snapshot: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Compare two Unity `.snap` files (Summary, Unity Objects, Retained Sizes, New Objects)
    Diff {
        snapshot_a: PathBuf,
        snapshot_b: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Export visualization or tabular reports (Interactive HTML Treemap, GraphViz DOT, CSV, JSON)
    Export {
        snapshot: PathBuf,
        #[arg(long, value_enum, default_value_t = ExportFormat::TreemapHtml)]
        format: ExportFormat,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long, default_value_t = 5)]
        depth: usize,
    },
    /// Discover live Unity Players over LAN Wi-Fi (`225.0.0.222`) AND USB (`adb` / `idevice_id`)
    Discover {
        #[arg(long, default_value_t = 2000)]
        timeout_ms: u64,
        #[arg(long)]
        json: bool,
    },
    /// Capture a live `.snap` directly from a Unity真机 (zero C# scripts required for Development Builds!)
    Capture {
        /// Target `<ip>:<port>` over Wi-Fi/TCP (omit when using `--usb`, `--android`, or `--ios`)
        addr: Option<SocketAddr>,
        /// Auto-discover USB-connected Android/iOS Unity Development Player and tunnel automatically
        #[arg(long)]
        usb: bool,
        /// Tunnel to an Android Unity Development Player via `adb forward` (`--android` auto-detects or `--android com.pkg.game`)
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        android: Option<String>,
        /// Tunnel to an iOS Unity Development Player via `iproxy` (default remote port 56000)
        #[arg(long)]
        ios: bool,
        /// Optional ADB serial or iOS UDID when multiple USB devices are attached
        #[arg(long)]
        serial: Option<String>,
        #[arg(short, long)]
        output: PathBuf,
        /// Unsupported by the native snapshot request. Rejected before connecting.
        #[arg(long, hide = true)]
        no_gc: bool,
        /// Immediately run `advise` & `summary` diagnostics after saving the `.snap` file
        #[arg(long)]
        analyze: bool,
    },
    /// ★ Capture a live Unity `ObjectMemory` ("Take Sample" `.omem`) snapshot directly from a Unity真机
    #[command(visible_alias = "ocap")]
    ObjectCapture {
        /// Workbench directory containing omem-blocked-targets.json
        #[arg(long, default_value=".unity-profiler")]
        data_dir: PathBuf,
        /// Target `<ip>:<port>` over Wi-Fi/TCP (omit when using `--usb`, `--android`, or `--ios`)
        addr: Option<SocketAddr>,
        /// Auto-discover USB-connected Android/iOS Unity Development Player and tunnel automatically
        #[arg(long)]
        usb: bool,
        /// Tunnel to an Android Unity Development Player via `adb forward`
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        android: Option<String>,
        /// Tunnel to an iOS Unity Development Player via `iproxy`
        #[arg(long)]
        ios: bool,
        /// Optional ADB serial or iOS UDID when multiple USB devices are attached
        #[arg(long)]
        serial: Option<String>,
        #[arg(short, long)]
        output: PathBuf,
        /// Skip Managed GC Root stack capture (`generate_stacks = 0`)
        #[arg(long)]
        no_refs: bool,
        /// Immediately print ObjectMemory analysis & optimization advice
        #[arg(long)]
        analyze: bool,
        /// Optional HTML5 ObjectMemory diagnosis report output path
        #[arg(long)]
        html: Option<PathBuf>,
    },
    /// ★ Analyze an `.omem` Unity ObjectMemory ("Take Sample") snapshot, trace "Referenced By" chains, or diff two samples
    #[command(visible_alias = "omem")]
    ObjectMemory {
        snapshot: PathBuf,
        /// Optional baseline `.omem` file to compute per-class & per-object deltas
        #[arg(long)]
        compare: Option<PathBuf>,
        /// Filter classes/objects by case-insensitive substring
        #[arg(long)]
        filter: Option<String>,
        /// Trace "Referenced By" GC/Scene retention chains for `#index`, `id:<InstanceID>`, or `"Name"`
        #[arg(long)]
        refs: Option<String>,
        /// Print Unity Detailed 5 Canonical Roots tree (`Assets`, `Scene Memory`, `Not Saved`, `Builtin Resources`, `Other`)
        #[arg(long)]
        tree: bool,
        /// Print in-degree 0 reclaimable orphan native-only assets (`UnloadUnusedAssets`)
        #[arg(long)]
        orphans: bool,
        /// Print loaded `SerializedFile` / AssetBundle `CAB-*` headers
        #[arg(long)]
        bundles: bool,
        /// Export a standalone HTML5 ObjectMemory diagnosis report
        #[arg(long)]
        html: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// ★ Capture live Unity CPU / Frame `Profiler` (`PD3U` `.raw`) frames from a Unity真机 and auto-disable overhead
    #[command(visible_alias = "cpu-capture", visible_alias = "pcap")]
    ProfileCapture {
        /// Target `<ip>:<port>` over Wi-Fi/TCP (omit when using `--usb`, `--android`, or `--ios`)
        addr: Option<SocketAddr>,
        /// Auto-discover USB-connected Android/iOS Unity Development Player and tunnel automatically
        #[arg(long)]
        usb: bool,
        /// Tunnel to an Android Unity Development Player via `adb forward`
        #[arg(long, num_args = 0..=1, default_missing_value = "")]
        android: Option<String>,
        /// Tunnel to an iOS Unity Development Player via `iproxy`
        #[arg(long)]
        ios: bool,
        /// Optional ADB serial or iOS UDID when multiple USB devices are attached
        #[arg(long)]
        serial: Option<String>,
        #[arg(short, long)]
        output: PathBuf,
        /// Number of frames to capture before stopping cleanly on a PD3U block boundary
        #[arg(long, default_value_t = 120)]
        frames: usize,
        /// Maximum capture duration in seconds
        #[arg(long, default_value_t = 10)]
        duration_secs: u64,
        /// Enable Unity Deep Profiler (`kProfilerSetDeepProfilerMode`)
        #[arg(long)]
        deep: bool,
        /// Enable GC.Alloc callstack recording (`kProfilerSetMemoryRecordMode = 1`)
        #[arg(long)]
        alloc_stacks: bool,
        /// Immediately print CPU Frame & Bottleneck diagnosis after saving `.raw`
        #[arg(long)]
        analyze: bool,
        /// Optional HTML5 CPU Profiler report output path
        #[arg(long)]
        html: Option<PathBuf>,
    },
    /// ★ Analyze a `.raw` (`PD3U`) Unity CPU / Frame Profiler stream (Quartiles, 1% Low, Jank, Filters, Inverted Tree & Sandwich)
    #[command(visible_alias = "cpu")]
    Profile {
        raw_file: PathBuf,
        /// Maximum rows in hotspot / call-tree tables
        #[arg(long, default_value_t = 20)]
        top: usize,
        /// Optional frame range slice, e.g. `10..50` or `42`
        #[arg(long)]
        frames: Option<String>,
        /// Filter by thread name/group (`Main`, `Render`, `Worker`)
        #[arg(long)]
        thread: Option<String>,
        /// Filter by category (`Scripts`, `Render`, `UI`)
        #[arg(long)]
        category: Option<String>,
        /// Scope only beneath an ancestor marker (`PlayerLoop`, `BehaviourUpdate`)
        #[arg(long)]
        parent: Option<String>,
        /// Comma-separated marker substrings to exclude
        #[arg(long)]
        exclude: Option<String>,
        /// Print Profile Analyzer quartile histogram & Inverted Hierarchy (Bottom-Up callers)
        #[arg(long)]
        inverted: bool,
        /// Inspect Caller/Callee `Sandwich View` for a specific marker
        #[arg(long)]
        sandwich: Option<String>,
        /// Include aggregated Main Thread hierarchical Call Tree
        #[arg(long, conflicts_with_all = ["frames", "thread", "category", "parent", "exclude", "inverted", "sandwich"])]
        calltree: bool,
        /// Export a standalone HTML5 CPU Profiler & Frame Histogram report
        #[arg(long)]
        html: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// ★ Compare two `.raw` CPU streams OR two frame ranges within one `.raw` (`Profile Analyzer Compare`)
    #[command(visible_alias = "cpu-diff")]
    ProfileDiff {
        raw_a: PathBuf,
        /// Optional second `.raw` file (defaults to `raw_a` when comparing `--frames-a` vs `--frames-b`)
        raw_b: Option<PathBuf>,
        #[arg(long)]
        frames_a: Option<String>,
        #[arg(long)]
        frames_b: Option<String>,
        #[arg(long)]
        thread: Option<String>,
        #[arg(long)]
        show_unchanged: bool,
        #[arg(long)]
        json: bool,
    },
    /// ★ Detect persistent scene-unload leaks across 3 captures `A (Enter) -> B (Peak) -> A' (Returned)` (`.snap` or `.omem`)
    LeakCheck {
        #[arg(long)]
        enter: PathBuf,
        #[arg(long)]
        peak: PathBuf,
        #[arg(long = "return", visible_alias = "ret")]
        returned: PathBuf,
        #[arg(long, default_value_t = 25)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
    /// ★ Launch the deployable Unity Profiler Web Workbench HTTP server (`0.0.0.0:8080` for teams or `127.0.0.1:8080` locally)
    Serve {
        /// Optional directory of loose `.snap`/`.omem`/`.raw` files to auto-index on startup (e.g. `captures/`)
        scan_dir: Option<PathBuf>,
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
    },
    /// ★ Ingest `.snap` / `.omem` / `.raw` file(s) into the local Two-Tier repository (`summaries/` + `blobs/`)
    Ingest {
        files: Vec<PathBuf>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value = "0.1.0")]
        version: String,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long)]
        commit: Option<String>,
        #[arg(long, default_value = "Default")]
        scene: String,
        #[arg(long)]
        baseline: bool,
        /// Reference files in-place without copying raw bytes into `blobs/`
        #[arg(long)]
        link: bool,
    },
    /// ★ Upload `.snap` / `.omem` / `.raw` file(s) over HTTP to a remote `unity-profiler serve` team server
    Push {
        files: Vec<PathBuf>,
        #[arg(long)]
        server: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, default_value = "0.1.0")]
        version: String,
        #[arg(long, default_value = "main")]
        branch: String,
        #[arg(long)]
        commit: Option<String>,
        #[arg(long, default_value = "Default")]
        scene: String,
        #[arg(long)]
        baseline: bool,
    },
    /// ★ Manage indexed sessions or prune expired Tier-2 raw blobs while keeping Tier-1 trend summaries
    Sessions {
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        scene: Option<String>,
        /// Prune non-pinned raw blobs older than `<DAYS>` days
        #[arg(long)]
        prune_older_than_days: Option<i64>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    /// ★ Inspect multi-version historical memory & CPU trends with automatic Regression Blame
    Trend {
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        scene: Option<String>,
        #[arg(long, default_value_t = 20)]
        last: usize,
        #[arg(long)]
        json: bool,
    },
    /// ★ Evaluate CI performance budgets & regression gates (returns exit code 1 on budget violation)
    Gate {
        /// Path to a capture file (`.snap`/`.omem`/`.raw`) OR an indexed `session_id`
        target: Option<String>,
        /// Optional baseline capture file or `session_id` for relative regression checks
        #[arg(long)]
        baseline: Option<String>,
        /// Path to a JSON budget file (uses recommended defaults if omitted)
        #[arg(long)]
        budget: Option<PathBuf>,
        /// Write default recommended `unity-profiler-budget.json` template to this path and exit
        #[arg(long)]
        init_budget: Option<PathBuf>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        markdown: bool,
        #[arg(long)]
        json: bool,
    },
    /// Launch `MemorySnapshotAnalyzer`-compatible multi-context interactive REPL
    Repl {
        snapshots: Vec<PathBuf>,
        /// Execute command string(s) (separated by `;`) and exit
        #[arg(short = 'c', long)]
        command: Option<String>,
        /// Execute a script file of REPL commands and exit
        #[arg(long)]
        script: Option<PathBuf>,
    },
    /// Launch interactive Unity 1.1.12 Terminal UI (Summary, Unity Objects, Dominators, Leaks, Diff)
    Tui {
        snapshot: Option<PathBuf>,
        #[arg(long)]
        compare: Option<PathBuf>,
        /// Launch TUI with built-in synthetic Snapshot A & Snapshot B comparison demo
        #[arg(long)]
        demo: bool,
    },
    /// Generate synthetic v17 Unity `.snap` sample files (`baseline_a.snap` & `postwave_b.snap`)
    GenerateSample {
        #[arg(short, long, default_value = "samples")]
        output_dir: PathBuf,
    },
    /// ★ Asset Lifetime Tracker (`.alt`) — causal asset ownership, release simulation, preload MiB·s cost & simulator
    #[command(visible_alias = "alt")]
    Lifetime {
        #[command(subcommand)]
        action: LifetimeCliAction,
    },
    /// ★ BDWGC Exact Alloc/Free Memory Analyzer (`.gca` from Plan A IL2CPP MarkBit or Plan B BDWGC Reclaim Hook)
    #[command(visible_alias = "gca")]
    GcTrace {
        /// Path to `.gca` capture file (omit when using `--demo`)
        gca_file: Option<PathBuf>,
        /// Replay and analyze synthetic `.gca` stream (and optionally write it to `gca_file`)
        #[arg(long)]
        demo: bool,
        /// Optional time cursor in microseconds (`timestamp_us`) to inspect live set at an arbitrary instant
        #[arg(long)]
        at_us: Option<u64>,
        /// Optional window enter phase label (e.g. `EnterBattle`) for `A -> B -> A'` window leak detection
        #[arg(long)]
        enter_phase: Option<String>,
        /// Optional window return phase label (e.g. `ReturnedLobby`) for `A -> B -> A'` window leak detection
        #[arg(long)]
        return_phase: Option<String>,
        #[arg(long, default_value_t = 15)]
        top: usize,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum LifetimeCliAction {
    /// Generate the Boss Battle causal verification session (`.alt.json`) and optionally save into `--data-dir`
    Demo {
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
    },
    /// Print 3-scope memory overview (`ObjectEstimate` / `UniqueAllocation` / `ProcessFootprint`) & coverage at `--seq`
    Overview {
        /// Path to `.alt.json` file OR a stored `session_id` inside `--data-dir`
        target: String,
        #[arg(long)]
        seq: Option<u64>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Inspect causal `FirstLoadCause`, active root paths, and layered `WhyNotUnloaded` verdict for an asset
    Detail {
        target: String,
        runtime_id: u64,
        #[arg(long)]
        seq: Option<u64>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Simulate dropping one or more business `Owner` IDs (`Reach(G,R) \ Reach(G-E',R)`) with `AllocationId` deduplication
    Simulate {
        target: String,
        #[arg(long, required = true)]
        drop_owner: Vec<u64>,
        #[arg(long)]
        seq: Option<u64>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Audit preload claim rate, lead time, and piecewise exclusive residency cost (`MiB·s`)
    Preload {
        target: String,
        #[arg(long)]
        seq: Option<u64>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run evidence-backed asset lifetime diagnostics and optionally export formula-safe CSV
    Diagnose {
        target: String,
        #[arg(long)]
        seq: Option<u64>,
        #[arg(long)]
        csv: Option<PathBuf>,
        #[arg(long, default_value = ".unity-profiler")]
        data_dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run deterministic `TraceSimulator` + randomized Acquire/Release/Transfer/Cycle property verification
    VerifySim {
        #[arg(long, default_value_t = 20261206)]
        seed: u64,
        #[arg(long, default_value_t = 1000)]
        ops: usize,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let lang = cli.lang.unwrap_or_else(Lang::detect_default);

    match cli.command {
        Some(Commands::Simpleperf(args)) => args.run("simpleperf"),
        Some(Commands::SystemTrace(args)) => args.run("system-trace"),
        None => {
            let mut engine = ReplEngine::with_lang(lang);
            run_interactive_repl(&mut engine)
        }

        Some(Commands::Advise {
            snapshot,
            compare,
            html,
            json,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let base = match compare {
                Some(p) => Some(AnalyzedSnapshot::open(p)?),
                None => None,
            };
            let report = snap.advise(base.as_ref());
            if let Some(html_path) = html {
                if let Some(parent) = html_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent)?;
                }
                fs::write(
                    &html_path,
                    export_diagnosis_report_html(&snap, base.as_ref(), 5),
                )?;
                eprintln!("Exported HTML5 Optimization Report to {}", html_path.display());
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                repl::print_advisor_report(&report, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Summary { snapshot, json }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let sum = snap.summary();
            if json {
                println!("{}", serde_json::to_string_pretty(&sum)?);
            } else {
                let mut engine = ReplEngine::with_lang(lang);
                engine.insert_snapshot(snap, true);
                engine.execute_line("summary", &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::UnityObjects {
            snapshot,
            filter,
            json,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let mut groups = snap.unity_objects();
            if let Some(f) = filter {
                let fl = f.to_lowercase();
                groups.retain(|g| g.type_name.to_lowercase().contains(&fl));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&groups)?);
            } else {
                println!(
                    "{:<44} {:>8} {:>14} {:>14} {:>14}",
                    "Unity Object Type", "Count", "Native", "Managed", "Total"
                );
                println!("{}", "-".repeat(98));
                for g in &groups {
                    println!(
                        "{:<44} {:>8} {:>14} {:>14} {:>14}",
                        g.type_name,
                        g.count,
                        format_bytes(g.native_size),
                        format_bytes(g.managed_size),
                        format_bytes(g.total_size)
                    );
                }
            }
            Ok(())
        }

        Some(Commands::Leaks { snapshot, json }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let leaks = snap.leaked_shells();
            let duplicates = snap.potential_duplicates();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "leaked_managed_shells": leaks,
                        "potential_duplicates": duplicates,
                    }))?
                );
            } else {
                let mut engine = ReplEngine::with_lang(lang);
                engine.insert_snapshot(snap, true);
                engine.execute_line("leaks; duplicates", &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Heapdom {
            snapshot,
            top,
            by_type,
            json,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            if by_type {
                let mut rows = snap.dominator.summarize_by_type(&snap.graph, &snap.raw);
                rows.truncate(top);
                if json {
                    println!("{}", serde_json::to_string_pretty(&rows)?);
                } else {
                    println!(
                        "{:<44} {:>8} {:>14} {:>14}",
                        "Unified Type", "Count", "Shallow", "Retained"
                    );
                    println!("{}", "-".repeat(84));
                    for r in &rows {
                        println!(
                            "{:<44} {:>8} {:>14} {:>14}",
                            r.type_name,
                            r.instance_count,
                            format_bytes(r.shallow_size),
                            format_bytes(r.retained_size)
                        );
                    }
                }
            } else {
                let doms = snap.dominator.top_dominators(&snap.graph, &snap.raw, top);
                if json {
                    println!("{}", serde_json::to_string_pretty(&doms)?);
                } else {
                    println!(
                        "{:<8} {:<44} {:>14} {:>14} {:>8}",
                        "Node", "Object / Root", "Retained", "Shallow", "Doms"
                    );
                    println!("{}", "-".repeat(92));
                    for d in &doms {
                        println!(
                            "#{:<7} {:<44} {:>14} {:>14} {:>8}",
                            d.node_id,
                            d.name,
                            format_bytes(d.retained_size),
                            format_bytes(d.shallow_size),
                            d.dominated_count
                        );
                    }
                }
            }
            Ok(())
        }

        Some(Commands::Backtrace {
            snapshot,
            target,
            merge_type,
            depth,
            lifelines,
            dot,
            json,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            if let Some(mt) = merge_type {
                let rep = compute_merged_backtraces(&snap, &mt, depth.max(4));
                if json {
                    println!("{}", serde_json::to_string_pretty(&rep)?);
                } else {
                    present::print_merged_backtraces(&rep, lang, &mut std::io::stdout())?;
                }
                return Ok(());
            }
            let target_str = target.ok_or_else(|| {
                anyhow!("Provide `<TARGET>` (`#node_id` / `0xAddr`) or `--merge-type <Type>`")
            })?;
            let nid = snap
                .resolve_node(&target_str)
                .ok_or_else(|| anyhow!("Could not resolve target '{target_str}'"))?;
            let report = snap
                .backtrace(nid, depth, false)
                .ok_or_else(|| anyhow!("Failed to compute backtrace"))?;
            if let Some(dot_path) = dot {
                fs::write(&dot_path, export_backtrace_dot(&report))?;
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                let mut engine = ReplEngine::with_lang(lang);
                engine.insert_snapshot(snap, true);
                let flag = if lifelines { " 'lifelines" } else { "" };
                engine.execute_line(
                    &format!("backtrace #{nid} 'depth {depth}{flag}"),
                    &mut std::io::stdout(),
                )?;
            }
            Ok(())
        }

        Some(Commands::Query {
            snapshot,
            query,
            json,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let rep = execute_snap_query(&snap, &query);
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                present::print_snap_query_report(&rep, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Waste {
            snapshot,
            top,
            json,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let rep = audit_memory_waste(&snap, top);
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                present::print_memory_waste_report(&rep, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Memmap { snapshot, json }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let rep = build_virtual_memory_map(&snap);
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                present::print_virtual_memory_map(&rep, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Diff {
            snapshot_a,
            snapshot_b,
            json,
        }) => {
            let a = AnalyzedSnapshot::open(&snapshot_a)?;
            let b = AnalyzedSnapshot::open(&snapshot_b)?;
            let diff = compare_snapshots(&a, &b);
            if json {
                println!("{}", serde_json::to_string_pretty(&diff)?);
            } else {
                println!(
                    "=== Snapshot Comparison: {}  ==>  {} ===",
                    diff.snapshot_a_name, diff.snapshot_b_name
                );
                println!(
                    "Total Committed: {} -> {} ({})",
                    format_bytes(diff.total_committed_a),
                    format_bytes(diff.total_committed_b),
                    format_signed_bytes(diff.delta_committed)
                );
                println!("\n[Category Deltas]");
                for c in &diff.categories {
                    println!(
                        "  {:<24} {:>14} ({} -> {})",
                        c.category,
                        format_signed_bytes(c.delta_bytes),
                        format_bytes(c.bytes_a),
                        format_bytes(c.bytes_b)
                    );
                }
                println!("\n[Top Retained Size Deltas by Type]");
                for t in diff.managed_types.iter().take(15) {
                    if t.delta_retained == 0 && t.delta_count == 0 {
                        continue;
                    }
                    println!(
                        "  {:<40} Count: {:+5} | Retained Δ: {:>14}",
                        t.type_name,
                        t.delta_count,
                        format_signed_bytes(t.delta_retained)
                    );
                }
            }
            Ok(())
        }

        Some(Commands::Export {
            snapshot,
            format,
            output,
            depth,
        }) => {
            let snap = AnalyzedSnapshot::open(&snapshot)?;
            let content = match format {
                ExportFormat::ReportHtml => export_diagnosis_report_html(&snap, None, depth),
                ExportFormat::TreemapHtml => export_treemap_html(&snap, depth),
                ExportFormat::TreemapJson => {
                    serde_json::to_string_pretty(&build_treemap_data(&snap, depth, 50))?
                }
                ExportFormat::DomDot => {
                    export_dominator_dot(&snap, snap.graph.virtual_root_id, depth, 0)
                }
                ExportFormat::Csv => export_types_csv(&snap),
                ExportFormat::SummaryJson => serde_json::to_string_pretty(&snap.summary())?,
            };
            if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent)?;
            }
            fs::write(&output, content)?;
            println!("Exported {:?} to {}", format, output.display());
            Ok(())
        }

        Some(Commands::Discover { timeout_ms, json }) => {
            let lan_players =
                discover_unity_players(Duration::from_millis(timeout_ms), &[]).unwrap_or_default();
            let usb_targets = discover_usb_unity_targets();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "lan_players": lan_players,
                        "usb_targets": usb_targets,
                    }))?
                );
            } else {
                if lan_players.is_empty() && usb_targets.is_empty() {
                    println!(
                        "{}",
                        lang.pick(
                            "未在局域网组播 (225.0.0.222) 或 USB (adb/iproxy) 发现运行中的 Unity Player。",
                            "No running Unity Players discovered on LAN multicast (225.0.0.222) or USB (adb/iproxy)."
                        )
                    );
                }
                if !usb_targets.is_empty() {
                    println!(
                        "USB Unity Development Target(s) ({}):",
                        usb_targets.len()
                    );
                    for u in &usb_targets {
                        println!(
                            "  - [{}] {} ({}) -> {}  | Zero-script capture: `unity-profiler capture --usb -o live.snap --analyze`",
                            u.platform.label(),
                            u.device_model,
                            u.device_serial,
                            u.package_or_socket
                        );
                    }
                }
                if !lan_players.is_empty() {
                    println!(
                        "LAN Wi-Fi Unity Player(s) ({}):",
                        lan_players.len()
                    );
                    for p in &lan_players {
                        println!(
                            "  - {} | {}:{} | Pkg: {:?} | Zero-script capture: `unity-profiler capture {}:{} -o live.snap --analyze`",
                            p.id, p.ip, p.profiler_port, p.package_name, p.ip, p.profiler_port
                        );
                    }
                }
            }
            Ok(())
        }

        Some(Commands::Capture {
            addr,
            usb,
            android,
            ios,
            serial,
            output,
            no_gc,
            analyze,
        }) => {
            anyhow::ensure!(!no_gc, "This capture implementation does not support --no-gc");
            let endpoint = resolve_cli_endpoint(addr, usb, android, ios, serial)?;
            let (endpoint, _lease) = profiler_transport::device_lock::claim_capture(endpoint, "Memory Snapshot")?;
            profiler_transport::preflight::preflight(&endpoint, None)?;
            let opts = CaptureOptions::default();
            let (desc, bytes) = capture_snapshot_from_endpoint(&endpoint, &opts, |rx, total, msg| {
                if let Some(tot) = total {
                    eprint!(
                        "\r  [{:>6.1}%] {} ({})          ",
                        (rx as f64 / tot.max(1) as f64) * 100.0,
                        msg,
                        format_bytes(rx as u64)
                    );
                } else {
                    eprint!(
                        "\r  [{} received] {}          ",
                        format_bytes(rx as u64),
                        msg
                    );
                }
            })?;
            eprintln!();
            ensure_parent_dir(&output)?;
            fs::write(&output, &bytes)?;
            println!(
                "Saved live snapshot from {desc} ({}) to {}",
                format_bytes(bytes.len() as u64),
                output.display()
            );
            if analyze {
                let snap = AnalyzedSnapshot::from_bytes(output.display().to_string(), bytes)?;
                let mut engine = ReplEngine::with_lang(lang);
                engine.insert_snapshot(snap, true);
                engine.execute_line("advise", &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::ObjectCapture {
            data_dir,
            addr,
            usb,
            android,
            ios,
            serial,
            output,
            no_refs,
            analyze,
            html,
        }) => {
            let endpoint = resolve_cli_endpoint(addr, usb, android, ios, serial)?;
            let (endpoint, _lease) = profiler_transport::device_lock::claim_capture(endpoint, "Object Memory")?;
            profiler_transport::preflight::preflight(&endpoint, Some(data_dir.as_path()))?;
            let opts = ObjectMemoryCaptureOptions {
                include_object_references: !no_refs,
                ..Default::default()
            };
            let (desc, bytes) =
                capture_object_memory_from_endpoint(&endpoint, &opts, |rx, msg| {
                    eprint!(
                        "\r  [{}] {}          ",
                        format_bytes(rx as u64),
                        msg
                    );
                })?;
            eprintln!();
            ensure_parent_dir(&output)?;
            fs::write(&output, &bytes)?;
            println!(
                "Saved live Unity ObjectMemory sample from {desc} ({}) to {}",
                format_bytes(bytes.len() as u64),
                output.display()
            );
            if analyze || html.is_some() {
                let omem = ObjectMemorySnapshot::from_bytes(output.display().to_string(), &bytes)?;
                if let Some(hp) = html {
                    ensure_parent_dir(&hp)?;
                    fs::write(&hp, export_object_memory_html(&omem, None))?;
                    println!("Exported HTML5 ObjectMemory Report to {}", hp.display());
                }
                if analyze {
                    repl::print_object_memory_report(
                        &omem,
                        None,
                        None,
                        lang,
                        &mut std::io::stdout(),
                    )?;
                }
            }
            Ok(())
        }

        Some(Commands::ObjectMemory {
            snapshot,
            compare,
            filter,
            refs,
            tree,
            orphans,
            bundles,
            html,
            json,
        }) => {
            let omem = ObjectMemorySnapshot::load_file(&snapshot)?;
            let diff_rep = match compare {
                Some(base_p) => {
                    let base = ObjectMemorySnapshot::load_file(base_p)?;
                    Some(diff_object_memory(&base, &omem))
                }
                None => None,
            };
            if let Some(hp) = html {
                ensure_parent_dir(&hp)?;
                fs::write(&hp, export_object_memory_html(&omem, diff_rep.as_ref()))?;
                eprintln!("Exported HTML5 ObjectMemory Report to {}", hp.display());
            }
            if let Some(ref_q) = refs {
                if json {
                    let idx=omem.find_entry(&ref_q).ok_or_else(|| anyhow::anyhow!("Object not found"))?;
                    println!("{}",serde_json::to_string_pretty(&serde_json::json!({
                        "index":idx, "incoming":omem.incoming_refs[idx],
                        "paths":omem.find_retention_paths(idx,6,8)
                    }))?);
                } else {
                    repl::print_object_refs(&omem, &ref_q, 6, lang, &mut std::io::stdout())?;
                }
            } else if json {
                let rep = omem.analyze();
                let deep = build_object_memory_deep_report(&omem, 40);
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "report": rep,
                        "deep": deep,
                        "diff": diff_rep,
                    }))?
                );
            } else {
                repl::print_object_memory_report(
                    &omem,
                    filter.as_deref(),
                    diff_rep.as_ref(),
                    lang,
                    &mut std::io::stdout(),
                )?;
                if tree || orphans || bundles {
                    let deep = build_object_memory_deep_report(&omem, 25);
                    present::print_omem_deep_extras(
                        &deep,
                        tree,
                        orphans,
                        bundles,
                        lang,
                        &mut std::io::stdout(),
                    )?;
                }
            }
            Ok(())
        }

        Some(Commands::ProfileCapture {
            addr,
            usb,
            android,
            ios,
            serial,
            output,
            frames,
            duration_secs,
            deep,
            alloc_stacks,
            analyze,
            html,
        }) => {
            let endpoint = resolve_cli_endpoint(addr, usb, android, ios, serial)?;
            let (endpoint, _lease) = profiler_transport::device_lock::claim_capture(endpoint, "CPU Profiler")?;
            profiler_transport::preflight::preflight(&endpoint, None)?;
            let opts = ProfilerCaptureOptions {
                max_frames: frames,
                duration: Duration::from_secs(duration_secs.max(1)),
                deep_profiler: deep,
                memory_record_mode: u32::from(alloc_stacks),
                ..Default::default()
            };
            let (desc, raw_bytes) =
                capture_profiler_from_endpoint(&endpoint, &opts, |rx, fcnt, msg| {
                    eprint!(
                        "\r  [{:>4} frames | {}] {}          ",
                        fcnt,
                        format_bytes(rx as u64),
                        msg
                    );
                })?;
            eprintln!();
            ensure_parent_dir(&output)?;
            fs::write(&output, &raw_bytes)?;
            println!(
                "Saved live Unity CPU Profiler PD3U stream from {desc} ({}) to {}",
                format_bytes(raw_bytes.len() as u64),
                output.display()
            );
            if analyze || html.is_some() {
                let sess =
                    CpuProfileSession::from_bytes(output.display().to_string(), &raw_bytes)?;
                if let Some(hp) = html {
                    ensure_parent_dir(&hp)?;
                    fs::write(&hp, export_cpu_profile_html(&sess, 20))?;
                    println!("Exported HTML5 CPU Profiler Report to {}", hp.display());
                }
                if analyze {
                    repl::print_cpu_profile_report(
                        &sess,
                        20,
                        true,
                        lang,
                        &mut std::io::stdout(),
                    )?;
                }
            }
            Ok(())
        }

        Some(Commands::Profile {
            raw_file,
            top,
            frames,
            thread,
            category,
            parent,
            exclude,
            inverted,
            sandwich,
            calltree,
            html,
            json,
        }) => {
            let sess = CpuProfileSession::load_file(&raw_file)?;
            if let Some(hp) = html {
                ensure_parent_dir(&hp)?;
                fs::write(&hp, export_cpu_profile_html(&sess, top))?;
                eprintln!("Exported HTML5 CPU Profiler Report to {}", hp.display());
            }

            let has_deep_opts = frames.is_some()
                || thread.is_some()
                || category.is_some()
                || parent.is_some()
                || exclude.is_some()
                || inverted
                || sandwich.is_some();

            if has_deep_opts {
                let mut filter = CpuQueryFilter {
                    top_n: top,
                    thread_filter: thread,
                    category_filter: category,
                    parent_marker: parent,
                    ..Default::default()
                };
                if let Some(fr) = frames {
                    let (s, e) = CpuQueryFilter::parse_frame_range(&fr)?;
                    filter.frame_start = Some(s);
                    filter.frame_end = Some(e);
                }
                if let Some(exc) = exclude {
                    filter.exclude_markers = exc
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }

                if let Some(focus) = sandwich {
                    let sw = build_sandwich_view(&sess, &filter, &focus);
                    if json {
                        println!("{}", serde_json::to_string_pretty(&sw)?);
                    } else {
                        present::print_sandwich_report(&sw, lang, &mut std::io::stdout())?;
                    }
                } else {
                    let deep = analyze_cpu_deep(&sess, &filter);
                    if json {
                        println!("{}", serde_json::to_string_pretty(&deep)?);
                    } else {
                        present::print_deep_cpu_report(
                            &deep,
                            inverted,
                            lang,
                            &mut std::io::stdout(),
                        )?;
                    }
                }
            } else if json {
                println!("{}", serde_json::to_string_pretty(&sess.analyze(top))?);
            } else {
                repl::print_cpu_profile_report(
                    &sess,
                    top,
                    calltree,
                    lang,
                    &mut std::io::stdout(),
                )?;
            }
            Ok(())
        }

        Some(Commands::ProfileDiff {
            raw_a,
            raw_b,
            frames_a,
            frames_b,
            thread,
            show_unchanged,
            json,
        }) => {
            let sess_a = CpuProfileSession::load_file(&raw_a)?;
            let sess_b = match raw_b {
                Some(ref pb) if pb != &raw_a => CpuProfileSession::load_file(pb)?,
                _ => sess_a.clone(),
            };
            let mut fa = CpuQueryFilter {
                thread_filter: thread.clone(),
                ..Default::default()
            };
            let mut fb = CpuQueryFilter {
                thread_filter: thread,
                ..Default::default()
            };
            if let Some(s) = frames_a {
                let (lo, hi) = CpuQueryFilter::parse_frame_range(&s)?;
                fa.frame_start = Some(lo);
                fa.frame_end = Some(hi);
            }
            if let Some(s) = frames_b {
                let (lo, hi) = CpuQueryFilter::parse_frame_range(&s)?;
                fb.frame_start = Some(lo);
                fb.frame_end = Some(hi);
            }
            let rep = compare_cpu_sessions(&sess_a, &fa, &sess_b, &fb, show_unchanged);
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                present::print_cpu_compare_report(&rep, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::LeakCheck {
            enter,
            peak,
            returned,
            top,
            json,
        }) => {
            let is_omem = enter
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("omem"));
            let rep = if is_omem {
                let a = ObjectMemorySnapshot::load_file(&enter)?;
                let b = ObjectMemorySnapshot::load_file(&peak)?;
                let ap = ObjectMemorySnapshot::load_file(&returned)?;
                detect_scene_unload_leaks_omem(&a, &b, &ap, top)
            } else {
                let a = AnalyzedSnapshot::open(&enter)?;
                let b = AnalyzedSnapshot::open(&peak)?;
                let ap = AnalyzedSnapshot::open(&returned)?;
                detect_scene_unload_leaks_snap(&a, &b, &ap, top)
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                present::print_scene_leak_report(&rep, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Serve {
            scan_dir,
            bind,
            data_dir,
        }) => run_server_blocking(ServerConfig {
            bind_addr: bind,
            data_dir,
            auto_scan_dir: scan_dir,
            max_cached_artifacts: 8,
        }),

        Some(Commands::Ingest {
            files,
            data_dir,
            session,
            project,
            version,
            branch,
            commit,
            scene,
            baseline,
            link,
        }) => {
            if files.is_empty() {
                bail!("Please specify at least one .snap / .omem / .raw file to ingest.");
            }
            let repo = UmpRepository::open_or_init(&data_dir)?;
            let mut active_sid = session;
            for f in files {
                let meta = IngestMetaInput {
                    session_id: active_sid.clone(),
                    project: project.clone(),
                    app_version: Some(version.clone()),
                    git_branch: Some(branch.clone()),
                    git_commit: commit.clone(),
                    scene: Some(scene.clone()),
                    pinned_baseline: baseline,
                    link_in_place: link,
                    ..Default::default()
                };
                let (rec, sum) = repo.ingest_file(&f, &meta)?;
                active_sid = Some(rec.session_id.clone());
                println!(
                    "Ingested {} -> session '{}' [artifact {}, health {}/100]",
                    f.display(),
                    rec.session_id,
                    sum.artifact_id,
                    sum.health_score
                );
            }
            Ok(())
        }

        Some(Commands::Push {
            files,
            server,
            session,
            project,
            version,
            branch,
            commit,
            scene,
            baseline,
        }) => {
            if files.is_empty() {
                bail!("Please specify at least one .snap / .omem / .raw file to push.");
            }
            let mut active_sid = session;
            for f in files {
                let meta = IngestMetaInput {
                    session_id: active_sid.clone(),
                    project: project.clone(),
                    app_version: Some(version.clone()),
                    git_branch: Some(branch.clone()),
                    git_commit: commit.clone(),
                    scene: Some(scene.clone()),
                    pinned_baseline: baseline,
                    ..Default::default()
                };
                let resp = push_file_to_server(&server, &f, &meta)?;
                if let Some(sid) = resp
                    .get("session")
                    .and_then(|s| s.get("session_id"))
                    .and_then(|v| v.as_str())
                {
                    active_sid = Some(sid.to_string());
                }
                println!("Pushed {} -> {}", f.display(), server);
            }
            Ok(())
        }

        Some(Commands::Sessions {
            data_dir,
            project,
            scene,
            prune_older_than_days,
            dry_run,
            json,
        }) => {
            let repo = UmpRepository::open_or_init(&data_dir)?;
            if let Some(days) = prune_older_than_days {
                let pr = repo.prune_old_blobs(days, dry_run)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&pr)?);
                } else {
                    println!(
                        "Prune {} (keep {} days): scanned {} sessions, pruned {} blobs ({})",
                        if dry_run { "[DRY-RUN]" } else { "completed" },
                        days,
                        pr.scanned_sessions,
                        pr.pruned_blobs_count,
                        format_bytes(pr.reclaimed_bytes)
                    );
                }
                return Ok(());
            }
            let list = repo.list_sessions(&SessionFilter {
                project,
                scene,
                ..Default::default()
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                present::print_sessions_table(&list, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Trend {
            data_dir,
            project,
            branch,
            scene,
            last,
            json,
        }) => {
            let repo = UmpRepository::open_or_init(&data_dir)?;
            let rep = compute_historical_trends(
                &repo,
                &SessionFilter {
                    project,
                    git_branch: branch,
                    scene,
                    ..Default::default()
                },
                last,
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                present::print_trends_report(&rep, lang, &mut std::io::stdout())?;
            }
            Ok(())
        }

        Some(Commands::Gate {
            target,
            baseline,
            budget,
            init_budget,
            data_dir,
            markdown,
            json,
        }) => {
            if let Some(init_p) = init_budget {
                ensure_parent_dir(&init_p)?;
                fs::write(
                    &init_p,
                    serde_json::to_string_pretty(&PerformanceBudget::default_recommended())?,
                )?;
                println!("Wrote recommended performance budget template to {}", init_p.display());
                return Ok(());
            }
            let target_arg = target.ok_or_else(|| {
                anyhow!("Specify `<TARGET>` (capture file path or session_id), or `--init-budget <path>`")
            })?;
            let budget_cfg = match budget {
                Some(bp) => serde_json::from_str::<PerformanceBudget>(&fs::read_to_string(bp)?)?,
                None => PerformanceBudget::default_recommended(),
            };

            let load_target_summaries = |spec: &str| -> Result<Vec<unity_analysis::store::ArtifactSummary>> {
                let p = Path::new(spec);
                if p.exists() && p.is_file() {
                    let bytes = fs::read(p)?;
                    Ok(vec![extract_artifact_summary(
                        "adhoc".to_string(),
                        "adhoc".to_string(),
                        spec,
                        &bytes,
                    )?])
                } else {
                    let repo = UmpRepository::open_or_init(&data_dir)?;
                    let sess = repo.get_session(spec)?;
                    let mut v = Vec::new();
                    for a in &sess.artifacts {
                        v.push(repo.load_summary(&a.summary_rel_path)?);
                    }
                    Ok(v)
                }
            };

            let target_sums = load_target_summaries(&target_arg)?;
            let base_sums = match baseline {
                Some(ref b) => load_target_summaries(b)?,
                None => Vec::new(),
            };
            let eval = evaluate_budget_gate(
                &target_sums,
                &base_sums,
                &budget_cfg,
                &target_arg,
                baseline.as_deref(),
            );
            if json {
                println!("{}", serde_json::to_string_pretty(&eval)?);
            } else if markdown {
                print!("{}", eval.to_markdown());
            } else {
                print!("{}", eval.to_markdown());
            }
            if !eval.passed {
                std::process::exit(1);
            }
            Ok(())
        }

        Some(Commands::Repl {
            snapshots,
            command,
            script,
        }) => {
            let mut engine = ReplEngine::with_lang(lang);
            for path in snapshots {
                let p_str = path.to_string_lossy().to_lowercase();
                if p_str.ends_with(".omem") {
                    let omem = ObjectMemorySnapshot::load_file(&path)?;
                    engine.insert_object_memory(omem, false);
                } else if p_str.ends_with(".raw") {
                    let sess = CpuProfileSession::load_file(&path)?;
                    engine.cpu_profile = Some(sess);
                } else {
                    let snap = AnalyzedSnapshot::open(&path)?;
                    engine.insert_snapshot(snap, false);
                }
            }
            if let Some(script_path) = script {
                let text = fs::read_to_string(script_path)?;
                let mut out = std::io::stdout();
                for line in text.lines() {
                    if !engine.execute_line(line, &mut out)? {
                        break;
                    }
                }
                return Ok(());
            }
            if let Some(cmd_line) = command {
                engine.execute_line(&cmd_line, &mut std::io::stdout())?;
                return Ok(());
            }
            run_interactive_repl(&mut engine)
        }

        Some(Commands::Tui {
            snapshot,
            compare,
            demo,
        }) => {
            let (snap_a, snap_b) = if demo || snapshot.is_none() {
                let a = AnalyzedSnapshot::from_bytes(
                    "StarArena_Baseline_A.snap",
                    build_synthetic_unity_snapshot(false),
                )?;
                let b = AnalyzedSnapshot::from_bytes(
                    "StarArena_PostWave_B.snap",
                    build_synthetic_unity_snapshot(true),
                )?;
                (a, Some(b))
            } else {
                let a = AnalyzedSnapshot::open(snapshot.as_ref().unwrap())?;
                let b = match compare {
                    Some(p) => Some(AnalyzedSnapshot::open(p)?),
                    None => None,
                };
                (a, b)
            };
            tui::run_tui(snap_a, snap_b, lang)
        }

        Some(Commands::GenerateSample { output_dir }) => {
            write_sample_files(&output_dir)?;
            Ok(())
        }

        Some(Commands::Lifetime { action }) => run_lifetime_cli(action, lang),

        Some(Commands::GcTrace {
            gca_file,
            demo,
            at_us,
            enter_phase,
            return_phase,
            top,
            json,
        }) => run_gc_trace_cli(
            gca_file,
            demo,
            at_us,
            enter_phase.as_deref(),
            return_phase.as_deref(),
            top,
            json,
        ),
    }
}

fn load_cli_lifetime_session(target: &str, data_dir: &Path) -> Result<LoadedLifetimeSession> {
    let p = Path::new(target);
    if p.is_file() {
        let arch: PortableLifetimeArchive = serde_json::from_slice(&fs::read(p)?)?;
        Ok(arch.into_loaded())
    } else {
        let store = LifetimeTraceStore::open_or_init(data_dir)?;
        store.load_session(target)
    }
}

// Match the workbench's fmtByteSeconds display thresholds.
fn format_preload_cost(mib_s: f64) -> String {
    if mib_s == 0.0 {
        "0 B·s".into()
    } else if mib_s >= 0.1 {
        format!("{mib_s:.2} MiB·s")
    } else if mib_s * 1024.0 >= 0.05 {
        format!("{:.2} KiB·s", mib_s * 1024.0)
    } else {
        format!("{:.0} B·s", (mib_s * 1048576.0).round().max(1.0))
    }
}

fn run_lifetime_cli(action: LifetimeCliAction, lang: Lang) -> Result<()> {
    match action {
        LifetimeCliAction::Demo { output, data_dir } => {
            let sid = "alt_boss_demo";
            let sess = build_boss_battle_verification_session(sid);
            let mut store = LifetimeTraceStore::open_or_init(&data_dir)?;
            let m = store.save_loaded_session(&sess)?;
            if let Some(out_p) = output {
                ensure_parent_dir(&out_p)?;
                let bytes = store.export_portable_archive_bytes(sid)?;
                fs::write(&out_p, bytes)?;
                println!("Exported portable Asset Lifetime archive to {}", out_p.display());
            }
            println!(
                "Saved demo Asset Lifetime session '{}' ({} events, status={:?}) in {}",
                m.session_id,
                m.total_events,
                m.status,
                data_dir.display()
            );
            Ok(())
        }
        LifetimeCliAction::Overview {
            target,
            seq,
            data_dir,
            json,
        } => {
            let sess = load_cli_lifetime_session(&target, &data_dir)?;
            let ov = query_overview(&sess, seq, 32);
            if json {
                println!("{}", serde_json::to_string_pretty(&ov)?);
            } else {
                println!(
                    "=== Asset Lifetime Overview: {} (seq {}/{}, sync={:?}) ===",
                    ov.session_id, ov.as_of_seq, ov.max_seq, ov.sync_prerequisite
                );
                println!(
                    "  1. Object Estimate   : {} (CPU {}, GPU {})",
                    format_bytes(ov.object_estimate_total_bytes),
                    format_bytes(ov.object_estimate_cpu_bytes),
                    format_bytes(ov.object_estimate_gpu_bytes)
                );
                println!(
                    "  2. Unique Allocation : {} (Peak {} at seq={})",
                    format_bytes(ov.unique_allocation_total_bytes),
                    format_bytes(ov.peak_unique_alloc_bytes),
                    ov.peak_unique_alloc_seq
                );
                if let Some(fp) = ov.process_footprint_bytes {
                    println!(
                        "  3. Process Footprint : {} (Unattributed {})",
                        format_bytes(fp),
                        format_bytes(ov.unattributed_footprint_bytes.unwrap_or(0))
                    );
                }
                println!(
                    "  Live Assets: {} | Active Owners: {} | Ended Owners w/ Leases: {} | Active Holds: {}",
                    ov.live_assets_count,
                    ov.active_owners_count,
                    ov.ended_owners_with_active_leases_count,
                    ov.active_holding_edges_count
                );
                for a in query_assets(&sess, seq, None, false).iter().take(10) {
                    println!(
                        "    - [rt:{}] {} ({}) | Alloc={} | First={} | Mode={} | Why={}",
                        a.runtime_id,
                        a.name,
                        a.asset_type,
                        format_bytes(a.unique_alloc_bytes.max(a.estimated_bytes)),
                        a.first_trigger_owner,
                        a.ownership_mode,
                        a.why_not_unloaded_layer
                    );
                }
            }
            Ok(())
        }
        LifetimeCliAction::Detail {
            target,
            runtime_id,
            seq,
            data_dir,
            json,
        } => {
            let sess = load_cli_lifetime_session(&target, &data_dir)?;
            let det = query_asset_detail(&sess, seq, Id64(runtime_id))
                .ok_or_else(|| anyhow!("Asset runtime_id={runtime_id} not found"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&det)?);
            } else {
                println!(
                    "=== Asset Detail: {} [{} #{}] at seq={} ===",
                    det.object.name, det.object.asset_type, det.object.runtime_id, det.as_of_seq
                );
                if let Some(ref fc) = det.object.first_load_cause {
                    println!(
                        "  First Load Cause : {} ({:?}) at seq={} ({:.1}ms)",
                        fc.root_owner_name, fc.root_intent, fc.first_seq, fc.first_time_ms
                    );
                }
                println!("  Ownership Mode   : {}", det.ownership_mode);
                println!(
                    "  Why Not Unloaded : [{}] {}",
                    det.why_not_unloaded.layer, lang.pick(&det.why_not_unloaded.summary_zh, &det.why_not_unloaded.summary_en)
                );
                for p in &det.active_root_paths {
                    println!("    Path: {}", p.join(" "));
                }
            }
            Ok(())
        }
        LifetimeCliAction::Simulate {
            target,
            drop_owner,
            seq,
            data_dir,
            json,
        } => {
            let sess = load_cli_lifetime_session(&target, &data_dir)?;
            let owners: Vec<Id64> = drop_owner.into_iter().map(Id64).collect();
            let rep = simulate_release(&sess, seq, &owners, &[]);
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                println!(
                    "=== Release Simulation at seq={} (Drop Owners: {:?}) ===",
                    rep.as_of_seq, rep.dropped_owner_ids
                );
                println!(
                    "  Logically Unheld Assets         : {} ({})",
                    rep.logically_unheld_assets.len(),
                    format_bytes(rep.logically_unheld_estimated_bytes)
                );
                println!(
                    "  Estimated Reclaimable UniqueMem : {} ({} allocations)",
                    format_bytes(rep.estimated_reclaimable_bytes),
                    rep.estimated_reclaimable_allocations.len()
                );
                for (blocked, by) in &rep.still_blocked_assets {
                    println!("  Still Blocked: {blocked} -> retained by {by:?}");
                }
            }
            Ok(())
        }
        LifetimeCliAction::Preload {
            target,
            seq,
            data_dir,
            json,
        } => {
            let sess = load_cli_lifetime_session(&target, &data_dir)?;
            let rep = analyze_preloads(&sess, seq);
            if json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                println!("⚠ {}", lang.pick(&rep.experimental_sync_mode_warning_zh, &rep.experimental_sync_mode_warning_en));
                println!(
                    "Preloaded: {} (Claimed {}, Unclaimed {}) | Total Exclusive Cost: {}",
                    rep.total_preloaded_assets,
                    rep.claimed_count,
                    rep.unclaimed_count,
                    format_preload_cost(rep.total_exclusive_preload_mib_seconds)
                );
                for r in &rep.rows {
                    println!(
                        "  - {} [{}] | {} | Size={} | Lead={} | Cost={}",
                        r.name,
                        r.asset_type,
                        r.claim_status,
                        format_bytes(r.attributed_bytes),
                        r.lead_time_ms
                            .map(|m| format!("{:.1}s", m / 1000.0))
                            .unwrap_or_else(|| "-".to_string()),
                        format_preload_cost(r.exclusive_preload_mib_seconds)
                    );
                }
            }
            Ok(())
        }
        LifetimeCliAction::Diagnose {
            target,
            seq,
            csv,
            data_dir,
            json,
        } => {
            let sess = load_cli_lifetime_session(&target, &data_dir)?;
            let diags = run_diagnostics(&sess, seq);
            if let Some(cp) = csv {
                ensure_parent_dir(&cp)?;
                fs::write(
                    &cp,
                    export_diagnostics_csv(
                        &sess.manifest.session_id,
                        seq.unwrap_or_else(|| sess.max_seq()),
                        &diags,
                    ),
                )?;
                eprintln!("Exported diagnostics CSV to {}", cp.display());
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&diags)?);
            } else {
                println!("=== Asset Lifetime Diagnostics ({}) ===", diags.len());
                for d in &diags {
                    println!(
                        "  [{}] {} ({}) -> {}\n    Evidence: {}",
                        d.severity,
                        d.rule_id,
                        format_bytes(d.estimated_impact_bytes),
                        lang.pick(&d.title_zh, &d.title_en),
                        d.evidence
                    );
                }
            }
            Ok(())
        }
        LifetimeCliAction::VerifySim { seed, ops } => {
            let sum = run_simulator_verification(seed, ops);
            println!("{}", serde_json::to_string_pretty(&sum)?);
            Ok(())
        }
    }
}

fn run_gc_trace_cli(
    gca_file: Option<PathBuf>,
    demo: bool,
    at_us: Option<u64>,
    enter_phase: Option<&str>,
    return_phase: Option<&str>,
    top: usize,
    json: bool,
) -> Result<()> {
    let session = if demo {
        let bytes = build_synthetic_gca_bytes(GcaTrackMode::PlanAIl2CppMarkBit);
        if let Some(ref out_p) = gca_file {
            ensure_parent_dir(out_p)?;
            fs::write(out_p, &bytes)?;
            eprintln!("Wrote synthetic .gca demo stream to {}", out_p.display());
        }
        GcaSession::from_bytes(&bytes)?
    } else if let Some(ref p) = gca_file {
        GcaSession::open(p)?
    } else {
        bail!("Please provide a `<file.gca>` path or pass `--demo`");
    };

    let rep = analyze_gca_session(&session, at_us, enter_phase, return_phase, top);
    if json {
        println!("{}", serde_json::to_string_pretty(&rep)?);
        return Ok(());
    }

    println!("=== BDWGC Exact Alloc/Free Analysis (`malloc/free` Model) ===");
    println!(
        "  Mode         : {} | Platform: {:?} | Sampling: {}",
        rep.mode_label,
        rep.platform,
        if rep.sample_bytes == 0 {
            "100% Exact (Every Alloc/Free)".to_string()
        } else {
            format!("Poisson {} B", rep.sample_bytes)
        }
    );
    println!(
        "  Total Allocs : {} ({} slot / {} requested, internal size-class padding {})",
        rep.total_alloc_count,
        format_bytes(rep.total_alloc_slot_bytes),
        format_bytes(rep.total_alloc_req_bytes),
        format_bytes(rep.total_internal_frag_bytes)
    );
    println!(
        "  Total Frees  : {} ({}) | Unmatched Frees: {} | Recycled Heap Addresses: {}",
        rep.total_free_count,
        format_bytes(rep.total_free_slot_bytes),
        rep.unmatched_free_events,
        rep.address_reuse_count
    );
    println!(
        "  Live Heap    : {} ({} objs) | Peak Live: {} ({} objs)",
        format_bytes(rep.final_live_bytes),
        rep.final_live_count,
        format_bytes(rep.peak_live_bytes),
        rep.peak_live_count
    );
    println!(
        "  GC Churn     : {} ({:.1}% died within <=1 GC) | Rate: {:.2} MiB/s | GC Cycles: {}",
        format_bytes(rep.ephemeral_churn_bytes),
        rep.ephemeral_churn_pct,
        rep.alloc_rate_mib_per_sec,
        rep.gc_cycles.len()
    );

    if !rep.top_live_types.is_empty() {
        println!("\n--- Top Live Types (Unfreed Survivors) ---");
        for t in &rep.top_live_types {
            if t.live_count == 0 && t.alloc_count == 0 {
                continue;
            }
            println!(
                "  {:<36} | Live: {:>5} ({:>9}) | Alloc: {:>5} ({:>9}) | Free: {:>5} | Pad: {:>7}",
                t.type_name,
                t.live_count,
                format_bytes(t.live_slot_bytes),
                t.alloc_count,
                format_bytes(t.alloc_slot_bytes),
                t.free_count,
                format_bytes(t.internal_frag_bytes),
            );
        }
    }

    println!("\n--- Object Lifetime Distribution (Survived GC Cycles Before Free) ---");
    for b in &rep.lifetime_histogram {
        println!(
            "  {:<46} : {:>6} objs ({})",
            b.survived_gc_cycles_label,
            b.freed_objects,
            format_bytes(b.freed_bytes)
        );
    }

    if let Some(ref win) = rep.window_leak {
        println!(
            "\n--- Phase Window Leak Check (`{}` -> `{}`) ---",
            win.enter_phase, win.return_phase
        );
        println!(
            "  Allocated in Window: {} ({}) -> Still Unfreed at End: {} ({})",
            win.window_alloc_count,
            format_bytes(win.window_alloc_bytes),
            win.leaked_at_end_count,
            format_bytes(win.leaked_at_end_bytes)
        );
        for t in &win.top_leaked_types {
            println!(
                "    * LEAKED {:<32} : {} objs ({})",
                t.type_name,
                t.live_count,
                format_bytes(t.live_slot_bytes)
            );
        }
    }

    if !rep.top_callstacks.is_empty() {
        println!("\n--- Top Callstack Hotspots ---");
        for s in rep.top_callstacks.iter().take(8) {
            println!(
                "  [stack #{}] {:<28} | Live: {} ({} objs) | Total Alloc: {} | Top IPs: {}",
                s.stack_id,
                s.dominant_type,
                format_bytes(s.live_bytes),
                s.live_count,
                format_bytes(s.alloc_bytes),
                s.top_frames_hex.join(" <- ")
            );
        }
    }

    Ok(())
}

fn ensure_parent_dir(p: &Path) -> Result<()> {
    if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn resolve_cli_endpoint(
    addr: Option<SocketAddr>,
    usb: bool,
    android: Option<String>,
    ios: bool,
    serial: Option<String>,
) -> Result<TargetEndpoint> {
    anyhow::ensure!([addr.is_some(),usb,android.is_some(),ios].into_iter().filter(|v| *v).count()==1
        && !(addr.is_some() && serial.is_some()), "请选择唯一的采集目标");
    if let Some(explicit_addr) = addr {
        Ok(TargetEndpoint::Tcp(explicit_addr))
    } else if let Some(pkg) = android {
        Ok(TargetEndpoint::AndroidUsb {
            serial,
            package_or_socket: (!pkg.is_empty()).then_some(pkg),
        })
    } else if ios {
        Ok(TargetEndpoint::IosUsb {
            udid: serial,
            remote_port: None,
        })
    } else if usb {
        Ok(TargetEndpoint::UsbAuto { serial })
    } else {
        Err(anyhow!(
            "Please specify `<ip>:<port>` (e.g. `192.168.1.42:{DEFAULT_IOS_PROFILER_PORT}`), or pass `--usb` / `--ios` / `--android [pkg]` for USB真机 capture."
        ))
    }
}

fn write_sample_files(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let path_a = dir.join("StarArena_Baseline_A.snap");
    let path_b = dir.join("StarArena_PostWave_B.snap");
    let omem_a = dir.join("StarArena_Objects_A.omem");
    let omem_b = dir.join("StarArena_Objects_B.omem");
    let cpu_raw = dir.join("StarArena_Profile.raw");

    let bytes_a = build_synthetic_unity_snapshot(false);
    let bytes_b = build_synthetic_unity_snapshot(true);
    let obytes_a = build_synthetic_object_memory_snapshot(false);
    let obytes_b = build_synthetic_object_memory_snapshot(true);
    let pbytes = build_synthetic_pd3u_stream(60);

    fs::write(&path_a, &bytes_a)?;
    fs::write(&path_b, &bytes_b)?;
    fs::write(&omem_a, &obytes_a)?;
    fs::write(&omem_b, &obytes_b)?;
    fs::write(&cpu_raw, &pbytes)?;

    println!(
        "Generated Unity Performance Suite Sample Files:\n  Memory Snapshot A : {} ({})\n  Memory Snapshot B : {} ({})\n  ObjectMemory A    : {} ({})\n  ObjectMemory B    : {} ({})\n  CPU Profiler PD3U : {} ({})",
        path_a.display(),
        format_bytes(bytes_a.len() as u64),
        path_b.display(),
        format_bytes(bytes_b.len() as u64),
        omem_a.display(),
        format_bytes(obytes_a.len() as u64),
        omem_b.display(),
        format_bytes(obytes_b.len() as u64),
        cpu_raw.display(),
        format_bytes(pbytes.len() as u64),
    );
    Ok(())
}
