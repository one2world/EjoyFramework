# 模块审查与升级指南

## 从 5b2155671a83 升级

2026-12-24 · 本轮 16 项。先核对热更调用和云端写入结果，再按需启用技能、视频和诊断接口。

| 审查项 | 行为与接入要求 | 回归入口 |
| --- | --- | --- |
| P0-01 | CheckUpdate 保存清单和文件快照。将原 PendingBundles 数组交给 DownloadAsync。新检查会取代未完成的更新。 | PatchManagerTests |
| P0-02 | 下载器检查 206 范围，200 整体替换，416 从零重取。中断后仅凭服务器校验标识自动续传。 | DownloadResponseTests |
| P1-01、02 | DownloadStart 可以取消本次任务。进度回调 Reset 后旧请求停止推进。 | DownloadManagerTests、DownloadResponseTests |
| P1-03、04 | HTTP 每次发送复制请求、默认头与重试配置。替换客户端后旧请求不会在新客户端重发。 | HttpManagerTests |
| P1-05 | 配方同项合计超过 int.MaxValue 时 Build 拒绝该配方。 | InventoryExchangeTests |
| P1-06、07 | 交换提交后的余额通知按提交顺序派发。背包、钱包、制作和生产的单个观察者抛错会记录日志，后续观察者继续执行。 | InventoryExchangeTests |
| P1-08、09 | Kill(false) 中止同帧剩余回调。有限循环子项在父序列终点结算。 | FloatTweenTests |
| P1-10 | 云端读取失败不触发覆盖，仅明确的 NotFound 允许创建。等待条件写入确认后才返回 Uploaded。 | CloudSyncTests |
| P1-11 | 技能编辑器和运行时共用 SkillValidation。注册集合前先校验全部定义和重复 ID。 | BattleSystemTests |
| P2-01 | 排行榜按持久化修订号重用已排序快照，按页复制至多 100 条。 | Server~/Tests/live.py、ranking 基准 |
| P2-02 | 有限期邮件在 now >= expiresAt 时失效。 | MailboxTests |
| P2-03 | 视频 asset:// 地址沿用资源作用域。停止、替换、失败或作用域关闭时释放。 | VideoResourceTests |

### 请求生命周期

在模块线程把内置 IHttpManager 转为 IHttpOperations。调用 BeginSend(request, callback, "Lobby") 获得操作 ID，界面退出时用 Cancel(id) 取消。回调通过 HttpResponse.IsCancelled 识别取消。用 GetPending(results) 查询来源、耗时与重试次数。来源仅填模块名，避免传入凭证。逻辑取消终止等待和后续重试，已经发给服务器的操作仍可能生效。

### 云端写入

引入 EjoyFramework.GamePlay.CloudSave，调用 `await manager.SyncAsync(local, requestId, token)`，检查 OnlineResult 后再读取 CloudSyncReceipt.Action 和 Data。相同写入重试保留 requestId，冲突后重新读取并合并，改变内容时使用新的 ID。旧 Sync 只表达本地选择。自定义后端实现 IVersionedCloudSaveBackend，以读取到的远端版本作为 CommitAsync 的 expectedVersion。旧后端调用新接口返回 Unavailable。

### 技能装配

```csharp
var casting = (ISkillCasting)skillManager;
casting.ConfigureCasting(new AttributeSkillCost(getMana), resolveArea);
skillSet.RegisterAll(skillManager);
```

getMana 返回施法者的 GameplayAttribute，默认扣减 BaseValue。需要其他结算规则时实现 ISkillCost。resolveArea 按稳定顺序填入目标，框架去重并复用现有伤害、增益结算。仅需施法时间时调用无参 ConfigureCasting。由模块 Update 推进，使用 IsCasting 和 Interrupt 管理打断。未配置能力时注册相关技能会失败。项目可在导入或打包前用 SkillValidation.ValidateSet 检查项目实际启用的能力。

## 上一轮升级记录

2026-12-24 · 对照 f72e586 的 10 个审查项。以下契约以模块所属线程为准。接入方升级时优先检查自定义仓储、购买回调、输入发送和嵌套补间。

## P0 · 交易和领取

| 编号 | 运行行为 | 验收入口 |
| --- | --- | --- |
| P0-01 | PurchaseManager 在发起时绑定校验器。初始化、恢复、购买和校验只接收首次结果。替换后端或 Shutdown 使旧请求失效。 | PurchaseManagerTests |
| P0-02 | CraftingService 先检查材料和工作台，按整张配方提交。仓储拒绝时返回 ExchangeRejected，成功后才触发 OnCrafted。 | CraftingServiceTests、InventoryExchangeTests |
| P0-03 | ResourceProducer.Collect 先结算并清空库存，再发送 OnFull。同一时刻重入领取得到 0。调整速率与容量时先结清旧区间。 | ResourceProducerTests、InventoryExchangeTests |

购买 SDK 在模块线程交付结果。关闭后调用方自行结束等待。真实商店可能已经扣款，需用订单标识与服务端账本对账、幂等补发。客户端回调只保证本次调用最多交付一次。云存档按后端和存档键隔离过期下载，远端并发写入仍需版本条件。

直接将 Inventory 传给 Craft 即可。自定义有限仓储实现 ITransactionalItemSource，CanExchange 只检查，TryExchange 负责重新验证和提交。旧 IItemSource 只适合单线程、单笔 Consume 原子且 Add 必成功的实现。后续扣料失败时按逆序补回，观察者可能看到中间状态。跨进程操作由权威仓储实现持久事务。

物品和货币同时变更时复用 InventoryExchange。按顺序模拟扣料、入库和余额变动，余额不能中途透支。提交前失败不发事件。通知期间所有变更已生效，订阅者应避免抛错或重入同一交换器。交换器复用暂存空间，复制成本随已用槽位增长。

```csharp
var exchange = new InventoryExchange(bag, wallet);
var costs = new[] { new ItemAmount("ore", 2) };
var rewards = new[] { new ItemAmount("bar", 1) };
var fees = new[] { new CurrencyDelta("gold", -5) };
bool committed = exchange.TryCommit(costs, rewards, fees);
```

## P1 · 边界和时序

| 编号 | 调用方要点 | 验收入口 |
| --- | --- | --- |
| P1-01 | 单个物品所有槽位合计最多 int.MaxValue。接收 AddItem 返回的剩余量，避免丢弃物品。 | InventoryExchangeTests |
| P1-02 | 成就与任务按剩余目标饱和累加，完成通知只派发一次。 | InventoryExchangeTests、QuestTrackerTests |
| P1-03 | 使用 GetSendRange，HistoryGap 要求恢复。已发送或已确认的冗余尾可裁剪。 | TickPredictionCoordinatorTests |
| P1-04 | Tween.Tick 消耗跨轮剩余时间。零时长无限循环每次 Tick 推进一步。加入 Sequence 前配置延迟和循环，子项必须有限且无环。 | FloatTweenTests、SequenceTests |
| P1-05 | 在 Unity 主线程调用 ToAwaitable。后台取消通过现有主线程调度路径排队，先到达所属线程的终态生效。 | AssetLoadHandleTests.WorkerCancellationCompetesOnLoaderThread |

## P2 · 权威恢复

- P2-01 使用 BeginRecovery 和 TryReset 过滤迟到的连接、请求、重复结果和过期组快照。同步可信回放仍可用 Reset。
- P2-02 匹配帧推进 ACK 时无需重放预算或历史碰撞样本。失配时仍在修改世界之前检查全部重放依赖。

单实体与组测试见 TickPredictionCoordinatorTests、PredictionGroupTests。参阅[预测接入](TickPredictionValidation.md)和[资源生命周期](ResourceLifecycle.md)。生产商店、公网负载及设备端原生资源卸载须独立验收。
