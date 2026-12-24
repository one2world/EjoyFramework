# Netcode offline validation

The codec project source-links the new tick-input codec, bounded command inbox, and focused NUnit tests. The session runtime/test projects source-link the real opt-in server, budgeted Loopback, and Core/ECS dependencies; they do not replace ECS or logging with stubs or include the legacy receive-driven session classes.

Current inputs:
- `NetBitReader` / `NetBitWriter`.
- `TickInputFrameHeader`, expected context, error values and codec.
- Golden-byte, boundary, overlap, rejection-atomicity and allocation-detector tests.
- `TickCommandInbox` and a fixed-step owner flow fixture proving that admission itself does not advance simulation.

`EjoyFramework.Core.SessionSupport.csproj` source-links the real engine-independent Core plus the same-tree ECS project for the upcoming connected-session suite; it does not replace logging or ECS with test stubs. Core's existing warnings remain visible rather than being suppressed. Per-project intermediate/output directories prevent the adjacent projects from sharing restore assets.

## Status

The codec, inbox, budgeted Loopback and connected server received scoped C# and security static reviews. The server's sample interface mismatch and revocation-time disposal reentry were fixed and reverified. **No build or test execution has completed for these projects.** Runtime allocation behavior, coverage and Unity/IL2CPP compatibility remain unverified.

When execution resumes, run from the repository root and keep build reports, logs and any restore/cache outputs inside the project according to the workspace rules. The isolated .NET result is not a substitute for the Unity EditMode/PlayMode package suites.

Command admission is implemented as an independent inbox; the connected tick-authoritative profile is a separate opt-in path under review. Neither changes how the legacy `NetcodeServer` processes input.

Contracts: [NetcodeTickProtocol](../../docs/NetcodeTickProtocol.md), [TickCommandAdmission](../../docs/TickCommandAdmission.md), [TickAuthoritativeSession](../../docs/TickAuthoritativeSession.md).

## ECS prediction and replay

Run the [group sample](../../Samples~/EcsDemo/PredictionGroupScenario.cs), correction tests and hot-path benchmarks from the repository root.

```bash
dotnet test Tools~/Netcode/EjoyFramework.GamePlay.Netcode.Session.Tests.csproj -c Release --filter 'FullyQualifiedName~PredictionGroup' --logger 'console;verbosity=normal'
```

The two independent worlds run 100,000 ticks. Each predicts its own command and extrapolates the other runner. The harness periodically denies movement, drops about a quarter of snapshots and selects a delayed snapshot 1–31 ticks behind the head. The test requires nonzero replay, no unexpected resync and convergence on the final complete authority frame. This is a deterministic in-process simulation. Run the UDP process probe separately for transport validation.

The cost test warms 100 cycles and records 1,000 cycles of one forward tick, a full snapshot and eight replay ticks. The model stores integer position and speed per runner. It excludes physics, serialization, rendering and network IO. Timings are observations, not CI gates. Assert exact replay counts and zero measured thread allocations in the warm loop. On one macOS ARM64 .NET 8 Release run the p95 values for 8, 64 and 256 runners were 12.25, 52.79 and 190.33 microseconds. Input and state sample payloads were 9,216, 66,560 and 263,168 bytes respectively.

The CI workflow runs the session suite on Linux and the focused prediction tests on Windows and macOS. All three use the same expected state assertions. Cross-platform physics determinism requires separate game-level evidence.
