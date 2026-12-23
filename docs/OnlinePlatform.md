# 自研在线服务接入指南

[SQL 部署与升级指南](OnlineDeployment.md)覆盖身份、授权、资产记账、消息游标、LAN 房主、专服迁移、UDP 和运维。

从与客户端相同的 Framework 提交运行 Server~/Online。宿主为独立 .NET 8 进程，直接编译已有 Party、Room、Invitation 和 LiveOps 领域代码。旧 LAN、Memory 和单人 HTTP 后端仍可独立使用。一个房间只选一个席位权威来源。

## 启动与数据迁移

```bash
dotnet build Server~/Online -c Release
dotnet build Server~/Tests/RelayProbe -c Release
(cd Server~/Tests && python3 -B -m unittest online platform_tests operations live)
# 注入下表所需环境变量后启动
dotnet Server~/Online/bin/Release/net8.0/EjoyFramework.Online.dll
```

| 配置 | 说明 |
|---|---|
| EJOY_ACCOUNTS | 必填。玩家 ID 到预置凭据的 JSON 对象。兼容 ARENA_ACCOUNTS |
| EJOY_SERVERS | 专服 ID 到凭据，允许 /server、/health 和已分配的中继连接 |
| EJOY_PUBLISHERS | 发布者 ID 到凭据，允许 /publish、/settle |
| EJOY_REQUIRE_SESSION | 新接入设 true。默认兼容旧客户端直接使用玩家凭据 |
| EJOY_STATE | 受保护的本地目录，默认 state，兼容 ArenaState。含存档、聊天、票据等敏感数据 |
| ASPNETCORE_URLS | 本机可用 http://127.0.0.1:5077。远程接入配置 HTTPS 和证书 |

各角色使用独立随机凭据，至少 32 字符，无空白。ID 限 1–64 位 ASCII 字母、数字、下划线和连字符。仅用 Authorization Bearer 传输。禁止在包内、日志和 URL 存放密钥或票据。不要将专服或发布密钥发给玩家。生产账号注册、身份核验和密钥分发由部署方提供。

使用默认 JSON 模式时，迁移前停旧进程并备份整个目录。没有 online.json 时导入 friends.json，第一次写入后统一使用 online.json。回退时恢复旧备份，后续新数据需另行迁移。多个本机进程可共享同一目录和凭据配置，通过文件锁串行重读、落盘和同目录替换。写入失败不提交。进程正常退出即撤销该进程的在线标记，异常退出最长等待 20 秒。租约在后续请求中清理。

JSON 模式面向小规模联调。每次事务读取整份状态，变更时重写，长期邮件和运营数据需要归档。勿跨机器挂载目录充当数据库。多实例请使用 PostgreSQL，跨地域复制由部署方负责。

## P0 设备会话与权威组队

除特别说明外，接口为 POST JSON，action 区分大小写。请求上限 64 KiB，每 IP 每秒 256 次。HTTP 401、403、429、503 分别处理凭据、权限、限流与服务不可用。成功收到 JSON 后仍需检查业务 error。修改请求使用非空 GUID requestId，同一账号、同一操作重试保留全部参数。JSON 模式回执保留 2 分钟，共 4096 项。SQL 模式普通回执保留 60 分钟。超时可能已经提交，窗口外先同步。

Unity 引用 EjoyFramework.GamePlay.Unity、EjoyFramework.GamePlay.LiveOps 和 Core，使用 EjoyFramework.GamePlay.Online 与 EjoyFramework.GamePlay.Matchmaking。httpClient 为已初始化的 IHttpClient，httpManager 为配置好传输的 IHttpManager。

```csharp
var login = await OnlineSession.LoginAsync(httpClient, baseUrl, credential, deviceId, token);
if (login.Error != OnlineError.None) return;
using var account = login.Value;
using var roster = new HttpRosterService(account);
var created = await roster.CreatePrivateAsync(RosterKind.Party, 4, Guid.NewGuid(), token);
if (created.Error != OnlineError.None) return;
var transport = account.CreateMatchTransport(httpManager);
using var matchmaker = new MatchmakerClient(account.MatchEndpoint, transport, TimeSpan.FromMinutes(2));
// 在同一账号生命周期内持有这些对象，组队同步和搜索示例见下文。
```

- /session 的 Login 携带 device，同设备替换，最多 8 台，有效 12 小时。退登时 await account.LogoutAsync()，全部设备用 LogoutAsync(true)。Dispose 仅终止本地等待。远端注销失败时旧会话可能仍有效。
- 通用调用用 account.PostAsync(OnlineEndpoint.Live, command, token) 等。command 为带公开字段的 [Serializable] 对象，按 JsonUtility 规则序列化，返回值 Value 是响应 JSON。请求 GUID 传字符串，避免发送未使用的默认字段。Read 等数据响应可直接读取对应字段。
- /roster 的 List 传 kind 为 Room 或 Party，可设 minimumFreeSlots、pageSize 和 cursor，按 nextCursor 翻页。仅显示可加入的公开组。每人最多一个队伍和一个房间。同步、换座和转让见[大厅示例](SharedGameServices.md)。大厅期间定时 Poll，闲置 60 秒释放，Playing 期间保留。
- /social 兼容原 sync、friend、invite、remove、accept、decline、revoke，另有 block、unblock。旧 invite 使用 LAN 地址。私密房由房主用 inviteGroup 传 target 好友 ID、groupId，接收方用 accept 传 target 邀请 ID，接受与占位同时提交，再 Sync 恢复快照。旧协议可省略 requestId。
- /match 的 Start 由队长按[整队匹配示例](OnlineSessions.md)调用 BindMatch。单人只需写入 GroupAttributes["searchId"]。按 gameMode、map、buildId、region 和 teamSize 分组，teamSize 为整场人数（1–64）。按排队顺序选可容纳的完整队伍，优先剩余席位多的专服。region 为空时允许任意区。队员用 Current 获取自己的 matchId 和 ticketId。队伍版本变化使开局前的旧分配失效。
- 队长放弃时先停止本地等待，再用独立有效令牌调用 transport.CancelSearchAsync(account.MatchEndpoint, searchId, token)。本地 Cancel 或超时只结束等待。取消可能先于 Start 抵达，服务保留 10 分钟取消记录。队列 120 秒、入场 45 秒、进行中最多 4 小时。终态可带 searchId 查询 10 分钟。
- 专服 POST /server，Register 传 host、port、capacity、region、buildId，建议每 10 秒 Heartbeat，租约 30 秒。按 assignments 的 matchId 合并队伍。Admit 传 matchId、playerId、ticketId 和专服生成的 connectionId。通过后处理不同的 previousConnection，再调用 TickAuthoritativeServer.AuthorizePeer。所有玩家确认后进入 Playing。Drain 停止新分配，继续心跳至 Finish 传 matchId 结束比赛，保留队伍。转让队长或房主不迁移专服。

## P1 事件与进程管理

- /messages 的 Send 传 requestId、channel、target、text（最多 512 字符）。Direct 限好友，Group 限所在组。Read 传 after，每批最多 64 条，按 sequence 去重。处理成功后 Ack 传 after 等于 cursor，设备会话按设备确认，旧账号凭据按账号确认。每账号保留 256 条，gap 为真先全量同步，History 提供最近 1024 条聊天。
- GET /events 支持 SSE 和 Last-Event-ID，单进程最多 128 条流。收到 Roster 或 Match 事件后拉取权威状态。Unity 也可直接轮询 Read。
- 专服凭据 GET /health 查询状态版本、组数、队列、进行中的搜索数、存活专服和积压消息。可选 Workers__0__Executable 指定本机绝对路径，Workers__0__Arguments__0 和 Workers__0__Environment__变量名 配置参数及环境。子进程自行注册，仅单独注入自身凭据。最多 64 个，退出后延迟 1–30 秒重启。停宿主会终止子进程树，维护前先排空。

## P2 运营与网络

/live 和 /publish 均传 key（1–96 字符），写操作带 requestId。时间为 UTC Unix 毫秒。

| 能力 | 调用 |
|---|---|
| 云存档 | /live Save 传 Base64 value 和 version，首次 0，每人最多 32 槽。Conflict 后 Load 取 save.data、save.version，由游戏合并 |
| 排行榜 | /publish Score 传 target、score，按赛季榜 key 保留最高分。/live Leaderboard 传 offset、limit，支持并列 |
| 活动与配置 | /publish Schedule 传 start、end、value，SetConfig 传 value。/live Activity、Config 查询 |
| 邮件 | /publish Deliver 传 target，key 为标题，value 为正文，可带 end、item 和 count。/live Mail 传任意非空 key 分页。ReadMail、Claim、Grant 以邮件 ID 为 key。Claim 后可用 Grant 恢复回执。新领取的物品直接记入服务端资产，业务不得重复发放 |
| 公会 | /live CreateGuild、JoinGuild、Guild、TransferGuild、LeaveGuild。key 为公会 ID，转让传 target，仍有其他成员时会长先转让 |

WebSocket /relay/{matchId}/{playerId} 仅允许 Assigned 或 Playing 的本人和对应专服，双方必须路由到同一进程。每侧一条连接，单进程最多 512 条。二进制消息 1–4096 字节，队列 32 条，对端未接入会丢弃，积压可断开。业务负责握手、重连和补发。这是可选的 WebSocket 通道，未实现 UDP 打洞。

移动端从 EjoyFramework.GamePlay.Netcode 调用 LanDiscovery.Advertise("_ejoymoba._udp.", name, port) 或 Browse，同一游戏使用相同类型。Unity 主线程 TryRead 获取 IPv4 候选，先探测再展示，离开时 Dispose。iOS 配置 NSBonjourServices、NSLocalNetworkUsageDescription。Framework 包声明内置 com.unity.modules.androidjni，消费项目无需单独添加。Android 需网络权限，开启混淆时保留 com.ejoy.framework.LanDiscovery。验收时使用同网段双机测试授权、发现、下线、后台恢复及同名房间。桌面保留原有发现方式。
