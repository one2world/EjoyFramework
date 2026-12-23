# 好友、组队和自定义房间接入

[独立联调服务与跨项目接入](SharedGameServices.md) 覆盖好友、权威房间、LAN 组队码、换座和本地分档。

客户端引用 `EjoyFramework.GamePlay.LiveOps` 和 `EjoyFramework.GamePlay.Core`，使用
`EjoyFramework.GamePlay.Social` 与 `EjoyFramework.GamePlay.Matchmaking`。
原有 `IMatchmakingBackend`、`MatchmakingClient`、`MemoryMatchmakingBackend`、`NullMatchmakingBackend`
和 `ServerQueryClient.RequestServerInfo` 保持原有调用方式。需要细分失败原因时直接使用新接口，旧接口的 null 无法还原失败原因。

## 从权威服务同步

一个已认证账号创建一组服务实例。所有订阅回调安排在模型所属线程，Unity 项目通常使用主线程。
服务端向成功订阅的成员先发送全量快照，再发送更新，避免先查再订阅丢失中间变化。
同一队伍或房间的 ID 在生命周期内唯一，容量固定，服务重启后版本仍须单调递增。每个版本的内容不可变。
快照包含全部座位，空位使用 `new RoomSlot(index, null, false)`。队长或房主必须占座，空表使用 null。
服务端按房间或队伍串行处理命令，校验登录身份、权限和 expectedRevision，冲突时返回 Conflict 并重新同步。

```csharp
// 服务已通过邀请或 Join 确认成员资格。会话归属大厅或队伍，不随单场比赛结束。
var party = new Party(partyId, capacity);
var session = new RosterSession(rosterService, party);
party.OnChanged += RefreshParty;
session.Connect();
// 等待 IsSynchronized 后，以下操作由 UI 事件发起。
var ready = await session.ExecuteAsync(RosterAction.Ready, Guid.NewGuid());
var transfer = await session.ExecuteAsync(RosterAction.TransferOwnership, Guid.NewGuid(), teammateId);
```

- 入队使用 `IRosterService.ExecuteAsync(RosterKind.Party, partyId, RosterAction.Join, null, expectedRevision, requestId, token)`，或接受邀请。房间通过目录加入。订阅房间使用 `new RosterSession(rosterService, room)`。
- 远程模式下视本地模型为投影，避免调用本地 Join、Kick 等写方法。使用 Ready、Unready、Remove 和 TransferOwnership。结果仅确认命令，模型随快照变更。同一订阅跳过旧版本和重复版本，允许跨版本全量恢复。模型每个新版本通知一次。
- 断线调用 Disconnect，重连调用 Connect。同版本回放恢复同步标记，保留现有模型。离开使用 Leave，发出前即停止本地订阅，丢弃旧模型。失败或超时后查询服务端状态，必要时用新模型重新订阅。被移除或关房时，服务端应向原成员投递最后一帧或发送业务层终止通知并释放会话。
- 切账号前 Dispose 所有会话、好友和邀请订阅并取消在途操作。Dispose 仅释放本地订阅。服务适配器须丢弃释放后的推送，UI 应以账号会话身份检查异步结果。队长、房主转让只变更管理权限，不搬迁模拟状态或切换专服。
- 幂等键由调用者在首次操作前生成。重试保留账号、键、参数和原始版本，通过服务接口重发。服务端先查已提交结果，再核验版本，避免已成功的请求重试时发生版本冲突。

## 目录与邀请

`IRoomDirectory.QueryAsync(new RoomQuery(20, cursor, minimumFreeSlots: 2, filters: filters), token)`
返回公开摘要与 NextCursor，null 表示没有下一页。翻页保留原筛选条件。自定义筛选由适配器解释。
使用 CreateAsync、JoinAsync 或 JoinByInviteAsync。先检查 OnlineResult.Error，成功后读取 Value。
NotFound、Full、AlreadyStarted、InvalidCredential、Expired、Forbidden 分别表示不存在、满员、已开局、凭证无效、过期、无权限。
Timeout、Cancelled 和 Unavailable 分别表示超时、调用方取消和服务不可用。取消等待后服务端仍可能提交，重试用原键。Conflict 需要核对请求或版本。

可在同一进程为多个玩家分别创建 `new MemoryRoomDirectory(sharedBackend, playerId, resolveInvitation, matches)`。
同一线程顺序执行，沿用共享 Room 引用，去重表随实例释放。适用于测试或本地模拟。分页依赖后端保留创建顺序和关闭记录。
真实在线目录须在服务端事务内校验邀请、锁定余位、调用等价于 RoomAdmission.TryJoin 的逻辑并持久化操作结果。
权限由登录会话决定，禁止采信客户端传入的 invitationVerified。私有房间必须在服务端限制访问，旧 Memory API 不做权限隔离。
InviteCredential.GetToken 仅限传输和校验边界。凭证不得写入公开摘要、查询串、日志、遥测或匹配属性。

`ISocialService.SubscribeFriends` 按稳定玩家 ID 提供关系和在线状态。SubscribeInvitations 提供邀请列表。
每条流独立按版本去重，重连先回放全量。通过 InviteAsync 发送 Friend、Party 或 Room 邀请，RespondAsync 接受、拒绝或撤回，RemoveFriendAsync 解除关系。
邀请 ID 用于索引，不能替代凭证或授权。权威端用 Invitation.Refresh 和 Respond，以服务端时间决定过期。
接收人可接受或拒绝，发起人可撤回。相同终态重复提交成功，冲突操作失败。接受回调只在首次提交时执行，失败仍可重试。
持久化服务须在同一事务内完成关系或席位变更、邀请终态和幂等记录，提交后才对外广播。

## 整队匹配

```csharp
// 队长用 Guid.NewGuid() 生成 searchId，重试沿用，下一局更新。
var ticket = new MatchmakingTicketRequest {
    PlayerId = session.PlayerId, GameMode = mode, Map = map, BuildId = buildId, TeamSize = teamSize
};
var lifetime = session.BindMatch(ticket.GroupAttributes, searchId);
using var cancellation = CancellationTokenSource.CreateLinkedTokenSource(lifetime, userToken);
var result = await matchmaker.RequestMatchAsync(ticket, cancellationToken: cancellation.Token);
if (result.IsSuccess && !cancellation.IsCancellationRequested && currentSearchId == searchId &&
    !string.IsNullOrEmpty(result.Assignment.MatchId))
    ConnectToServer(result.Assignment);
```

BindMatch 写入 partyId、partyRevision、searchId。使用内置服务时 TeamSize 填本场总人数，成员列表从权威快照读取。
服务端验证玩家身份、成员版本和匹配参数，按 searchId 创建整队搜索并校验队伍和版本，预留全队席位并返回相同 MatchId 与服务器端点。
各成员独立获得入场授权。MatchmakerClient.Cancel 只取消本客户端等待，版本更新、断线和释放会话会取消上述 lifetime。
整队取消需服务端作废搜索并通知全员。结束比赛只清理票据和连接，保留 RosterSession。

## 网络边界

- [在线服务接入指南](OnlinePlatform.md)说明 OnlineSession、认证传输、专服租约、远端取消和 WebSocket 中继。自定义后端可实现 IMatchmakerTransport。
- INetTransport.Send 支持 NetDeliveryMethod.ReliableOrdered，已有 TCP 和 UDP 传输。连接内可靠有序不保证断线后的业务投递。TickAuthoritativeServer.AuthorizePeer 可在业务校验通过后授权连接。连接 ID 不能用作稳定玩家 ID。
- ServerQueryClient 查询可达服务器信息。[部署指南](OnlineDeployment.md)说明 UDP 候选探测、中继、检查点和权威切换。游戏负责对局序列化和恢复。
- Tests/Editor/GamePlay.Tests/Matchmaking 验证客户端契约，Server~/Tests 启动本机独立进程验证服务端协议。
