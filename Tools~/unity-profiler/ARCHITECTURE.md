# Architecture & Directory Layout

`unity-profiler` is organized as a modular Rust workspace designed around **universal device transport**, **independent profiler domains**, and **decoupled CLI / Web Workbench frontends**.

## Directory Structure

```text
unity-profiler/
├── Cargo.toml                         # Workspace manifest
├── ARCHITECTURE.md                    # Workspace architecture & extension guide
├── README.md                          # Quickstart, CLI reference & Web Workbench guide
│
├── crates/
│   ├── transport/                     # `profiler-transport`: Universal device discovery & wire capture
│   │   └── src/
│   │       ├── usb.rs                 # iOS `usbmuxd` + Android `adb` USB tunnel foundation
│   │       ├── discovery.rs           # LAN UDP multicast (`225.0.0.222`) & target endpoint discovery
│   │       ├── connection.rs          # `GeneralConnection` framing & bidirectional stream abstraction
│   │       └── unity/                 # Live Unity capture protocols (zero C# scripts on Development Builds)
│   │           ├── capture.rs         # Full Memory Snapshot (`.snap` v8–v19) capture
│   │           ├── native_stream.rs   # `MemorySnapshotProcess` stream deserializer
│   │           ├── object_memory.rs   # `ObjectMemory` ("Take Sample" `.omem` v3) capture
│   │           └── profiler.rs        # CPU Frame Profiler (`PD3U` `.raw`) block-aligned capture
│   │
│   ├── unity/                         # Unity Engine profiling formats & analysis engines
│   │   ├── snap-format/               # `unity-snap-format`: `.snap` v8–v19 binary container reader/writer
│   │   ├── analysis/                  # `unity-analysis`: Domain-separated `.raw` / `.omem` / `.snap` analysis & store
│   │   │   └── src/
│   │   │       ├── cpu/               # `.raw` (`PD3U`): frame quartiles, 1% Low, Jank, Flamegraph, Swimlanes, Sandwich
│   │   │       ├── omem/              # `.omem` (v3): 5 Canonical Roots, Orphans, Bundles, `Referenced By` retainers
│   │   │       ├── snap/              # `.snap`: unified Native+Managed graph, Dominator Tree, OQL, Waste, 64-bit MemMap
│   │   │       ├── compare/           # Dual-stream CPU diff, Memory A/B diff & `A -> B -> A'` scene unload leak check
│   │   │       └── store/             # Two-Tier Store (`.summary.json` + `blobs/`), historical trends & CI budget gate
│   │   └── asset-tracker/             # `unity-asset-tracker`: Causal asset lifetime ledger, release simulator & preload MiB·s
│   │
│   ├── platforms/                     # Reserved extension slots for native OS & third-party profilers
│   │   ├── ios/                       # iOS Instruments / MallocStackLogging / vmmap / MetricKit
│   │   ├── android/                   # Android Perfetto / Simpleperf / smaps / hprof
│   │   └── third_party/               # PerfDog / Tracy / RenderDoc adapters
│   │
│   ├── server/                        # `profiler-server`: Single-binary HTTP REST API + 4-Workspace Web UI
│   │   ├── assets/                    # Embedded SPA (`index.html`, `styles.css`, `app.js`)
│   │   └── src/lib.rs                 # LRU artifact cache, per-format analysis/capture/trend/gate endpoints
│   │
│   └── cli/                           # `unity-profiler`: Unified CLI binary, interactive REPL & terminal TUI
│
├── sdk/
│   └── unity/AssetLifetimeTracker/    # Zero-retention C# causal ledger & transport SDK (under sync-loading prerequisite)
│
├── captures/                          # Local real-device test captures (`.snap` / `.omem` / `.raw`, git-ignored)
└── refs/                              # Local reference packages & design docs (git-ignored)
```

## Core Design Principles

1. **Transport First (`crates/transport`)**: Device discovery and USB/LAN tunneling (`usbmuxd` on macOS/Linux/Windows for iOS, `adb` abstract sockets for Android, and UDP multicast for Wi-Fi) are decoupled from analysis formats so Unity, iOS, and Android capture modules share one connection layer.
2. **Independent Capture & Independent Analysis**: `.raw` (CPU frame streams), `.omem` (Unity Object samples), `.snap` (full VM + Managed heap dumps), and `.alt` (causal asset lifetime traces) have distinct capture/control protocols, tailored storage models, dedicated Web workspaces, and format-exclusive comparison & diagnostic rules.
3. **Two-Tier Permanent Summary Store**: Every ingested or live-captured file produces a compact Tier-1 `.summary.json` (`~3–50 KB`) stored permanently alongside content-addressed Tier-2 `blobs/<sha256>.<ext>` that can be pruned by retention policy while keeping historical trends and blame intact.
