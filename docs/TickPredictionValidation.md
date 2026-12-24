# Fixed-tick prediction coordinator

## 发送缺口和异步恢复

每次发送前调用 `client.GetSendRange(lastSent, redundancy, out first, out last)`。Empty 无可发输入。Ready 时按闭区间发送，传输成功后更新 lastSent。HistoryGap 表示至少一个未发送、未确认的命令已被淘汰，此时区间仅供诊断。旧 TryGetSendRange 对 Empty 和 HistoryGap 均返回 false。

发出完整基线请求时保存 `var request = client.BeginRecovery(expectedEpoch);`。响应回到模拟线程时，使用响应携带的原始 epoch，单实体调用 `client.TryReset(request, epoch, tick, state)`。组模式先检查 request.IsCurrent，避免旧响应占用快照写入器，再 BeginSnapshot、Set 全部成员并调用 `snapshot.TryReset(request)`。更新的请求、已接受的权威帧、显式重置或释放都使旧请求失效。同纪元基线不得早于最后接受的权威帧。连接切换时同步开启新请求或释放旧协调器。epoch 是身份标识，允许显式 Reset 回放旧录像。

Reconcile 先检查纪元、ACK、快照完整性和精确预测状态。状态匹配只推进确认，缺少重放专用样本或预算不足不会触发重同步。失配仍要预检命令、依赖、硬上限与时间预算。

## 多实体预测回滚接入

适用于服务端权威状态同步。每个客户端按固定 Tick 预测，收到已验证的权威快照后恢复关联状态，再按原始输入重放。客户端无需持有地图中所有实体。代码位于 `EjoyFramework.GamePlay.Netcode.Prediction`，组件实现 `EjoyFramework.Core.Ecs.IPredicted<T>`。

| 选择 | 用途 | 状态边界 |
| --- | --- | --- |
| 默认构造 | 单角色移动 | 一个实体，一个完整状态和一份命令 |
| PredictionScopeMode.Group | 玩家、武器、投射物或载具 | 显式注册的实体组件。系统只更新组内状态 |
| PredictionScopeMode.FixedWorld | 独立竞技模拟世界 | 检查全部实体均已注册。每个可变组件仍需显式登记 |

一个预测范围只驱动一个时钟。根实体保存命令，联合输入可定义为一个 unmanaged 值。避免在同一 World 中交错驱动多个会话。根历史按实体索引分配，建议优先创建根实体。附加组件按已注册的实体和组件对分配。

### P0 · 绑定状态并接收完整快照

先在 World 创建实体，挂载命令和所有组件。以下使用游戏自定义的 Input、Motor 和 Ammo，后两者实现 IPredicted。注册留在初始化阶段。示例中的数据已由游戏按场次、实体稳定 ID、生命周期与协议版本完成校验。

```csharp
var client = new TickPredictionCoordinator<Input, Motor>(
    world, player, PredictionScopeMode.Group, tickRate: 60,
    historyCapacity: 128, maxReplayTicks: 32, historyByteLimit: 4 * 1024 * 1024);

var ammo = client.TrackComponent<Ammo>(weapon);
var rng = client.TrackComponent<PredictionRandom>(player);
var slot = client.TrackComponent<PredictedLifetime>(projectile);
var platform = new ReplayHistory<PlatformPose>(128);
client.RequireHistory(platform);
client.AddSimulation(new MovementSystem(platform));
client.AddSimulation(new WeaponSystem());
client.AddForwardOnly(new EffectsSystem());

var initial = client.BeginSnapshot(epoch, tick, tick, motorState);
initial.Set(ammo, ammoState);
initial.Set(rng, randomState);
initial.Set(slot, lifetimeState);
initial.Reset();
platform.Reset(epoch, tick + 1);
```

每个正向 Tick 前调用 `platform.Record(epoch, nextTick, pose)`，再执行 `client.Predict(input)`。重放系统通过 `platform.Read(epoch, time.Tick)` 获取当时的碰撞代理。静态地图可复用。复杂刚体、原生控制器和碰撞查询实现由项目提供。每次模拟前从值状态恢复原生姿态。

```csharp
var frame = client.BeginSnapshot(epoch, serverTick, resolvedInputTick, motorState);
frame.Set(ammo, ammoState);
frame.Set(rng, randomState);
frame.Set(slot, lifetimeState);
var result = frame.Reconcile();
if (result.Outcome == PredictionCorrectionOutcome.ResyncRequired)
    RequestFullSnapshot(result.Reason);
```

- 每次 BeginSnapshot 只保留一个写入器。新写入器会使旧写入器失效。跨会话、重复写入、漏组件和不完整基线会被拒绝。提交前不要混用不同收到的快照。
- 权威比较按根状态和注册顺序进行。任一组件失配时，所有已登记状态一起恢复，重放到原预测头。预检失败保持模拟状态和输入确认进度。发生执行异常后用可信完整基线 Reset，组件被真正移除或替换后重建会话。
- 动态对象使用预创建槽。Spawn 使用跨重放稳定且唯一的生成 ID，并初始化全部载荷。Despawn 校验 ID。系统跳过非活动槽。位置、速度等载荷要另行登记。重放仍禁止真实结构变更。切勿重放扣款、发包或永久写入。
- PredictionRandom 的 State 进入快照，随机调用顺序和系统顺序保持稳定。指针、World 本地实体句柄、引用和引擎对象不属于可移植的网络状态。
- IReplayDependency.Contains 必须无副作用。对外部样本缺失的正向帧应先等待或重新同步。重放历史缺失返回 DependencyUnavailable。

### P1 · 网络、所有权与表现

1. 每个连接新建 PredictionTiming，向 Observe 提供同一时基的服务端秒数、本地接收时间、RTT 秒数和 0 到 1 的丢包率。按 tickRate 和 ticksPerSnapshot 配置。将结果交给 PlanFrame，按 SampleTick 消费新输入。用 RedundancyTicks 调用 GetSendRange，远端插值用 RenderTime。实际发送仍由协议层完成。
2. SetReplayBudget(milliseconds, initialTickMs) 在恢复前估算时间。超过软预算要求重同步。已开始的重放会完整执行，实际超支计入 BudgetOverruns。maxReplayTicks 仍为硬上限。
3. 将 PredictionOwnership 注册到槽，按权威 Revision、Visible 和 OwnerId 选择本地模拟。业务系统在每个 Tick 通过 CanPredict 判断。接收端先验证名单和版本。跨范围切换用新 epoch 和完整基线，旧输入不能带入。专服仍需独立授权。
4. 每个表现对象单独使用 PredictionSmoother，在校正前后保存头部状态并调用 Correct，再逐帧 Render。传送及换代时 Clear。表现平滑不写入 World。
5. 在最终模拟头确定后调用 PredictedEventLedger.Follow，消费返回的撤销记录。再用 Predict 和完整的 ResolveWindow 处理当代事件。关闭会话时 Close 并释放表现对象。生成 ID 必须在作用域中唯一，旧生命周期不能复用。
6. Unity 主线程每帧可调用 PredictionProfiler.Publish(client)。启用 Profiler 时，使用 MetadataId 与标记 1 读取三个 Int64，依次为累计重放 Tick、累计纠正次数、最近一次校正纳秒。LastMismatchTick、LastMismatchEntity、LastMismatchComponent 定位最近一次校正的首个分歧。

### P2 · 内存、诊断与复验

- HistoryBytes 限定输入、根快照和登记组件历史数组的有效载荷。对象头、索引、权威基线、外部历史及诊断录制单独计费。historyByteLimit 注册前拒绝超限。
- 高频状态用 TrackComponent。低频状态可用 TrackChanges<T>(entity, changeCapacity)，要求 IEquatable<T> 对所有参与模拟的字段精确相等。变化点被覆盖后，早于最老变化点的快照要求重同步。不要把预测容差当作精确相等。
- 可选 JobUtility.ComparePrediction 并行标记量化后 uint 字段差异。输入与输出等长，完成 Job 后读取结果。只比较规范化值，避免直接比较浮点内存和结构体填充字节。
- 在无表现系统的诊断会话从完整基线创建 TickPredictionCoordinator<TCommand,TState>.Recording。每次 Predict 后、确认前 Capture，期间不要插入权威校正。恢复同一基线和外部历史后调用 Replay。首次差异通过 FirstMismatchTick、Target 和 Component 返回。录制保存在内存，按组件 VerifyPrediction 规则检查。需要逐位一致时提供严格比较器。
- 离开时先停止回调，Dispose 会话，再释放 World。重连后重设时钟样本和碰撞历史，拒绝旧 epoch。当前支持固定拓扑的值状态恢复。任意结构变更、整个 Unity 物理场景快照、跨平台浮点锁步均不在保证范围内。

[多人示例](../Samples~/EcsDemo/PredictionGroupScenario.cs)和[可执行测试](../Tools~/Netcode/PredictionGroupScenarioTests.cs)演示两个客户端独立模拟、快照乱序和纠正。运行命令见 [Netcode 测试说明](../Tools~/Netcode/README.md)。

## Single-entity profile

`TickPredictionCoordinator<TCommand,TState>` is a reusable engine-independent profile for one locally controlled entity whose complete mutable prediction state is one unmanaged `IPredicted<TState>` component. It owns its EcsLoop/TickClock, fixed-capacity RingBuffer input timeline, PredictionHistoryStore and AuthoritativeBaselineStore. It borrows the World/entity and systems, seals system configuration after admission, and detects component membership/scope changes. It does not copy the ECS sample into a game, implement socket logic, or pretend to roll back an entire physics world.

Contract:

- Admit a complete, nonzero-tick authoritative state with explicit `Reset(epoch,tick,state)`. Reconnect must preserve the new epoch; queued old messages remain old. Reset clears all old inputs/history and clock fraction. Session authentication and complete frame/schema validation precede this API.
- `TryGetSendRange(lastSentTick,redundancyTicks,...)` succeeds only for Ready and includes every new command plus the retained, unacknowledged redundant tail. A catch-up batch cannot skip its earliest new commands by selecting only relative to the new prediction head.
- `Predict(command)` records one input and runs exactly one fixed tick. A command is immutable once recorded. Game fields should already be in their wire-quantized form. An independent render cadence cannot change the tick delta.
- `Reconcile(epoch,tick,ack,state)` validates epoch, monotonic snapshot and resolved-input acknowledgement. A transport receipt is not a simulated input acknowledgement. Old/duplicate frames leave state/ack unchanged; wrong epoch cannot cross into a new history.
- Before correction, require the exact historical state, every exact input in `(tick,currentTick]`, and a bounded replay range. A gap/eviction/ahead-authority returns ResyncRequired without changing World, clock, histories or ack. There is no nearby-state fallback or substitution of current input for lost input.
- A component supplies deterministic value-only tolerance. Mismatch restores the authority anchor, truncates/rebuilds prediction history and invokes EcsLoop.Replay to the unchanged current tick. Replay time is explicit IsReplay=true. Forward-only effect systems are skipped. Structural replay is already prohibited by EcsLoop; purity of arbitrary IO/native handles remains a caller contract.
- Once mutation begins, exceptions retain the original exception and fault further execution until a complete explicit Reset. This is not transactional rollback of external side effects. Recreate after entity/component membership changes.
- `PredictionPresentationOffset` preserves render continuity across corrections, then exponentially decays an offset by a supplied half-life. It never blends authoritative simulation state or changes replay results.

The deterministic .NET/Unity tests assert corrected values and history anchors, exact replay counts, forward effect counts, tolerance, duplicate/reorder/epoch rejection, history eviction and explicit resync, replay budget, authority-ahead rejection, invalid ACK, reentry, component lifetime, exception recovery and presentation continuity. Warm generic simulation plus corrections allocates zero managed bytes in the bounded test (not a whole Unity/game performance guarantee).

Independent consumer fault injection adds a 0.9-second client-command blackout and delayed server data by 1.7 seconds, in addition to packet loss, reordering and duplicates. This forces observable input divergence and state-history eviction. The consumer must show actual corrected anchors/replay, fresh-authority resync, resumed prediction, remote-only interpolation and forward-only effect counts. Missing histories are never manufactured in game code.

## Predicted presentation events

`PredictedEventLedger` owns bounded pending event identity `(epoch, owner, lifetime, tick, channel, ordinal)` independently of replayable simulation. A new prediction starts presentation once; complete authoritative inclusive windows confirm it or return rejection transitions. Missing older coverage returns `HistoryExpired`, not a false rejection. Reordered and overlapping windows cannot repeat resolved events. `Close` retracts pending effects on disconnect; `Reset` requires a different scope and optionally seeds a baseline tick to suppress historic effects for a late joiner.

Callers provide the COMPLETE event set in each interval, not only the latest event. Caller buffers must hold pending count plus authoritative event count; malformed input validates before state mutation. Capacity overflow is explicit and must trigger caller resync/backpressure. Scope uniqueness is the session/lifetime owner's responsibility. The ledger does not rewind audio, apply damage, load assets or guarantee durable delivery beyond the retained window; consumers reclaim active speculative effects and separately choose visual expiry. Warm prediction/resolution allocates zero managed bytes; no whole-client allocation claim.

### Same-endpoint reconnect after a lost disconnect

The EjoyArena two-round weapon regression exposed a race: a dropped UDP Bye left the server's old endpoint/nonce alive for the same timeout used by the new client handshake. Rejecting every new nonce at that endpoint could time out the new client before the old server peer expired.

The server now permits one pending replacement handshake per endpoint, bounded by twice the peer budget overall. A Hello alone cannot evict or refresh the old peer. Only a Confirm carrying the fresh server challenge token replaces the old session, dispatching disconnect before connect. Old nonce/token traffic cannot close the replacement. These tokens reject stale traffic; they do not authenticate users.

`LostByeAllowsSameEndpointReconnectOnlyAfterFreshChallengeConfirmation` fails against the prior implementation and passes with this change, including a full one-peer server, lost Bye, delayed old Bye, and replayed old Hello/Confirm. The process probe supports `--drop-disconnects` to deterministically lose every Bye during real-player reconnect validation.

The forced-Bye player run then exposed a second framework boundary issue: `TickAuthoritativeServer` deferred disconnect notifications until the end of Poll unless the same connection ID was reused. A fresh replacement ID could therefore be observed before the old player left, corrupting admission decisions based on live membership; a full server could reject the replacement. Pending revocations now complete before every connection observation, while simulation-time revocation remains deferred until tick commit. `DisconnectPrecedesDifferentIdAdmissionInSamePollAtCapacity` fails before this correction and passes afterward; it verifies two replacement IDs and notification order at full capacity. The full .NET session suite now passes 109 tests.
