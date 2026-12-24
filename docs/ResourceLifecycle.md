# 资源生命周期与独立内容发布

本文使用 `EjoyFramework.Core.Resource`、`EjoyFramework.Core.Scene`、`EjoyFramework.Core.Patch` 和 `EjoyFramework.Core.Unity`。在 Unity 主线程创建并操作这些对象。异步 API 需要 Unity 的同步上下文继续执行。先初始化 JSON、协程和资源模块。先释放场景和作用域，再关闭 Framework。

## 从单资源到作用域

单个预制体可继续使用 `LoadAssetLeaseAsync<T>()` 和 `AssetLease<T>.BindTo()`，实例销毁时归还引用。已知的预载清单可以使用 `CreateAssetBatch().Add(...).Start()`，最后调用 `BatchHandle.Release()`。动态加入和退出的使用者适合资源作用域。

```csharp
var application = resourceComponent.CreateScope("Application");
var lobby = application.CreateChild("Lobby");
var match = application.CreateChild("Match");
var region = match.CreateChild("Region-12");

var portrait = lobby.LoadAsset("characters/hero", typeof(Texture2D));
var prefab = await region.LoadAssetAsync<GameObject>("tiles/12", cancellationToken);
var instance = UnityEngine.Object.Instantiate(prefab);

// 业务负责停止玩法、销毁实例并等待 Destroy 生效。
UnityEngine.Object.Destroy(instance);
await UnityEngine.Awaitable.NextFrameAsync();
await region.ReleaseAsync();
await match.ReleaseAsync(); // 大厅仍持有 portrait
await application.ReleaseAsync();
```

- 作用域返回借用的对象，调用方无需再调用 `UnloadAsset`。将已经完成的请求从一个作用域移交给同一资源管理器上的另一个作用域，可使用 `source.TransferTo(handle, destination)`。引用只转移一次。
- `Dispose()` 发起关闭，`ReleaseAsync()` 返回可重复等待的任务。关闭会递归停止子作用域交付。已经派发且不能中断的读取完成并归还引用后，任务才结束。自定义加载器必须对每次已接受的读取回调一次成功或失败。请勿在 Unity 主线程同步阻塞等待。
- `IAssetLoadHandle.Cancel()` 取消一个订阅，`Completed` 也会收到取消终态，使用前检查 `Status == LoadAssetStatus.Done`。后台线程可取消传入的令牌。资源操作仍在所有者线程执行。
- 同一加载器按资源名和类型合并资源读取，按包名合并 Bundle 读取。依赖先持有，按相反顺序归还。引用归零后可能进入延迟卸载或预算缓存。关闭作用域不强制全局 GC，也不保证 Unity 立即归还物理内存。

已知要使用的 Bundle 可以显式持有。包内地址必须由 `AssetManifest.Assets` 声明，包名和资源地址分别传递。租约跟随父作用域关闭，也可提前释放。

```csharp
using var bundle = await match.AcquireBundleAsync("environment", cancellationToken, progress);
var material = await bundle.LoadAssetAsync<Material>("materials/stone", cancellationToken);
// 等使用该材质的对象销毁后再释放
await bundle.ReleaseAsync();
```

## 排查占用

```csharp
var snapshots = new List<BundleSnapshot>();
var owners = new List<ResourceOwnerInfo>();
var pending = new List<ResourceOwnerInfo>();
application.GetBundleSnapshots(snapshots);
application.GetResourceOwners("environment", owners);
application.GetPendingReleases(pending);
```

包快照覆盖当前加载器。引用数包含底层读取保留的引用，读取者和等待者是其中的状态信息，不能再加到总数上。所有者与待释放查询覆盖调用作用域及其子树。传入 null 包名可以列出整棵树。每项包含作用域路径、请求标识、内容版本、进度和年龄。显式包租约用作用域 ID 标识。旧的非作用域调用继续通过 `GetAllLoadingHandles()` 和 `IResourceDiagnosticObserver` 观察。

`ResourceComponent.ResidentBytes` 是按清单文件长度统计的已加载包大小。与磁盘缓存、Unity 分配量及系统进程内存分开记录。

## 场景切换

```csharp
var scenes = new SceneSlot(sceneManager);
var scene = await scenes.SwitchAsync(scenePath, activateOnLoad: false);
// 业务允许进入后再启动 Unity 原生挂载
scene.Activate();
while (scene.State == SceneLeaseState.Loading && !scene.IsCancellationRequested)
    await UnityEngine.Awaitable.NextFrameAsync();
if (scene == scenes.Current && scene.State == SceneLeaseState.Ready)
    BeginGameplay();
await scenes.ReleaseAsync();
```

一个互斥场景位置使用一个长期存在的 `SceneSlot`。切换会先关闭旧租约，在清理期间被新选择替代的切换任务以取消结束。`SwitchAsync` 返回已发起加载的租约，`Ready` 才表示完成。`ReleaseFailed` 保持所有权，可再次调用 `ReleaseAsync()`。需要共存的场景使用独立位置。

默认 Unity helper 在启动原生加载前检查激活许可。原生操作已开始时，取消会屏蔽过期成功事件并在完成后补偿卸载。Unity 可能已执行 Awake 或 OnEnable。要求严格隔离时，将业务根节点默认禁用，仅由当前租约的 Ready 分支启用。自定义 helper 需要自行遵守该许可。

## 独立发布

原来的 `IPatchManager.CheckUpdate` 与 `DownloadAsync` 继续用于原目录的文件级更新。需要整版切换的项目使用独立目录的 `ContentStore`。同一物理包只交给一个加载器管理。不要把内容库目录设成旧版 bootstrap 的读写目录。

发布端构建 schema 1 的 `ContentCatalog`，字段按下表填写。序列化器需保留公开字段，Unity 默认 `DefaultJsonHelper` 可用。

| 字段 | 约定 |
|---|---|
| ContentVersion | 独立递增的正整数，同版本不得更改已签名清单 |
| BuildCompatibilityId | 与客户端内置的构建兼容标识完全相同 |
| MinClientVersion、MaxClientVersion | System.Version 格式，包含两端，建议统一数字段数 |
| Manifest | 现有 AssetManifest，Platform 与目标平台相同，含资源映射、依赖和准确的文件长度 |
| Files | 每个 Bundle 一项，包含 BundleName、64 位小写十六进制 Sha256、Optional |

发布端对清单原始 JSON 的 UTF-8 字节使用 RSA PKCS#1 v1.5 和 SHA-256 签名。用 `SignedContentCatalog` 封装 KeyId、原样 Json 字符串和 Base64 Signature。私钥只保留在发布端，客户端随包配置可信公钥与 KeyId。文件按 `<sha256>.bundle` 上传到 HTTPS 目录，文件就绪后再发布签名清单。下载地址由客户端指定，Unity 适配器禁止重定向。

```csharp
var policy = new ContentPolicy(platform, buildId, clientVersion, keyId, trustedPublicKey);
using var store = await ContentStore.OpenAsync(contentDirectory, policy, cancellationToken);
store.BudgetBytes = 512L * 1024 * 1024;
var transfer = new UnityContentDownload(timeoutSeconds: 90);
var signed = await transfer.FetchCatalogAsync(catalogUri, cancellationToken);
await store.PublishAsync(signed, filesUri, transfer, selectedBundleNames, cancellationToken, progress);

using var version = store.AcquireCurrentVersion();
var match = resourceComponent.CreateScope("Match", version);
try
{
    var level = await match.LoadAssetAsync<GameObject>(levelAddress, cancellationToken);
    // 实例化和销毁由业务控制。可以在此期间后台发布后续版本。
}
finally
{
    await match.ReleaseAsync();
}
```

- `selectedBundleNames` 是本次所需的完整可选根集合，必需包及传递依赖自动纳入。相同版本可重新选择。切换版本前，在安全点关闭之前挂载的作用域。一个内容库同时只挂载一个根，其内部可以创建多个子作用域。单独的版本租约和挂载的根分别持有版本。
- `OpenAsync` 在后台校验已安装文件。有效的当前版本可离线使用。启动时当前版本文件损坏且上一个版本完整时会自动恢复。两个版本均无效时 `CurrentVersion` 为 0，应用可选择内置资源或重新下载。业务初始化失败时可调用 `Rollback()`，该同步方法会复核文件，应在切换点执行。
- `staging` 存放未完成下载，`blobs` 存放按摘要去重的文件，`active.json` 一次性提交当前和上一个选择。只有所有必要文件均通过校验才更新指针。目录要求支持同一文件系统的原子替换。发布、清理、回滚互斥。外部注入的旧 `IDownloadHelper` 需要自行限制网络重定向，取消后须等它完成回调再清理。
- `UsedBytes` 和 `ReclaimableBytes` 统计内容文件及临时文件，不含索引与文件系统开销。`BudgetBytes = 0` 关闭下载前的自动预算检查。`TrimAsync(targetBytes)` 先清残留，再按文件系统的最后访问时间回收未受保护的包。`OverBudgetBytes` 表示保留必要文件后仍超出目标的字节数。索引中的当前版本、回滚版本及所有在用版本都受保护。
- `CleanupAsync()` 复核已安装版本并清除所有未受保护的内容和下载残留。需要保留旧版本时应先取得租约。文件系统访问时间的精度因平台而异。

## 验收

默认运行 Unity EditMode、PlayMode 和仓库的 .NET 测试。另用独立 Unity 工程显式运行 `BundleLeaseTests;ContentStoreTests` 构建真实包。覆盖共享依赖、合并取消、过期卸载、签名校验、按需选择、写入失败、重启回滚和预算保护。

上线前还需使用实际 CDN 验证 HTTPS、超时、重试及弱网中断，并在目标设备上进行进退场、快速重进、跨图、分区移出与后台更新。每轮记录引用树、待释放项、Unity 内存及进程内存。单独记录强制回收数据，不能用其代替正常退出后的稳定性结果。

## Unity Awaitable 取消顺序

在主线程创建句柄并调用 `ToAwaitable(token)`。已完成的句柄保留原终态。后台线程触发取消时，沿用 ResourceScope 的同步上下文或主线程调度器。取消先执行时解除订阅并取消句柄，迟到资源由加载器路径回收。完成先执行时，排队的取消不会再操作句柄。每个 Awaitable 只消费一次。不要在主线程阻塞等待取消队列。

## 更新批次与断线恢复

将 CheckUpdate 返回的 PendingBundles 原数组传回同一管理器，不要复制、裁剪或复用过期计划。手工文件列表只下载文件。每批先在独立目录校验所有文件，再备份替换目标，最后写 manifest.json。普通提交失败时尝试恢复备份。旧版路径要求单写入者，多文件替换过程中断电仍可能留下不一致文件。需要版本固定或回退时使用 ContentStore 的 PublishAsync、AcquireCurrentVersion 和 Rollback。

UnityWebRequestDownloadAgentHelper 在临时文件接收响应。显式传入已有前缀时提供匹配的 IfRange。自动重试通过 IResumableDownloadAgent 使用中断响应的强 ETag 或 Last-Modified，Reset 会删除私有前缀。下载和合并期间需要额外磁盘空间。

## 视频片段

用 `new UnityVideoPlayerHelper(player, texture, scope)` 绑定父作用域。传入 `asset://Assets/Cinematics/Intro.mp4` 时按 VideoClip 加载，父作用域关闭前先解除播放器引用。切换、停止或 Dispose 释放子作用域。旧 Resources 地址和网络 URL 保持原路径。
