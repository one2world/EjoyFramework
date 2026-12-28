# Changelog

All notable changes to this package will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased — GameOperation runtime (breaking API change)

- Server queries now check UDP read readiness before creating an endpoint or receiving. Empty client and server polls avoid per-frame exceptions and allocations. Packet budgets and the challenge handshake are unchanged.

- Migrated Unity runtime async contracts to `GameOperation` and `GameOperation<T>`. Callers and implementations using the previous return types must recompile. See the [migration guide and measurements](docs/GameOperation.md).
- Added pooled single-consumer operations, frame waits, paired completion and single-consumer asset loading. Existing callback-only timer implementations remain compatible.
- Added an allocation and cancellation race probe and a Windows CI check for exclusive file access during configuration loading.
- Added isolated logical context for Unity requests, session-aware continuation dispatch, typed joins, races, cancellable waits, bounded background admission and async pool trimming.
- Added [cross-platform operation cost probes](docs/GameOperationCosts.md) and a signature migration table.
- Reduced .NET state-machine entry and resume costs while preserving ambient state. Short internal completion and async pool transitions now share a contention-aware gate. Added cross-thread context and concurrent pool trimming tests, plus a three-revision benchmark with AsyncLocal coverage.

- Cached the first idle asynchronous rental within its existing pool and added paired .NET performance checks against main for ten workloads.
- Resume shared .NET operations directly through their result, while keeping Unity and single-consumer runners pooled.

## [Unreleased]

### Lifecycle, transport and tooling

- Preserve saved cells on cancelled loads and release pending audio and entity requests once. Track concurrent data loads by handle.
- Keep live dependencies available during shutdown. Respect callback ownership during FSM destruction, scheduled task replacement, RPC timeouts, quest activation, guide steps and effect expiry.
- Correct paused movement, platform motion, ballistic confirmation, healing overflow, stale combat events and long time advances.
- Bound TCP admission and queue memory, move writes off the caller thread and isolate reconnect sessions. Skip saturated UDP peers during broadcast. Rate-limit profile updates and isolate relay probes.
- Validate tracked metadata and project inputs. Remove obsolete directory metadata, declare Unity module dependencies and avoid repeated code generation. See [verification and migration](docs/Build.md).

### Online sessions

- Fixed Android Player compilation of LanDiscovery by declaring the built-in Android JNI dependency in the Unity package.

- Added SQLite and PostgreSQL stores, migration tools, device renewal, identity binding, transactional asset grants, per-device delivery, typed Unity clients, roster properties, LAN hosting, match confirmation, recovery checkpoints, UDP rendezvous and staged configuration. See the [deployment guide](docs/OnlineDeployment.md).
- Migration impact: new mail claims credit server inventory. Remove duplicate grants from the game before enabling this host.

- Added revocable sessions, durable private rosters, party matchmaking, dedicated server leases and admission, replayable events, chat, match relay, live operations and native mobile LAN discovery. See [online platform](docs/OnlinePlatform.md).
- Added a standalone .NET 8 social and roster host, Unity HTTP roster adapter, room seat transfers, ordered room commands, IPv4 join codes and profile preferences. See [shared game services](docs/SharedGameServices.md).
- Added versioned party and room subscriptions, party ticket binding, a paginated room directory with a local adapter, and social service contracts with invitation transitions. See the [integration guide](docs/OnlineSessions.md).

### Resource lifecycle and content delivery

- Added hierarchical resource scopes, bundle leases, owner snapshots and awaitable release. Merged reads reserve references before delivering callbacks. Delayed unloads verify handle identity and generation.
- Added scene activation gating and serialized transitions through SceneSlot. A retired load cannot publish a successful scene selection.
- Added signed content catalogs, on-demand dependency resolution, version pins, atomic release selection, rollback and disk budgeting. See the [integration guide](docs/ResourceLifecycle.md).

### Migration (breaking changes)

- Update interface implementations and named arguments using the [API migration table](docs/DirectoryConventions.md#naming-migration). Frame callbacks use Unity time terminology. Gameplay durations, network timing and input frame limits now include their units.
- Replace `LeaderboardBoard`, `FrameWorkTimeSampler` and `ProcedureGraphViewer` with `LeaderboardModel`, `FrameWorkloadSampler` and `ProcedureBrowser`. Existing Unity components accept the previous serialized frame rate, time scale and frame delta field names.
- Implement `ISaveStorageHelper.DeleteSlot(int)` in place of `Delete(int)`. Both storage and `ISaveManager.DeleteSlot` return `SaveSlotDeleteResult`. Check for `Deleted`, `NotFound` or `Failed` to distinguish cleanup failures from missing saves.
- Use `ServerQueryClient.RequestServerInfo` to send a query and `TryGetLatestResult` to read the last successful response, which may predate the current request.

### Fixed

- `MatchmakerClient` distinguishes cancellation from timeout. Superseded requests return cancellation and cannot overwrite the current search or assignment.
- Framework shutdown stops the current update phase. Closing a timer manager from a callback also cancels pending callbacks.
- Pausing a repeating timer inside its callback stops catch-up. Resuming waits one full interval.
- Dispelled buffs stop dealing damage immediately. Large frames settle periodic effects due before expiry.
- Mobile bundle cache refresh handles same-size replacements and changes to asset mappings. Failed file replacement preserves the previous file.
- UI form ID generation handles C# keywords, name collisions and multiline group names.

### Changed

- A repeating timer dispatches up to 1,024 callbacks per update and carries outstanding time forward.
- The procedure viewer lists concrete types and opens matching scripts. It no longer reports transition results without analyzing source.
- The three-process UDP probe supports macOS via a process-scoped socket audit.

## [3.0.0] - 2026-12-10

This is a **major** release: public interfaces gained members and the legacy DataTable stack was removed.
See *Migration* below before upgrading.

### Migration (breaking changes)

- **DataTable removed.** `IDataTableManager`, `DataTableComponent`, `DefaultDataTableHelper`, `DataTableInspector`
  and `DataRowGenerator` are gone. Export tables with `ConfigExporter` (CSV/TAB), compile them to `.ejcb` with
  `ConfigBlobCompiler`, and read them through `ConfigBlobComponent` (`GameEntry.ConfigBlob`) and the generated
  strongly typed readers.
- **`INetTransport`** gained `LastDisconnectReason` and `event Action<int, NetDisconnectReason> OnClientDisconnectedWithReason`.
  Custom transports and test doubles must implement both (raise the reason event before `OnClientDisconnected`).
- **`INetcodeClient`** gained `LastDisconnectReason` and `OnDisconnectedWithReason`.
- **`IInputManager`** gained `SetDefaultBinding`, `GetAllBindings`, `ResetBinding`, `ResetToDefaults`,
  `TryCaptureTriggeredKey`, `TryFindConflict`, `ExportBindingsText` and `ImportBindingsText`. `ClearBindings` now
  also clears recorded defaults. `BindingKind` values are now explicit (`Button = 0`, `Axis = 1`, `CompositeAxis = 2`).
  When player bindings may be imported before defaults are registered, register defaults with
  `SetDefaultBinding(action, binding, applyIfUnbound: true)`; `SetBinding` overwrites the current binding.
- **Static physics history** accepts up to 65,535 colliders (was 4,096).

### Added

- UI production workflow: `UIFormBindingManifest` (+ editor), non-destructive `UIFormCodeGenerator` partial-class
  generation, `UIFormCatalog`, `RecyclableListBinder`, `BinderBaseEditor`, offline `UIBindingIntegrityRule`.
- `TMPInputFieldBinder` (TwoWay, `UpdateOnEndEdit`) and `TMPDropdownBinder` (TwoWay index + `OptionsPropertyPath`
  options from `IReadOnlyList<string>` / `ObservableList<string>`).
- `AssetRef<T>`, `AssetLease<T>`, `ResourceAsyncExtensions`, `AssetRefPropertyDrawer`, resource diagnostics observer.
- `ConfigBlobComponent`, `ConfigBlobCompiler`, unified `ConfigExporter`, `ConfigTableInspector`.
- `SoundEventAsset`, `UILocalizedText`, `ProcedureComponentEditor`, setup-menu presets; `SkillSetAsset`/`BuffSetAsset`
  moved to Runtime `GamePlay.Unity`.
- Sound: 3D `MinDistance` / rolloff mode, `UpdateSoundPosition`, preloaded `PlaySoundClip`.
- Netcode: UDP RTT / jitter / loss / throughput stats (`INetDiagnosticsTransport`), baseline delta snapshot codec (EJCD),
  `NetDisconnectReason` (`LocalRequest`, `ConnectTimeout`, `KeepAliveTimeout`, `RemoteClosed`, `ProtocolMismatch`,
  `TransportError`).
- Matchmaking (`ServerQueryServer`/`ServerQueryClient`, `MatchmakerClient`) and chat (`AuthoritativeChatRouter`,
  `SessionChatClient`).
- Debugger: zero-reflection `ConfigVarRegistry` and `CommandConsole`.
- Input: `InputBinding.CompositeAxis`, interactive key capture (`IRebindableInputHelper`), conflict detection,
  default reset, single-line `user.cfg`-safe binding export/import.
- Combat & 3C: `KinematicMoverComponent` historical capture, `PooledRagdollComponent`, `FirstPersonCameraRig`,
  `SpectatorCameraController`, `WorldToScreenIndicatorProjector`; shared-mesh de-duplication in
  `StaticPhysicsHistoricalQuery`.
- Animation: `DeterministicCharacterPoseSampler` (PlayableGraph, 8/4-way locomotion, aim pitch, AvatarMask upper body),
  `ProceduralSkeletonDeformer` (TranslateScale / unclamped Twist / Fan), `TwoBoneIkAndFootGroundingSolver`
  (analytic two-bone IK, clavicle reach, foot grounding, landing squash), `TurnBankingFilter`.
- Pools: `PooledVfxDirector`, ring-buffer `SurfaceDecalPool`.
- Quality: `VSyncCount`, `AntiAliasing`, `AnisotropicMode` knobs and `UnityQualityApplier.SetDisplayMode`.
- CoreCLR harness `Tools~/Core/EjoyFramework.Core.Requirements.Tests.csproj` (run in CI).

### Changed

- **Display quality knobs are opt-in.** `QualityComponent` applies VSync / MSAA / anisotropic filtering only when
  `ApplyDisplayKnobs` is enabled (default off), so upgrading never overrides existing `QualitySettings`.
- **FBX skeleton-deformer importer is opt-in.** Define `EJOY_SKELETON_DEFORMER_IMPORTER` to enable
  `ProceduralSkeletonFbxPostprocessor` (a package-wide model postprocessor would otherwise force a full model reimport on
  install/upgrade). It reads `ejoy_skeletonDeformer`; the legacy `skeletonDeformer` / `sampleGame_compData` aliases
  additionally require `EJOY_SKELETON_DEFORMER_IMPORT_LEGACY_PROPS` so FPSSample projects are not double-processed.
- `ImportBindingsText` never records imported values as defaults; `GetAllBindings` returns a read-only view.
- `TcpNetTransport` reports non-socket connect failures as `TransportError` (socket failures remain `ConnectTimeout`).
- Replaced deprecated `FindFirstObjectByType` / `FindObjectsSortMode` usages and removed dead pre-2020.2
  `UnityWebRequest` branches.

### Fixed

- Two-bone IK did not bend a perfectly straight limb without a pole (e.g. T-pose arms): the fallback bend axis could be
  parallel to the limb. The fallback now uses the target plane or the most orthogonal joint axis.
- UDP clients could be disconnected with `ProtocolMismatch` by a spoofed packet; the mismatch must now echo the
  session nonce.
- `TMPDropdownBinder` left the ViewModel with an out-of-range index after options shrank, and did not subscribe to
  options changes when `OptionsPropertyPath` was set after binding.
- `TurnBankingFilter` accumulated lean every frame on bones not rewritten by an Animator.
- `PooledRagdollComponent` reported `Inactive` while rigidbodies were still dynamic when `Awake` had not run.
- `UILocalizedText` instances that never received `OnEnable` missed language-change notifications; destroyed
  instances are pruned.
- Zero-radius static history queries scan only solid colliders with a cached-bounds reject instead of every collider.


### Fixed - Outstanding movement and collision review findings

- Preserve inactive/disabled character state when teleporting pooled characters; tick movement
  retains its active-controller requirement (PR #7).
- Require fresh projectile positions to match their launch start. Retire flight before coordinates,
  velocity or sweep distance exceed the supported range, without publishing invalid replica state (PR #13).
- Detect zero-radius containment in registered solid primitives/convex meshes and include epoch
  in static geometry validation caching (PR #15). Non-convex mesh interiors remain surface-only.
- Unity regression tests for teleport, point containment and epoch resets are added but have not
  been executed on this host; CoreCLR checks do not establish Unity physics or Player acceptance.

### Fixed - Consumer resource, entity and Unity compatibility issues

- Entity groups use exclusive instance pools: simultaneous entities using the same prefab own
  distinct handles, and only hidden instances are reused (#17).
- `ResourceComponent` rejects the unsupported `Resources` mode before configuring the manager;
  `InitializeAsync` reports the unsupported mode rather than selecting an AssetBundle loader (#16).
- Static physics history indexes registered Collider objects directly, removing the two
  `GetInstanceID()` calls that fail compilation in Unity 6000.6+ (#3).
- Added shared entity lifecycle regressions and a standalone CoreCLR test project in CI, plus
  Unity EditMode tests for mode rejection and static collider registration identity.

The M2/M3/M4 development changes below have received scoped static reviews, but the combined package
has not yet been compiled or exercised in Unity. Historical CoreCLR results for an earlier M2 revision
are not validation of this integrated version; target-runtime allocations and coverage remain unmeasured.

### Added - Allocation-free collections and struct event channels

- Added `RingBuffer<T>`, `Deque<T>`, `BitSet` and `SlotMap<T>` (with generational `SlotHandle`) under
  `Runtime/Core/Collections/` in the `EjoyFramework.Core` namespace. All use struct enumerators and target
  allocation-free steady-state operation. `RingBuffer<T>` addresses elements by wrap-safe sequence numbers for tick history.
- Added `EventChannel<T>` for struct events passed by `in`, and `IEventManager.GetChannel<T>()` /
  `EventComponent.GetChannel<T>()`. The event manager dispatches queued channel events every frame and
  closes the channels on shutdown.

### Added - ECS simulation and prediction foundations

- Added fixed-tick time, phased simulation, per-tick capture, and explicitly eligible value-only replay.
  Replay preserves the real clock, rejects structural changes, and faults on cross-group command leakage.
- Added idempotent two-stage despawn, struct query visitors, capacity reservation, indexed component-type
  lookup, membership lifetimes, and sparse entity partitions with reserved ownership keys.
- Added frozen replication schemas, owned authoritative baselines, interpolation/prediction histories,
  exact-tick verification, and prevalidated single-/two-component state restoration.
- Added the generation-owned ECS streaming decorator: shared creation/despawn-request budgets, physical
  cleanup before IO unload, and persistence-aware cancellation/failure handling. It requires exactly-once IO callbacks.
- Added a closed two-component correction sample with exact recorded inputs and explicit recovery gating.
  It is not a general multi-entity rollback coordinator or a network/session implementation.

### Added - Offline tick-input protocol

- Added caller-buffer bit readers/writers with explicit LSB-first ordering, bounded cursors and canonical padding.
- Added the versioned 32-byte EJTI command-frame header and codec, exact context/length checks, and
  failure-atomic encode/decode with supported payload overlap.
- Added a bounded peer-owned `TickCommandInbox` with exact tagged tick slots, semantic decoding,
  first-valid-wins admission, and separate simulation/completed-command accounting. Admission has no
  simulation callback or client-controlled duration; authenticated routing and ingress budgets remain owner responsibilities.
- Added a narrow source-linked Netcode codec/admission test project. These independent layers do not
  switch legacy sessions, authenticate peers, drive simulation from receipt, or implement a transport.

### Changed

- ECS `ISystem.Update` now receives `in EcsTime`. The Unity driver registers systems through `Loop`,
  accumulates fixed ticks from Update, and maps legacy FixedUpdate configuration to that path.
- Command-buffer destruction now requests despawn. Default queries hide requested entities before
  physical removal; standalone groups flush after successful dispatch, loops run bounded cleanup batches.
- `EjoyFramework.Core` now references `EjoyFramework.Core.Ecs` for the streaming bridge. The ECS assembly
  itself retains zero assembly references. Host projects with copied ECS samples must migrate their copies.

- `EventPool` now locks its subscription table, so `Subscribe`, `Unsubscribe`, `TryUnsubscribe`, `Check`,
  `Count` and `SetDefaultHandler` are safe from any thread. `Update` rejects concurrent and re-entrant calls.
  After shutdown, `Fire` releases its arguments immediately and `Unsubscribe` no longer throws.
  `Subscribe` and `SetDefaultHandler` ignore late registrations under the subscription lock, including
  workers waiting across shutdown; `Subscribe(null)` still throws.
- `RingBuffer` and `Deque` physical indexing avoids integer overflow at large valid capacities.
- `IEventManager` gained the `GetChannel<T>()` member. Custom implementations of the interface must add it.
- Moved `BinaryHeap`, `NoAllocSort`, `GameLinkedList` and `MultiDictionary` into `Runtime/Core/Collections/`.
  Their namespace and Unity GUIDs are unchanged.
- Removed the redundant package prefix from Runtime, Editor and Tests layer directories
  (for example, `Runtime/Core`). Namespace and assembly names and Unity GUIDs are preserved;
  source paths, test fixtures, standalone tools and current documentation follow the new layout.

## [2.1.0] - 2026-08-23

### Added - Runtime performance counters

- Added allocation-free duration and integral value counters under
  `EjoyFramework.Core.Performance`, with value-type measurement scopes and snapshots.

### Fixed

- Fixed `ProcedureComponent.Start` so Unity recognizes and resumes its coroutine in
  Editor, Player, and headless batch mode.
- Configured `DataTableComponent` during `Awake`, before the framework composition-root
  validation runs.

## [2.0.0] - 2026-08-22

### Added — Typed UI routing and binary save codecs

- Added strongly typed `ScreenRoute<TViewModel, TArguments>` and
  `DialogRoute<TViewModel, TArguments, TResult>` contracts. Routed MVVM no longer transports
  arguments or view models through `object userData`, and dialog completion uses allocation-light
  value handles instead of `Task` / `TaskCompletionSource`.
- Added deterministic UI stack synchronization for Back, modal, external close, loaded-close, and
  loading-cancel paths. `UIStack.StackEntry` is now a value snapshot and per-open callback closures
  were removed.
- Added pluggable binary `ISaveCodec` payload serialization with Newtonsoft JSON dictionary support,
  while retaining legacy ESV1 save migration compatibility.
- Added resource batch/cache handles, config blobs, generated helper factories, object tracking,
  zero-GC text helpers, and expanded architecture/performance validation tests.

### Changed — Assembly and lifecycle contracts

- Unity-dependent production assemblies now use the `.Unity` marker; engine-agnostic assemblies no
  longer reference Unity assemblies.
- UI routes are available for registration during `Awake`, while navigation is explicitly gated
  until UI groups and helpers become ready in `Start`.
- Component lookup now separates optional `TryGet` semantics from required dependency resolution.

### Changed — Core renamed to `EjoyFramework.Core`

- The core assembly + folder + root/module namespaces were renamed `EjoyFramework` →
  `EjoyFramework.Core`. Consumers now use `using EjoyFramework.Core;`. **Breaking** for any
  external code referencing the `EjoyFramework` assembly/namespace.
- The core's Unity and Editor satellites were nested under `.Core` for consistency with the
  GamePlay layer: assembly+folder+namespace `EjoyFramework.Unity` (ns `EjoyFramework.Runtime`)
  → `EjoyFramework.Core.Unity`, and `EjoyFramework.Editor` (ns `EjoyFramework.EditorTools`)
  → `EjoyFramework.Core.Unity.Editor`. The family is now uniform:
  `Core` / `Core.Unity` / `Core.Editor` ‖ `GamePlay` / `GamePlay.Unity` / `GamePlay.Editor`.
  (`UIComponentEditor` qualifies `UnityEditor.Editor` to avoid the namespace/type clash.)

### Changed — Architecture: GamePlay parity + Core↔GamePlay layering

- **Battle moved out of core.** `Skill`/`Buff`/`IBattleEntity` (Skill+Buff+DamageCalculator) moved from
  `EjoyFramework` into `EjoyFramework.GamePlay.Battle` — it is game logic, not engine-agnostic
  infrastructure. Still reachable via `Framework.GetModule<ISkillManager>()`/`<IBuffManager>()`.
- **GamePlay managers reachable via `Framework.GetModule<>()`.** All 19 singleton-manager GamePlay
  systems (Tweening, Abilities, AntiCheat, Atmosphere, Chat, CloudSave, Crafting, Experiments,
  Factions, Guide, Items, Matchmaking, Music, Netcode, Quest, TouchInput, Units, Worldmap, Activities)
  are now `FrameworkModule`s with `IXxx` interfaces — parity with core. Constructor dependencies became
  `SetXxx(...)` setter injection; backend-required ones (Chat/CloudSave/Matchmaking) use the
  helper-injection contract. Value/algorithm types stay POCO.
- **Enforced one-way layering** `Core ← GamePlay`: GamePlay references `EjoyFramework`; core and its
  Test/Unity/Editor satellites reference nothing in GamePlay. Battle tests moved to
  `EjoyFramework.GamePlay.Tests`, the Skill/Buff editor window to `EjoyFramework.GamePlay.Unity.Editor`.

### Added — Live-Ops & Platform modules (11)

- Time: server-anchored corrected clock (Unix-ms anchor + local monotonic delta), tamper-resistant
- Timer: centralized delay / repeat / end-of-frame scheduling driven by framework Update
- Http: HTTP manager (BaseUrl + default headers + retry) over an injectable `IHttpClient`
- RemoteConfig: typed remote-config values with local defaults + injectable provider
- Purchase: IAP purchase flow + product catalog + optional server-side receipt validation
- Notification: local + remote push scheduling over an injectable platform
- Analytics: unified event/property funnel over an injectable `IAnalyticsBackend`
- Diagnostics: crash reporting + log sinks / remote logging
- RedDot: red-dot (message-badge) tree with parent propagation
- Performance: FPS/memory sampling surfaced in the Debugger profiler tab
- Serialization: `ByteBuffer` + binary/deep-copy contracts (impls generated by Editor codegen)

### Added — GamePlay layer (`EjoyFramework.GamePlay`, 31 systems)

- New engine-agnostic gameplay layer (`Runtime/EjoyFramework.GamePlay/`) with 31 cross-genre
  systems plus a shared `Core` (GameMath) directory: Abilities, Activities, AntiCheat,
  Atmosphere, Attributes, Battle, Chat, CloudSave, Crafting, Dialogue, Experiments, Factions,
  Guide, Items, Leaderboard, Loot, Mail, Matchmaking, Music, Netcode, Pathfinding, Production,
  Quest, Sequencing, Social, Targeting, Tech, TouchInput, Tweening, Units, Worldmap
- Unity adapters (`Runtime/EjoyFramework.GamePlay.Unity/`) for 7 systems: Abilities, Music,
  Netcode, TouchInput, Tweening, Units, Worldmap
- `EjoyFramework.GamePlay.Tests` EditMode assembly covering the gameplay systems

### Changed

- Test totals recomputed from the source tree (see Tests below)

## [1.0.0] - 2026-05-18

Initial UPM packaging release. Code was previously hosted under `Assets/EjoyFramework*`
and is now relocated to `Packages/com.ejoy.framework/` standard layout.

### Added — Core (Phase 0-11)

- 17 core managers: Event / Fsm / Procedure / Coroutine / ObjectPool / Resource /
  Entity / UI / Sound / Scene / Config / Localization / DataTable / DataNode /
  Setting / Network / Debugger
- AssetBundle pipeline with manifest, ref counting, dependency resolution,
  concurrent request coalescing
- IAssetLoadHandle state machine for cancellable loads
- BaseComponent drives `Framework.Update` from MonoBehaviour
- DebuggerComponent F1-toggle IMGUI with 9 built-in windows

### Added — Expansion (Phase 12-23, 8 modules)

- Patch: hot-update via manifest diff + serial download + md5 verify
- Save: multi-slot + AES-256-CBC + CRC32 envelope + version migration chain
- Streaming: world chunk loader with LoadRadius/UnloadRadius hysteresis + LOD
- Input: action-binding abstraction + InputContext stack
- AI: BehaviorTree with Sequence/Selector/Inverter/Condition/Action + typed Blackboard
- Battle: SkillManager (cooldown + cast events) + BuffManager (DOT/HOT/stacking)
  + DefaultDamageCalculator
- Security: SecureInt/SecureFloat (XOR memory cipher), MessageReplayDetector
  (sliding window), IntegrityCheck (CRC32 IEEE)
- Navigation: grid/path navigation manager (INavigationManager / NavigationManager)
- Network application layer: PacketRegistry, RpcManager, AesPacketCrypto
  (AES-256-CBC + HMAC-SHA256 constant-time MAC)
- Localization extensions: PluralRules, positional/named formatting
- Config toolchain (Editor): CsvParser, ConfigTableSchema, DataRowGenerator,
  ConfigValidator, one-click ConfigExporter
- Performance: PerformanceCollector ring buffer + Debugger profiler tab + CSV export

### Tests

Current counts (recomputed from the source tree):

- `EjoyFramework.Tests` (core EditMode): 549 — 536 `[Test]` + 13 `[TestCase]`
- `EjoyFramework.GamePlay.Tests` (EditMode): 1253 — 1230 `[Test]` + 23 `[TestCase]`
- `EjoyFramework.Tests.PlayMode` (PlayMode): 15 `[UnityTest]`
- 1817 test methods / cases total
