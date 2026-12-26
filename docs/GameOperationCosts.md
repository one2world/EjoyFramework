# 异步操作的耗时与分配

本轮只验证 feature/task-free。[接入与生命周期](GameOperation.md) · [逐轮采样 CSV](GameOperationCosts.csv) · [105 项签名迁移清单](GameOperationMigration.csv)

## 选择路径

- 普通资源请求优先 LoadAssetAsync。已有共享结果可以直接返回时省去外层 async 方法。四个等待者共享同一结果时，只创建一次操作。
- 每帧高频、所有权唯一、确认分配会触发回收时再使用 SingleUseOperation。独占路径预热后可消除操作分配，但领取、归还和并发仲裁都有耗时。iPhone 上独占挂起的 CPU 成本尤其明显。
- 对 .NET 服务端保留宿主的原生异步契约。分支默认隔离逻辑上下文，裸同步返回与单次挂起开销仍偏高。Unity 入口需要 AsyncLocal 时显式启用 RunIsolated，另行测量实际调用链。
- 本轮尚未达到所有等价场景耗时增幅不超过 10% 的目标。Android 优化版安装暂停。常规开发继续使用 main。

## A/B 结果

每格为主线 → 分支，单位 ns/op，计量的是批次平均墙钟耗时的中位数，包含委托调用、完成和读取。GC 开启时包含可能发生的回收。关闭 GC 的实验保留分配和写屏障成本，不能视为纯指令时间。macOS 的两轮取各轮中位数的均值，iPhone 为各一次进程运行。尾延迟见 CSV 的 p95_ns，它是批次 P95，不能推断单次请求的 P95。

| 负载 | .NET 8 ARM64 | macOS Mono | iPhone X IL2CPP |
| --- | ---: | ---: | ---: |
| 同步 async 返回 | 8.7 → 39.2 | 134.3 → 115.6 | 363.6 → 113.8 |
| 共享挂起一次 | 125.3 → 199.2 | 702.7 → 519.2 | 1752.2 → 1703.7 |
| 四个等待者 | 2278.8 → 756.0 | 2680.0 → 1925.2 | 7059.6 → 6091.9 |
| 两个已完成操作 WhenAll | 49.4 → 8.5 | 176.4 → 14.9 | 396.3 → 60.2 |
| 资源加载 | 288.8 → 268.2 | 2276.6 → 1185.1 | 5758.8 → 4226.8 |
| 带取消令牌的正常加载 | 321.8 → 305.4 | 3089.6 → 1909.0 | 7747.3 → 5760.3 |
| 加载再 await 一层 | 385.6 → 457.4 | 2898.5 → 1615.8 | 7531.5 → 5822.3 |
| 独占挂起，仅分支 | 284.4 | 724.5 | 3196.8 |

关闭 GC 后，macOS 共享挂起从 517.3 降至 458.6，iPhone 从 1469.4 增至 1746.3。两者的独占挂起分别为 733.1 和 3189.5。共享加载分别由 1477.5 降至 956.6、4276.0 降至 3797.1。Unity 共享挂起分配由 7 次降至 2 次，共享加载由 23 次降至 8 次，独占挂起为 0 次。资源作用域与加载句柄自身仍有分配。

.NET 共享挂起由 312 降至 160 B，资源加载由 896 降至 552 B。另以分支上一版为基线复测，资源加载耗时由 442.6 降至 263.0，已完成双项组合由 32.6 降至 10.6，共享挂起由 128.8 增至 197.9，独占挂起由 257.3 增至 282.6。共享挂起比上版多 16 B。不要把上下文隔离、会话撤销和池上限带来的整体差异归因于任一单项。

## 复测方法

main 为 90bc48802efc2543faa4a48b61f981732fc04183，old 为 69e03aa7f7fdf873670dbb0f1965a422ef4f38d7，task-free 为本次候选源码。net-change 是针对 old 的独立复测。macOS 按 A、B、B、A 顺序运行独立进程，.NET Release 关闭分层编译。Unity 6000.6.5f1 使用 ARM64 Development Player。iPhone X 运行 iOS 16.7.16。Xiaomi 2201123C 运行 Android 15，仅有主线数据。Android 主线启动报告缺少 Play Asset Delivery 的 AssetPackManager，基准未使用该模块。

每项预热 1024 次，另测 512 次分配，强制回收后计时 31 批，每批 1024 次。分配列为 .NET 当前线程字节数或 Unity GC.Alloc 事件数，除以 512。ctrl 是正向分配对照，baseline 是写入已存在对象的开销。资源测试使用手动完成的加载器，包含作用域创建与释放，无磁盘、网络或真实帧等待。单次移动端进程无法消除温控和调频影响。

```sh
export DOTNET_TieredCompilation=0
project=Tools~/Core/OperationCosts/OperationCosts.csproj
dotnet run --project "$project" -c Release -p:TaskBaseline=true -p:FrameworkRoot=/path/to/main
dotnet run --project "$project" -c Release
```

独立 Unity 验证工程将 [OperationCostsPlayer.cs](../Tools~/Core/OperationCosts/OperationCostsPlayer.cs) 挂到首场景对象，引用 Core 与 Unity 程序集。基线使用 main 且不定义 EJOY_OPERATION_CANDIDATE，分支定义该符号。只在独立 Development Player 运行，程序会暂时关闭 GC 并在结束时退出。每轮校验 ctrl 为正、计量项齐全及 COST end。CI 对耗时只采样，机器间不设绝对阈值。

## 本轮回归

- Unity EditMode 3813 通过，10 跳过。开启 EJOY_UNSAFE_STRING 后 3819 通过，4 跳过。另跑 10 项含资源包、签名内容和 LAN，覆盖 3 个显式用例。Windows 锁文件用例由 GitHub Actions 运行。PlayMode 44 通过，SDK 与 SQLite 服务联调 1 通过。各组有重叠。
- 六组 .NET 测试通过 1057 项，macOS 跳过 1 项 Windows 专属测试。服务端 45 项通过。12 个 Unity Runtime 程序集通过无 Task 检查。
- OperationProbe 在 .NET 上预热后 1 亿轮 0 B，正向对照 536 B。50 万次跨线程竞争中成功 250096、取消 249904。5 万个并发挂起操作全部释放后，热点 Slot 和运行器分别缓存 256 个，在用均为 0。
