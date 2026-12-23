# 跨项目接入与独立服务

数据库升级、权威资产入账和设备游标见[部署指南](OnlineDeployment.md)。新项目从[在线服务接入指南](OnlinePlatform.md)开始。下文保留旧协议迁移和本地 API。

## 迁移顺序

| 项目 | 可由 Framework 承担 | 项目继续负责 |
|---|---|---|
| EjoyArena | 设备会话、好友与邀请、LAN 发现和组队码、权威房间、整队匹配、专服入场校验 | 本地档案与登录、角色外观、好友面板、地址确认、地图与玩法、真实对局入场 |
| EjoyMOBA | 房间换座、房主指定转让、请求序号与阶段过滤、LAN 发现、权威房间、对局分配 | 红蓝阵营、机器人、选将锁定、回合规则、战斗连接授权与界面 |
| EjoyGame | 原生类型分档、临时练习档案、嵌套保存合并、云存档、邮件、活动、排行榜 | 档案选择、旧键映射、角色、关卡、结算奖励和迁移策略 |

每次只迁移一项并比较原有行为。旧 LAN 房主和在线服务不能同时修改同一份席位。替换宿主时先停止旧进程，保留原服务和数据备份供回退。

## 独立联调服务

从 Framework 仓库根目录运行。使用 .NET 8 与仓库内的 LiveOps 领域源码，无需 Unity 的 Library 或额外服务器框架。Server~ 位于 Unity 导入范围之外。若消费端的包缓存不含 Server~，请使用对应版本的 Framework 源码检出运行宿主，不要改缓存。

```bash
dotnet build Server~/Online -c Release
python3 -B Server~/Tests/online.py
```

测试自动生成临时身份和目录，启动独立进程并验证重启、落盘失败、并发、重试及房主权限。手动联调前从外部配置注入以下环境变量。

| 变量 | 用法 |
|---|---|
| EJOY_ACCOUNTS | JSON 对象，键为区分大小写的测试玩家 ID（1 至 64 位 ASCII 字母、数字、下划线或连字符），值为各自独立的至少 32 字符随机凭据。兼容 ARENA_ACCOUNTS |
| EJOY_STATE | 受保护的本机可写目录。兼容 ArenaState。默认使用工作目录下的 state |
| ASPNETCORE_URLS | 例如 http://127.0.0.1:5077。非回环访问要求 HTTPS |

```bash
dotnet Server~/Online/bin/Release/net8.0/EjoyFramework.Online.dll
```

只在受控环境使用。测试账号由宿主预配置，不含生产账号注册或外部身份提供商。不要把凭据放入仓库、安装包、截图或日志。两个接口均使用 POST、Authorization Bearer 和 JSON，请求体上限 64 KiB。账号由认证头确定，客户端传给 HttpRosterService 的 playerId 必须对应同一账号。

### 兼容好友与 LAN 邀请

`/social` 保留已有 action、target、room、可选 look 请求和 actor、error、contacts、pending、join 响应。支持 sync、friend、invite、accept、decline、revoke、remove。周期同步建议每 4 秒一次。每次请求携带当前房主地址，留空表示停止公布。look 为不透明整数，只有带 look 的请求返回联系人和邀请对方的 look。服务不解释外观。

20 秒无请求视为离线。好友申请 10 分钟、房间邀请 2 分钟有效。每个账号对最多一个待处理邀请，服务最多保留 4096 个邀请，过期一分钟后在下次请求清理。首次启动兼容旧 friends.json，后续读取 online.json。重启后会话、好友、邀请和席位按各自期限恢复。LAN 地址依赖活跃心跳。

`LanJoinCode.Encode(IPEndPoint)` 和 `LanJoinCode.TryDecode(code, out endpoint)` 支持原有 IPv4 组队码，端口非零。接受 LAN 邀请返回房主声明的地址，不保证容量，不代表入场授权。连接前保留显式确认，实际席位由原有游戏宿主决定。不要把该地址当作下文的 roster ID。

### 可选的权威房间与队伍

`/roster` 支持开放和私密房间或队伍。每位玩家最多加入一个 Room 和一个 Party，各有 1 至 64 个席位。私密加入由邀请接受操作原子完成。已使用 LAN 宿主的项目可先只采用下面的本地 API。

Unity 工程引用 EjoyFramework.GamePlay.Unity、EjoyFramework.GamePlay.LiveOps 和 EjoyFramework.Core.Unity。使用 EjoyFramework.GamePlay.Matchmaking 命名空间。以下对象由大厅持有，UnityWebRequestHttpClient 需要已初始化的协程模块。

```csharp
var service = new HttpRosterService(new UnityWebRequestHttpClient(), baseUrl, playerId, token);
var result = await service.CreateAsync(RosterKind.Room, 10, requestId);
if (result.Error != OnlineError.None) return;
var snapshot = result.Value;
var room = new Room(snapshot.Id, roomName, snapshot.Slots.Count);
var session = new RosterSession(service, room);
service.SyncFailed += (kind, id, error) =>
{
    if (kind != RosterKind.Room || id != room.Id) return;
    if (error == OnlineError.NotFound || error == OnlineError.Forbidden) session.Dispose();
};
session.Connect();
```

- baseUrl 传服务根地址。另一个账号用 `service.ExecuteAsync(RosterKind.Room, roomId, RosterAction.Join, null, -1, requestId, token)`，成功后 SyncAsync 获取快照和容量。重新连接可省略 SyncAsync 的 id，按账号恢复当前成员资格。
- 在 Unity 主线程定时调用 `service.Poll()`，建议每 1 至 4 秒一次。每类只订阅一份，旧请求完成前不重复轮询。60 秒无同步或有效活动后，服务端下一次清扫释放席位。掉线时断开订阅，恢复后重新 Connect。主动离开使用 Leave，切账号时先 Dispose 会话再释放服务。
- 等待 IsSynchronized 再使用 session.ExecuteAsync 发送 Ready、Unready、Remove、TransferOwnership、Leave。换座调用 `service.MoveAsync(room.Id, seat, session.Revision, requestId)`。命令结果通过后续同步反映在模型中。版本冲突先同步再决定是否产生新操作。
- 创建、加入、修改都需要非空 Guid。重试保留原键、版本和参数。JSON 模式每个账号按请求键回放原结果 2 分钟，最多缓存 4096 条，全局满时返回 Unavailable。超时或本地取消后服务端仍可能已提交。过期、重启或重试结果与当前状态不一致时先 Sync，再决定下一步。
- 回包只包含成员和状态。传输端将操作失败报告给 SyncFailed，业务收到 NotFound 或 Forbidden 时应释放对应会话，清空 UI 并退出关联匹配。其他错误由调用者处理重连策略。

## 本地房主与回合

`Room.MovePlayer(playerId, destination, keepReady: false)` 仅允许等待阶段移到空位。默认清除准备，房主可按规则保留准备。调用 `Room.TransferHost(targetPlayerId)` 前由权威端确认操作者权限。转让管理权不转移 Socket 或模拟状态。

每个已绑定玩家连接持有一个 `RoomCommandStream`。序号从正数开始，跨回合递增，最多一个待确认命令。使用 `Receive(sequence, round, phase, currentRound, currentPhase)` 返回值判断能否执行。仅 Accepted 执行。Duplicate 重新发送确认，Outdated 丢弃，WrongPhase 更新确认但不执行。确认序号取 AcknowledgedSequence。断开后新建流，旧连接必须由外层拦截。阶段编号由业务定义。已有 MessageReplayDetector 用于滑动窗口，语义与此处严格递增的单命令确认不同。

## 本地档案

`EjoyFramework.Core.Unity.ProfilePreferences` 保留 PlayerPrefs 原生 int、float、string。已有字符串化 ISettingHelper 的项目继续使用 SettingManager。旧档采用原生类型时可这样接入。

```csharp
var profile = new ProfilePreferences(slot == 0 ? "" : $"CG.Slot{slot}.");
using (profile.BeginSaveBatch())
{
    profile.SetInt("CG.Profile.Level", level);
    profile.Save();
}
var rehearsal = ProfilePreferences.CreateTemporary();
```

最外层批次结束总会调用一次 Save。PlayerPrefs.Save 会刷新整个进程的待保存项，不提供跨键事务或回滚。练习实例从空白开始，不回读正式档，丢弃引用后恢复原档对象。所有练习读写必须走临时实例。账号选择、档案名称、奖励和进度规则留在游戏层。
