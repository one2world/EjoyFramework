# Building and testing Framework

## Build content

1. Create an asset using **Create → EjoyFramework → Core → AssetBundle Build Config**. Set the application version, input folders, output directory and rules. Use a dedicated output directory because a clean build removes the platform subdirectory.
2. Open **EjoyFramework → Core → Resource → AssetBundle Builder**. Choose the configuration and the same target as the player. Enable `CopyToStreamingAssets` to ship a baseline.
3. In a project-owned Editor build entry point, call `EjoyFramework.Core.Unity.Editor.Resource.AssetBundleBuilder.BuildAll(config, target)` before Unity's `BuildPipeline.BuildPlayer`. Check the returned manifest and the player build report.
4. Generate MVVM accessors and other project bindings after changing their inputs. The generated module registrations contain static construction paths. Verify dynamically loaded game types in a stripped player. The package root linker descriptor alone does not prove that a particular build preserved a type.

## Runtime expectations

With baseline copying enabled, `Assets/StreamingAssets/AssetBundles/<platform>/` contains:

```
manifest.json                  ← runtime entry point (always loaded first)
<bundleName>.bundle            ← one file per AssetBundle
<bundleName>.bundle.manifest   ← Unity's per-bundle manifest (informational)
```

At startup, `ResourceComponent.InitializeAsync` looks for the manifest in this order:

1. `persistentDataPath/AssetBundles/<platform>/manifest.json` — for hot updates (PatchManager writes here)
2. `streamingAssetsPath/AssetBundles/<platform>/manifest.json` — shipped baseline

If neither exists when the effective mode is `AssetBundle`, the framework fails fast during initialization.

## Choosing the right ResourceMode

| Mode | When to use |
|---|---|
| `EditorSimulation` | Inspector default. AssetDatabase-backed loads for fast iteration. Cannot be used in player builds (auto-falls-back to `AssetBundle`). |
| `AssetBundle` | Set this when you want to test the actual shipping data path inside the Editor (after running Build AssetBundles). Forces the runtime to read from StreamingAssets exactly as the player will. |
| `Resources` | Reserved and unsupported. `ResourceComponent` rejects it during Awake and reports failure through `InitializeAsync`; it never selects an AssetBundle fallback. Use one of the supported modes above. |

Set the mode on the **Resource** sub-component of `EjoyFramework.Core.prefab`.

## Regression runs

Run from the package root using a licensed Unity editor with the target modules installed. Set `UNITY_EDITOR` to its executable. The test host references the working tree, so use an isolated checkout for CI.

```sh
pwsh -NoProfile -File Tools~/Repository/Test-Package.ps1
pwsh -NoProfile -File Tools~/Repository/Test-Unity.ps1
```

The Unity script runs EditMode, PlayMode and a separate explicit integration selection. It rejects failed, empty or missing reports. Logs and XML are under `Tests~/Unity/TestResults`. The EditMode performance fixture writes the TSV files in `TestResults/Benchmarks`. Compare release configuration, hardware, sample count and allocation units before drawing conclusions from timing differences.

The GitHub workflow runs standalone tests, PostgreSQL and SQLite integrations, UDP simulations and platform checks. Linux, Windows and macOS run the Core requirements, collision and explicit TCP loopback checks. The Windows run covers mandatory file locking. CoreCLR also checks that a borrowed blob string keeps its source alive through collection and that the source becomes collectible once the handle is gone. Unity uses conservative GC, so only the live-handle assertion runs there.

The Linux NSD check compiles the actual Android bridge against an installed Android SDK and substitutes a JVM context with no discovery service. To reproduce, run `bash Tools~/Netcode/test_nsd_unavailable.sh /path/to/android.jar` with a JDK on PATH. This covers missing-service handling only. Device discovery, permissions and announcing over a real LAN require separate testing.

The Unity-only asset scan and PlayMode tests require a licensed Editor. For input changes, repeat the input and touch fixtures in isolated projects with Active Input Handling set to Input Manager, Input System and Both. For the standalone macOS diagnostic Player, see the [runtime runner](../Tools~/Unity/RuntimeRunner/README.md).

The additional Unity job runs only on trusted main pushes when the repository variable `EJOY_UNITY_CI` equals `true`. Provide an isolated licensed runner with labels `self-hosted` and `unity`, PowerShell 7 and the `UNITY_EDITOR` environment variable. A skipped job provides no Unity evidence.

For extended coverage run the EditMode suite again with `EJOY_UNSAFE_STRING` defined in an isolated test project. Run `DownloadResponseTests` with loopback HTTP enabled only in that disposable host. Neither setting is needed by a consuming game. Do not add counts across these overlapping runs.

## Runtime contracts

- During shutdown a module may use dependencies whose shutdown has not completed. Creation and registration are closed until teardown finishes. Avoid caching references across sessions.
- An asset handle owns its completion independently of other loads of the same name. Bulk cancellation detaches the batch first. Cancelled streaming loads release their contents without overwriting saved state.
- `ConfigBlobComponent` gives publication rights to the latest load. Starting another load, unloading, destroying the component or successfully opening a replacement cancels pending work. Handle cancellation before reading the returned blob. A failed replacement leaves the current blob in place.
- Keep a blob owner alive through the final access to borrowed UTF-8 bytes. Never explicitly release a blob while a view is in use.
- For ballistic prediction pass the simulation tick rate to `new ProjectileReplicaSet(capacity, tickRate)` when it differs from the 60 Hz default. The comparison accounts for gravity through the impact tick, even if the snapshot retains the impact for longer. Vertical speed comparisons allow accumulated float rounding up to 0.01 units per second.
- The TCP transport limits active server connections to 256. Inbound reservations and outbound frames each have a 64 MiB global budget. One payload may contain at most 16 MiB. A saturated reliable writer disconnects its peer. `Send` copies the caller buffer and queues the write. Successful return does not acknowledge remote delivery.
- UDP broadcast attempts each connected peer independently. Use `TrySend` per connection when the application must observe backpressure. Chat profile changes consume the member's message rate budget.
- Each datagram relay link requires its own UDP endpoint. Bind a distinct socket per player on a dedicated server. A probe for another link on an occupied endpoint is discarded. Reopen a route after a failed authorization check.
- Datagram sends encountering temporary route loss remain subject to the existing retry and timeout policy. A discarded receive consumes one of the 256 poll slots. Configuration and unexpected socket failures remain visible.
- Active Input Handling selects the default input and UI adapters. Both selects the Input System. Explicit helper injection still takes precedence.
- `KillAll` detaches its current batch before invoking callbacks. Tweens added from completion callbacks survive until the next tick unless a later kill explicitly includes them.
