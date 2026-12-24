# Framework 服务端工作区

在仓库根目录执行 `dotnet build Server~ -c Release`。使用 .NET 8 SDK。Unity 忽略带 ~ 后缀的目录。客户端协议和可复用领域类型留在 Runtime，独立宿主通过项目文件引用同一份源代码。存储、进程、密钥和后台管理依赖只进入宿主。

| 入口 | 职责 | 部署范围 |
| --- | --- | --- |
| Online | 身份、社交、匹配、消息、运营、持久化和可选中继 | 每个游戏环境独立配置，同一 scope 内共享权威库 |
| Online agent | 本机专服进程池与重启 | 专服机器，仅读本机配置 |
| Content | HTTP/HTTPS 清单与资源下载 | 一个进程挂载一份只读发布目录，独立于账号和游戏数据库 |
| Operations | 管理命令行、可选同源运营页面 | 受限管理网络 |
| Tests | 黑盒、SQL、Unity SDK 与中继联调 | 隔离临时目录及测试库 |
| Benchmarks | 匹配周期、设备流量与资源传输压测 | 本机独立测试进程 |

Online 内部按 Accounts、Community、Matchmaking、Networking、LiveOps、Storage、Hosting 划分。Program 只组装宿主和路由。业务动作在一个 OnlineState 事务内完成，外部副作用由提交后的下游处理。部署、审批与升级步骤见[在线部署](../docs/OnlineDeployment.md)。仓库级校验、代码生成和通用 Unity 工具留在 Tools~。

## 发布资源

本机旧版 PatchManager 联调使用包含 manifest.json 与全部相对路径文件的目录。每个 bundle 都需带正长度 Size 和文件 Md5，未设置 RelativePath 时沿用 Name。目录内其他文件不对外发布。路径段支持 ASCII 字母、数字、点、短横线和下划线，禁止隐藏路径和符号链接。

```bash
app=Server~/Content/bin/Release/net8.0/EjoyFramework.Content.dll
export EJOY_CONTENT_ROOT=/srv/releases/android/47
export ASPNETCORE_URLS=http://127.0.0.1:8080
dotnet "$app" verify
dotnet "$app"
```

将 manifest.json 的 URL 交给检查更新流程，下载基址与清单同目录。默认仅允许回环 HTTP，受控开发网络可显式设置 EJOY_ALLOW_HTTP=true。生产模式强制 HTTPS，且要求签名目录。以下变量示例使用 PEM 证书，证书、私钥、发布公钥都放在资源目录之外。

```bash
export EJOY_PRODUCTION=true
export ASPNETCORE_URLS=https://0.0.0.0:8443
export ASPNETCORE_Kestrel__Certificates__Default__Path=/run/keys/site.crt
export ASPNETCORE_Kestrel__Certificates__Default__KeyPath=/run/keys/site.key
export EJOY_PUBLIC_KEY=/run/keys/content-public.pem EJOY_KEY_ID=release
export EJOY_PLATFORM=Android EJOY_BUILD=android47 EJOY_CLIENT_VERSION=1.4.0
dotnet "$app" verify && dotnet "$app"
```

生产目录提供 catalog.json（SignedContentCatalog 原文）及小写 SHA-256 命名的 .bundle 文件。发现 catalog.json 时只走签名路径。启动时复用 ContentPolicy 和 ContentRelease，校验平台、构建、客户端版本、签名、依赖和所有文件，包括可选包。私钥只用于离线签发，客户端继续独立验证。详见[资源生命周期](../docs/ResourceLifecycle.md)。

只支持 GET 和 HEAD，支持条件请求、ETag 与单段 Range。清单及传统路径每次重新验证，按摘要命名的对象允许缓存一年。服务进程必须对发布目录只读。运行时检测文件大小、时间及链接变化，禁止原地修改或替换目录。新版本先挂载独立路径，验证后切入口，回退时恢复旧入口。旧对局继续使用锁定版本，保留旧实例和资源直至租约结束。多版本路由、真实域名、证书续期及 CDN 刷新由部署环境负责。

## 复验

```bash
(cd Server~/Tests && python3 -B -m unittest content)
python3 -B Server~/Benchmarks/content.py --requests 64 --concurrency 8
dotnet Server~/Benchmarks/bin/Release/net8.0/EjoyFramework.Load.dll 1000 2 180 16
```

资源测试需要 OpenSSL。资源压测用 4 MiB 合成包，交替读取整包和后半包并逐字节比对。在线压测依次指定账号数、混合轮数、目标每秒请求数、最大并发。第 0 轮登录，随后轮换消息、社交、资产、设备查询。默认临时 SQLite，设置 EJOY_DATABASE 后使用指定 PostgreSQL 内的随机 scope，只能指向隔离库。工具结束会删除临时文件，数据库记录由测试库生命周期统一清理。流量上限为每秒 220 次，报告成功请求的端到端耗时，出现失败直接终止。模拟账号数量和同时在线连接数需分别评估。

## 排行榜读缓存

分数提升和 BoardRevisions 在同一事务写入。每个进程按修订号复用排序结果，最多缓存 50 万行，滑动有效期 5 分钟。旧榜没有修订号时直接构建，首次有效更新后才缓存。升级时同步切换全部写入节点，旧写入器不会刷新修订号。冷读、超预算榜单和高频更新仍可能触发全榜排序。

运行 `dotnet run -c Release --project Server~/Benchmarks -- ranking`。buildMs 包含内存排序，warmBytes 和 warmUs 衡量命中后取前十的开销，不含 SQL、序列化和网络。端到端容量需用数据库及实际读写比例另测。
