# 模块审查与升级指南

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
