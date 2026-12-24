# 在线服务部署、升级与验收

首次接入先阅读[在线服务协议](OnlinePlatform.md)。客户端与宿主锁定同一 Git 提交。下述指令从 Framework 源码根目录运行。使用 .NET 8 SDK，服务端新增 Microsoft.Data.Sqlite 8.0.22 和 Npgsql 8.0.8，NuGet 还原依赖。Unity 客户端不会引用数据库驱动。

## 选择存储

| 环境 | 设置 | 事务范围 |
|---|---|---|
| 原项目联调 | EJOY_STORAGE=json，默认 | 兼容 online.json 和 friends.json，本机文件锁 |
| 单机联调 | EJOY_STORAGE=sqlite | EJOY_STATE/online.db，SQLite 写事务 |
| 多个服务实例 | EJOY_STORAGE=postgres，EJOY_DATABASE 从部署环境注入 | 同一 PostgreSQL 数据库，同一 EJOY_SCOPE 内以可串行化事务协调 |

不同游戏、正式服和测试服使用独立 EJOY_SCOPE 和凭据。共享 scope 的各实例必须使用相同身份配置、时钟基准及 EJOY_OUTBOX 设置。数据库表 ejoy_scopes 保存模式版本、提交版本、消息序号。ejoy_records 以 scope、集合、ID 为主键。按 ID 查询只读对应聚合，保存时比较原值，仅写变更行。SQL schema 2 在同一事务维护 ejoy_tags、ejoy_roster_due 和分桶修订计数。按玩家、设备、比赛、专服及队列查找相关记录。每 5 秒清理最多 512 条过期记录，检查最多 128 个到期群组。活跃匹配仍需周期检查。SQLite 启用 WAL，单实例保持单写。PostgreSQL 并发执行，序列化冲突及死锁最多退避重试 8 次，通知生产者仍共享同一消息序号。事务内只做可重试的领域变更。

升级先停止所有旧写入端并备份。首次启动自动迁移 SQL schema 1 和回填索引，旧宿主不能与新版共享写入。回滚时停服并恢复升级前备份。SQLite 备份使用停机后的一致性副本，运行时不要单拷贝 online.db。JSON 导入导出格式仍为 schema 1。

设置 EJOY_PRODUCTION=true 启用启动检查，要求 SQL、显式 EJOY_SCOPE、EJOY_REQUIRE_SESSION=true，服务只接受 HTTPS，专服命令强制 instanceId。额外按玩家限制每秒 60 次操作。默认兼容模式只允许回环 HTTP 或 HTTPS。正式部署需配置证书、数据库权限、密钥分发、日志访问控制、备份、归档和告警。

### 首次迁移

1. 停止旧版本写入，完整备份目录。只有 friends.json 时先用 JSON 模式完成一次有效社交同步，产生 online.json。
2. 准备全新的 scope，设置 EJOY_STATE 指向备份副本所在的受保护目录。升级前清理在途匹配、暂缓发奖，核对旧业务已经领取的附件。旧邮件不会自动补发。
3. 执行以下命令。import 只接受 schema 1 及空 scope。verify 检查反序列化、好友关系、账号索引、分组、占位、检查点、发件箱和余额。export 会拒绝覆盖已有 online.export.json。

```bash
dotnet build Server~/Online -c Release
app=Server~/Online/bin/Release/net8.0/EjoyFramework.Online.dll
dotnet "$app" migrate
dotnet "$app" import
dotnet "$app" verify
dotnet "$app" export
dotnet "$app"
```

全新部署跳过 import。导出文件含账号摘要、票据及聊天等敏感数据。恢复演练时将导出副本命名为 online.json 并导入新的空 scope，逐项核对成员、账本、云存档和消息游标。SQL 导出不能代替数据库备份。回退旧宿主必须使用升级前备份，保留新库用于对账，避免旧程序覆盖新版本的数据。正式变更前完成离线回退演练。

## P0 身份、资产与客户端

- EJOY_OPERATORS 采用和 EJOY_ACCOUNTS 相同的 ID 到随机凭据映射，仅供可信账号和运维服务使用。/accounts 的 Provision 生成独立玩家及初始凭据，可用作游客。Rotate 更换动态账号凭据。Suspend、Restore 处理停用和恢复。Bind 用 playerId、provider、subject 唯一绑定。SignInBound 用 provider、subject、device 换取设备会话。调用方必须先验证平台身份。客户端没有直接签发权限。账号合并、实名、注销和平台 SDK 由业务及部署方接入。
- /session 的 Devices、RevokeDevice 管理已登录设备。Renew 轮换同一设备的令牌。OnlineSession.RenewAsync 返回新实例，成功后旧实例释放，重新绑定订阅及传输。登录期间每个设备使用稳定且独立的 device。
- EJOY_PUBLISHERS 允许 /publish 和 /settle。可信服务提交 target、operationId 和 changes。每条 change 包含 kind（Currency 或 Item）、key、amount。正数增加，负数消耗。按玩家和 operationId 永久去重，同键不同内容返回 Conflict，整批失败不部分入账。使用业务事件 ID，例如赛季、对局、奖励类型的组合。禁止玩家自己提交结算。冲正使用独立流水。
- /live Claim 在同一事务内将邮件附件作为 Item 入账，保留 mail: 前缀。**已有项目迁移后关闭原来的客户端或业务重复发放路径。** 存量 Grant 可用于对账。/assets 传 key 为 operationId 查询余额及回执。货币奖励用可信结算接口。
- SQL 普通操作回执保留 60 分钟。过期后重试先查询状态。将 EJOY_OUTBOX=true 设在所有实例上，可将通知与领域变更一起提交。单个可信下游通过 /outbox Read 每批读取 64 条，按 scope 和 event.sequence 幂等应用，再提交 Ack 和 after。应答丢失可重复读取。无消费者时关闭或监控积压。

### Unity 调用

使用 EjoyFramework.GamePlay.Online 和 EjoyFramework.GamePlay.Matchmaking。以下代码中的 account 由登录层持有，长期订阅由大厅持有。

```csharp
using var service = new HttpRosterService(account);
var room = await service.CreateAsync("Friends", 4, true, Guid.NewGuid(), token);
if (room.Error != OnlineError.None) return;
var sync = await service.SyncAsync(RosterKind.Room, room.Value.Id, token);
if (sync.Error != OnlineError.None) return;
var change = Guid.NewGuid();
var error = await service.SetPropertiesAsync(sync.Value,
    new[] { new RosterProperty("map", selectedMap) }, change, resetReady: true, token: token);
```

Party 和 Room 复用 /roster。SetProperties 仅队长或房主可调用，可选 resetReady。SetMemberProperties 只更新当前账号，禁止指定 target 或 playerId。命令携带 kind、id、revision、requestId 和 properties 数组，每项 key、value。每组最多 16 项，每项值最多 256 UTF-8 字节。每位成员最多 4 项，每项值最多 64 字节。键最长 32 个字符，空值删除。Sync 恢复后使用 snapshot.GetProperty("map")、snapshot.GetProperty("look", playerId)。属性随成员离开清理，不进入公开目录。修改会递增 revision，使开局前已绑定的匹配过期。

HttpRosterService 同时实现 IRoomDirectory。JoinByInviteAsync 的 InviteCredential 传指定接收人的在线邀请 ID。权限与有效期由服务核验。HttpSocialService 实现 ISocialService，订阅后主动 PollAsync，按需定时刷新。HttpChatTransport 实现 IChatTransport，Connect 后按频道类型 PollAsync，持久化 Cursor。account.CloudSaves 实现 ICloudSaveBackend，回调 Upload 的 Version 为待写入的新版本。优先使用显式 expectedVersion 的 SaveAsync，初始值为 0。GetAssetsAsync、GetMailAsync、ClaimMailAsync、GetLeaderboardAsync、GetActivityAsync、GetConfigAsync、GetProgressAsync、GuildAsync 返回强类型响应。见[双客户端示例](../Server~/Tests/OnlineIntegrationTests.cs)。

## P1 运行与调度

- /messages Read 和 SSE 按设备恢复游标，Ack 保留其他设备的读取权。旧直连凭据使用账号游标。在线通知环形窗口为 256，History 按 after 分页读取最近 1024 条聊天。正式长期聊天历史需归档。SQL 模式跨节点以 20 秒心跳到期判断离线，宿主退出后可能短暂保留在线状态。
- /match Start 传 requireAcceptance=true，或使用 QueueAsync(request, true)。整场进入 Confirming 后每位成员调用 ConfirmMatchAsync，全部同意后发放独立票据。15 秒超时或任一玩家拒绝释放整场。GetMatchAsync 查询当前状态。原有单次匹配接口默认无需确认。
- 独立节点执行 dotnet "$app" agent，复用 Workers 配置监督进程，子进程获取每次启动独立的 EJOY_INSTANCE_ID。节点配置可由部署系统下发。游戏专服负责向统一 Online 宿主注册，所有 /server 命令传同一个 instanceId，Admit 的 generation 从 1 递增，重试沿用同一连接 ID 和代次。租约过期后以新实例重新注册。先 Drain 并继续心跳，等待存量对局结束再更新进程。
- 可选 LAN 房主由服务配置 LanHosts__玩家ID 指定允许的 IP:端口。队长在 /match Start 传 lan=true，或 GroupAttributes["hosting"]="Lan"，teamSize 必须等于实际队伍人数。房主每 10 秒 LanHeartbeat，逐个 LanAdmit 传 searchId、playerId、ticketId、connectionId、generation。开局前队长 Cancel，结束 LanFinish，均携带 searchId。下一轮生成新 searchId。LAN 只对该队可用，无法进入普通专服池。房主不获得运营权限，游戏另行验证地址可达性。
- /health 提供最近 2048 次请求延迟分位、失败数、托管内存和队列指标。/admin 由 Operator 查询 Audit、Ledger、Servers、Releases。Server~/Operations/admin.py 读取 EJOY_URL 和对应角色的 EJOY_ADMIN_TOKEN，从标准输入接收命令，拒绝重定向和输出新签发的密钥。

## P2 网络、检查点与运营

- 匹配可声明 region 和 fallbackRegion，优先主区域，其次允许的备选，必须同 buildId。跨区需要共享权威存储。专服在 Playing 时提交 /server Checkpoint，携带 matchId、递增 tick 和不透明 payload（最多 49152 字符，请求总量仍限 64 KiB）。Migrate 指定 destination 专服 ID。原租约到期时，后续清扫会尝试使用检查点和剩余容量切换，否则结束为 Expired。新专服在 assignments 中看到 recovering，调用 Restore 加载状态，并用返回的 epoch、tick 和 matchId 调用 RestoreComplete。确认前禁止准入和中继，45 秒未恢复会过期。迁移后 Admit、Finish、Checkpoint、Migrate 均传当前 epoch，初始值 0。MatchId 保持，票据轮换。业务负责检查点完整性、版本、模拟恢复及旧进程停止。
- EJOY_UDP_PORT 默认关闭。EJOY_UDP_BIND 默认 127.0.0.1。/datagram Open 仅允许已分配的玩家和专服。双方分别使用绑定的 IPv4 UDP 套接字发送 32 字节 probe，同一套接字接收 32 字节 proof，HTTP Confirm 回传大写十六进制 proof。30 秒内重复 Confirm 续期和获取对端候选。DatagramRoute.OpenAsync 通过注入的 exchange 完成握手。双方从原套接字同时探测直连，SelectAsync 使用游戏提供的可取消认证探测，失败回退 Relay。地址变化时重新 Open。结束 Close。双方必须使用同一中继节点，单包最多 1200 字节，最多 512 个端点。中继本身不加密游戏载荷，公网部署前需保护游戏数据并实测跨 NAT 和限流。不支持完整 ICE/TURN 或透明跨节点中继。
- /publish SetConfig 传 rollout（0–100），复用 StableHash 稳定分流。Rollback 指定历史 version 并生成新版本。CloseSeason 冻结对应榜单，新赛季使用新 key。DefineQuest、DefineAchievement 传 count 定义单目标，ReportProgress 传 target、count。/live Progress 查询。复杂目标、奖励和赛季规则由业务定义。

## 生产接入变更

- 新的[服务端工作区](../Server~/README.md)提供独立资源服务、服务端统一构建和性能测试入口。原 Tools 目录下的在线脚本已经迁移，下方命令使用新路径。
- EJOY_ACCOUNTS_FILE 可指定只读账号配置文件，格式与 EJOY_ACCOUNTS 一致，优先于环境变量。EJOY_BROKERS 使用同样的凭据映射，键为 provider。受信登录网关先独立验证平台身份，再调用 /exchange，传 SignInBound、provider、subject 和 device。绑定沿用 Operator 的 /accounts Bind。客户端不得持有 Broker、Publisher、Server 或 Operator 凭据。
- 多设备消息沿用 /messages Read、Ack。History 返回 gap=true 表示请求起点早于保留窗口。应该先补拉归档或重建会话状态。ReportProgress 使用稳定的发布者和 requestId 永久去重。资产仍按玩家及 operationId 去重，两个 ID 都应来源于持久业务事件。普通短期回执保持原时限。
- EJOY_POOL_SIZE_FILE 指定本机目标进程数文件，用原子替换写入 0 到 Workers 配置数量间的整数。agent 每秒检查，按配置顺序增开。子进程读取 EJOY_POOL_INDEX 和 EJOY_POOL_SIZE_FILE，超出目标时主动 Drain、等待 reserved 归零再退出。宿主不会为缩容强行终止对局。机器与跨区域容量由部署方调度。
- 可选 Builds__android47__Protocol=2 和 Builds__android47__Content=47 绑定构建 ID。配置后 Register 必须提交匹配的 buildId、protocol 和 content 字符串，排队仅接受已登记版本。RegionRoutes__east__west=true 允许 east 向 west 回退。配置路由后必须提供主区域，未声明的备选方向会被拒绝。GetRegionsAsync(buildId) 返回可用席位快照，最终以实际分配为准。所有实例使用相同策略，策略变更前排空旧池。
- Checkpoint 默认接受原有文本。encoding=base64 时支持二进制数据，baseTick=0 替换全量，指定当前 tick 为 baseTick 可追加游戏定义的增量帧。Restore 返回完整字节流的 Base64，解码后累计上限 36 KiB。帧边界、压缩、周期性全量快照、确定性回放和差异校验由游戏负责。
- Unity 主线程为每场创建 GameConnection(session, matchId)。恢复或换网时调用 ReconnectAsync，传入使用最新票据完成握手并返回 IDisposable 传输实例的回调。新尝试会取消旧尝试，迟到的实例自动释放，注销同时释放连接。恢复确认期间返回 Unavailable，调用方按游戏时限退避。UDP 使用 DatagramRoute 的 OpenAsync、RefreshAsync 和 SelectAsync，真实候选链路仍需由游戏鉴权。
- /health 的 storage 返回已提交事务数、冲突重试次数和累计毫秒。停写窗口执行 dotnet "$app" archive，将 90 天前最多 10000 条审计记录落盘至 EJOY_STATE/audit-*.json 后移除对应行。独立保管这些文件，重复导出时按记录 ID 去重。不会删除资产账本、审批结果和永久回执。跨机备份、保留年限和恢复演练由部署方负责。

## 发布审批

生产模式强制双角色审批。非生产设 EJOY_APPROVALS=true 可联调。SetConfig、Rollback、Schedule、Deliver 和直接结算改用下列路径。原 /publish 和 /settle 直写这些动作会返回 ApprovalRequired。生产环境同时配置不同管理员和发布者，并在部署前切换旧调用方。

1. Publisher 向 /proposals 提交以下结构。资产操作将 publication 换为 settlement，内容沿用 /settle 请求体。审批单号与业务事件分别去重。
2. Operator 使用 /review 的 Inspect 检查快照，携带相同外层 requestId 提交 Approve 或 Reject。同名提交者禁止审批。有效期 24 小时，重复同一决定会返回首次结果。批准后仍应检查领域 error，失败修正后提交新单。
3. 设置 EJOY_CONSOLE=true 后，可从管理网络打开 /console 查看审计、专服、账本、发布历史和按单号审批。页面外壳可匿名加载，数据操作逐次校验 Operator，凭据只留在页面中。默认关闭。CLI 同样支持 proposals 和 review。

```json
{
  "action": "Submit",
  "requestId": "22ca96a3-5981-4e69-ba42-e7a85caf3c54",
  "publication": {
    "action": "SetConfig",
    "requestId": "218011a6-22b9-4b92-906a-94f3d1b47164",
    "key": "playlist",
    "value": "season-2",
    "rollout": 10
  }
}
```

## 自动化验收

```bash
dotnet build Server~ -c Release
(cd Server~/Tests && python3 -B -m unittest online platform_tests operations live production content)
# EJOY_DATABASE 必须指向隔离测试库，测试使用独立随机 scope
(cd Server~/Tests && TEST_STORAGE=postgres python3 -B -m unittest production)
python3 -B Server~/Benchmarks/load.py --players 100 --rounds 2 --concurrency 8
python3 -B Server~/Tests/unity_probe.py "$UNITY_EDITOR" "$DISPOSABLE_UNITY_PROJECT" "$REPORT_XML"
```

Unity 测试工程需将 Framework 加入 testables。匹配周期脚本使用临时 SQLite 和模拟账号，不能替代公网、长期稳定性或生产容量测试。上线前应完成真实证书和平台验证、数据库恢复演练、跨机器网络验证、业务对局恢复、监控告警和容量验收。

## 自定义房间的专服协议

客户端调用示例见[自定义房间与观战](OnlineSessions.md#自定义房间与观战)。升级时先更新宿主及专服，再开放客户端的观战入口。保持旧 LAN、Party 和普通匹配路径。

### 准入与容量

- /roster Create 可携带 password、spectatorCapacity、requireSeatApproval。Join 和 JoinByInvite 支持 role 为 Player 或 Spectator。口令只通过 HTTPS 请求体传入。使用 ASP.NET Core Identity 的加盐校验器，验证数据仅在服务端记录及成功重试回执中保留。不要开启请求体日志，限制 SQL、备份及导出的访问。
- 登录玩家、房间、来源地址分别在首个失败开始的 60 秒窗口内累计 5、40、20 次失败后返回 RateLimited。SQL 实例共享计数，来源取实际 TCP 对端。反向代理要注意共享地址影响。原有 IP 和账号全局请求限流仍然生效。
- /server Register 增加 spectatorCapacity，范围 0–4096，默认 0。未显式声明观战能力的旧专服不会取得有观众的比赛。Heartbeat 的 reserved 和 spectatorReserved 分开计算。assignments 包含 roomId、players、spectators 和 epoch。迁移目标也要满足两类容量及现有构建、区域约束。
- /match Start 支持 roomId 和 roomRevision。服务端按快照生成整场名单。选图和玩法字段仍由业务定义。私密房间未进入目录，公开目录只展示容量和 RequiresPassword 等摘要。

### 专服权限

```json
{
  "action": "Admit",
  "instanceId": "<server-instance>",
  "matchId": "<match>",
  "epoch": 0,
  "playerId": "<viewer>",
  "role": "Spectator",
  "spectatorTicketId": "<viewer-ticket>",
  "connectionId": "<connection>",
  "generation": 1
}
```

参赛者沿用 ticketId，角色可省略。专服必须使用已认证连接对应的身份，验证 Admit 的 error、role 与 canSubmitInput，将结果绑定到该连接。替换 previousConnection 后停止处理旧连接。对局输入分发时，在解码和执行前检查比赛处于 Playing、连接仍有效、角色为 Player 及 epoch 一致。客户端自报的角色不能用于放行。可用同一请求字段调用 /server AuthorizeInput 做权威复核，避免每帧 HTTP 调用。

观战者须先通过 Admit 才能使用中继。WebSocket 和 UDP 只转发专服到观战者的游戏数据，UDP 不返回直连候选。观战握手、可靠传输确认及控制消息应由业务协议另行设计。中继定期复核会话和授权，专服需按最新 assignments 切断已离场观众。观战画面裁剪、敏感信息隐藏、延迟播放、镜头和 UI 均由游戏实现。

### 专项性能验证

```bash
dotnet build Server~ -c Release
python3 -B Server~/Benchmarks/rooms.py --rounds 20
```

脚本在本机启动独立进程，用随机口令和随机 scope 测量建房、口令加入、整场分配与准入、结束和离房。预热一轮。默认 SQLite，设置 EJOY_DATABASE 后使用隔离 PostgreSQL 测试库。不得指向生产库。
