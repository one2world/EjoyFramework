# Platform & Third-Party Profiler Extensions (`crates/platforms/`)

`unity-profiler` adopts a layered workspace architecture so non-Unity native profilers and third-party performance formats can be added cleanly alongside `crates/unity/` while reusing `crates/transport/` (`usbmuxd` iOS USB, `adb` Android USB, TCP/LAN discovery), the Two-Tier Store, `crates/server/`, and `crates/cli/`.

## Planned Subdirectories

- **`ios/`**: Apple / iOS native profiling formats & instruments
  - `MallocStackLogging` / `vmmap` / `heap` / `leaks`
  - Xcode `.memgraph` & Instruments `.trace` / MetricKit payloads
  - Reuses `profiler_transport::usb` (`usbmuxd` socket & port tunneling)
- **`android/`**: Android native & system profiling formats
  - Perfetto `.pftrace` / `.perfetto-trace` SQL & protobuf slices
  - `simpleperf` CPU callstacks, `dumpsys meminfo` / `smaps_rollup`, ART `.hprof`
  - Reuses `profiler_transport::usb` (`adb` server protocol & abstract socket forwarding)
- **`third_party/`**: Cross-platform commercial & open-source profiler adapters
  - PerfDog frame/memory exports, Tracy, RenderDoc / GPU counters

## Integration Contract

When adding a new domain crate (e.g. `crates/platforms/ios/memgraph`):
1. Add the crate path to `[workspace.members]` and `[workspace.dependencies]` in the root `Cargo.toml`.
2. Keep format parsing & domain analysis self-contained inside that crate (zero coupling to Unity-specific types).
3. Register its summary payload variant in the Two-Tier Store (`ArtifactSummaryPayload`) and expose an independent workspace tab + `/api/<domain>/*` routes in `crates/server/`.
