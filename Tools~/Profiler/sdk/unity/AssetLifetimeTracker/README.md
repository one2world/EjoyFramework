# Unity Profiler — Asset Lifetime Tracker C# SDK

轻量、零 `UnityEngine.Object` 引用的资源生命周期因果账本采集 SDK，与 `unity-profiler serve` 的 **`🔗 Asset Lifetime (.alt)`** 工作区配套使用。

## 接入前提与设计边界

1. **同步加载由项目自身资源框架保障（SDK 不修改加载行为）**：
   - 每个游戏项目的自定义 `ResourceManager` / `Addressables` 封装各不相同；因果调查构建需由接入方在加载层满足**冷加载同步返回 Ready**的前提。
   - 本 SDK **不实现同步加载 Provider**、**不持有任何 `UnityEngine.Object` 或 `GCHandle`**、**不另建第二套引用计数**、**不触发 GC 或资源卸载**。
   - 若接入方在异步调度入口检测到未收口的冷加载绕过，可调用 `ReportSyncViolation(..., SyncPrerequisiteStatus.AsyncBypassDetected, ...)` 显式上报降级证据。

2. **真实提交点埋点示例**：

```csharp
using UnityProfiler.AssetLifetime;

// 1. 初始化常驻 POD 账本与后台传输（每帧在主线程调用 ledger.TickSafePoint((uint)Time.frameCount)）
var ledger = new AssetLifetimeLedgerCore("StarArena", "1.2.0-sync", "cat-r19", SyncPrerequisiteStatus.VerifiedSync);
var client = new AssetTrackerServerClient(ledger, "http://127.0.0.1:8080", "IPhonePlayer");
client.StartBackgroundTransport();

// 2. 业务域生命周期（仅诊断记录，Owner 关闭不会自动释放资源）
OwnerId battleOwner = ledger.AllocateOwnerId();
ledger.OpenOwner(battleOwner, "BattleScene", "BattleStage#42", null, new SiteId(101));

// 3. 请求入口 -> 路由 -> 同步加载上下文栈 -> 真实持有提交 -> 释放
RequestId req = ledger.AllocateRequestId();
ledger.BeginRequest(req, battleOwner, "Characters/Boss/Boss.prefab", new ContentId(9001), RequestIntent.Demand, new SiteId(102));

if (myResourceManager.TryGetCached(key, out var cachedRuntimeId)) {
    ledger.RouteRequest(req, null, RequestRoute.ReadyHit);
    EdgeId hold = ledger.AllocateEdgeId();
    ledger.CommitHold(hold, GraphNodeKind.Owner, battleOwner.Value, GraphNodeKind.Asset, cachedRuntimeId.Value, EdgeSemantic.Lease, "CacheAcquire", "MyResourceManager", new SiteId(102), req);
    ledger.EndRequest(req, RequestOutcome.Delivered, cachedRuntimeId);
} else {
    OpId op = ledger.AllocateOpId();
    ledger.RouteRequest(req, op, RequestRoute.Cold);
    using (LoadContextStack.Push(req, battleOwner, op, new SiteId(102))) {
        ledger.BeginOperation(op, req, "Characters/Boss/Boss.prefab", "SyncColdLoad");
        RuntimeId rt = myResourceManager.LoadSynchronously("Characters/Boss/Boss.prefab");
        ledger.EndOperation(op, true);
        EdgeId hold = ledger.AllocateEdgeId();
        ledger.CommitHold(hold, GraphNodeKind.Owner, battleOwner.Value, GraphNodeKind.Asset, rt.Value, EdgeSemantic.Lease, "ColdAcquire", "MyResourceManager", new SiteId(102), req);
        ledger.EndRequest(req, RequestOutcome.Delivered, rt);
    }
}
```
