# 异步操作的耗时与分配

[接入与生命周期](GameOperation.md) · [314 条本轮采样](OperationCpu.csv) · [上一版报告](https://github.com/one2world/EjoyFramework/blob/d401fd664681efbfb914d797fe13fe021a75374c/docs/GameOperationCosts.md) · [上一版采样](GameOperationCosts.csv)

## 如何选择

- 一份结果由多个使用者等待时，使用 GameOperation。已有共享结果可以直接返回时，省去只负责转发的 async 方法。共享挂起仍需分配完成源。
- 独占且频繁的帧等待优先考虑 SingleUseOperation。每个独占结果只消费一次。预热后的成功路径能消除操作分配，但领取、归还和并发仲裁仍需要 CPU。iPhone 和 Mono 上本轮独占挂起仍慢于同版共享挂起。
- .NET 8 的同步返回和外层资源等待已快于本机 main，单次共享挂起仍慢约 16%。仍未达到所有等价场景相对 main 增幅不超过 10% 的目标。宿主服务保留原生异步契约。
- Unity 的轻量默认路径不隔离 AsyncLocal。需要隔离的请求显式使用 RunIsolated，并独立测量。不要把 .NET 的上下文分配结论套用到 Unity。

## 同负载对比

单位 ns/op。每格依次为 main、上一版 d401fd6、本版。独占操作没有 main 对应项。记录批次平均墙钟耗时的中位数，包含委托调用、完成和读取。桌面两次进程运行的中位数取算术平均。CSV 的 P95 是批次分位数，不能推断单请求 P95。

| 开启 GC | .NET 8 ARM64 | Unity macOS Mono | iPhone X IL2CPP |
| --- | ---: | ---: | ---: |
| 同步 async | 8.3 / 39.2 / 6.4 | 134.8 / 117.5 / 118.0 | 363.6 / 113.8 / 113.8 |
| 共享挂起 | 121.6 / 201.7 / 141.6 | 704.5 / 521.7 / 486.6 | 1752.2 / 1703.7 / 1104.1 |
| 独占挂起 | — / 278.6 / 205.2 | — / 743.1 / 678.5 | — / 3196.8 / 1274.5 |
| 四个等待者 | 2313.3 / 760.4 / 524.2 | 2674.4 / 1937.2 / 1808.2 | 7059.6 / 6091.9 / 3653.0 |
| 双项已完成 WhenAll | 49.7 / 7.5 / 8.0 | 177.4 / 14.9 / 14.9 | 396.3 / 60.2 / 50.7 |
| 资源加载 | 283.7 / 261.9 / 221.2 | 2304.1 / 1196.4 / 1192.6 | 5758.8 / 4226.8 / 3140.6 |
| 加载再 await 一层 | 379.5 / 442.2 / 345.0 | 2902.5 / 1658.0 / 1606.5 | 7531.5 / 5822.3 / 4095.7 |

| 计时段关闭 GC | Unity macOS Mono | iPhone X IL2CPP |
| --- | ---: | ---: |
| 共享挂起 | 515.8 / 466.9 / 422.0 | 1469.4 / 1746.3 / 922.3 |
| 独占挂起 | — / 749.8 / 669.1 | — / 3189.5 / 1275.3 |
| 资源加载 | 1465.8 / 978.2 / 953.7 | 4276.0 / 3797.1 / 2721.8 |

关闭 GC 后仍有分配和写屏障成本。此次 iPhone 共享挂起的批次 P95 从 1843.9 降至 969.7 ns，独占从 3252.3 降至 1291.4 ns。共享挂起仍为 2 次分配，独占挂起为 0 次。资源句柄、作用域、取消异常、池扩容和显式上下文隔离不在零分配承诺中。

## 执行上下文与并发

.NET 入口只借用 AsyncIteratorMethodBuilder 的同步 MoveNext，按引用执行状态机并恢复调用者环境。挂起、完成和结果由框架管理。恢复时直接把现有运行器交给 ExecutionContext.Run。抑制流转时不带入调用者的上下文，恢复结束仍还原生产者环境。Unity 沿用轻量入口和可选隔离。

完成源、独占槽位和异步池在内部短临界区使用同一个 OperationGate 实现，竞争时通过 SpinWait 退让。调用续体前退出临界区。普通引用池保留可重入的 Monitor。池计数与队列变更在同一个临界区更新，活跃租约继续归还给原池。

.NET 独占挂起在普通及预置 AsyncLocal 两组都为 0 B。singleAmbient 由 235.1 降至 174.1 ns。共享 ambient 使用 ConfigureAwait(false)，由 158.9 降至 111.0 ns。该组在计量前写入 AsyncLocal，循环中只读。不同方法的代码生成和调度不同，不能用两组耗时之差估算 AsyncLocal 写入成本。跨线程、连续挂起和异常恢复由 GameOperationTests 单独覆盖。

## 复测

main 为 90bc48802efc2543faa4a48b61f981732fc04183，prev 为 d401fd664681efbfb914d797fe13fe021a75374c，task-free 为本次候选。macOS ARM64 以 main、prev、候选、候选、prev、main 顺序启动独立进程。.NET 8 Release 关闭分层编译。Unity 6000.6.5f1 使用 ARM64 Development Player。iPhone X 为 iOS 16.7.16，本次实跑候选，沿用同一设备、同一探针和配置的前两份实测日志，每版一次，温控和调频可能影响结果。本轮跳过 Android 真机。

每项预热 1024 次，另测 512 次分配，强制回收后计时 31 批，每批 1024 次。分配列为 .NET 当前线程字节数或 Unity GC.Alloc 事件数除以 512。ctrl 是正向分配对照，baseline 是写入已有对象。资源测试包含作用域创建、手动完成加载和释放，不含磁盘、网络或真实帧等待。

```sh
export DOTNET_TieredCompilation=0
project=Tools~/Core/OperationCosts/OperationCosts.csproj
dotnet run --project "$project" -c Release -p:TaskBaseline=true -p:FrameworkRoot=/path/to/main
dotnet run --project "$project" -c Release -p:FrameworkRoot=/path/to/previous
dotnet run --project "$project" -c Release
```

独立 Unity 验证项目将 [OperationCostsPlayer.cs](../Tools~/Core/OperationCosts/OperationCostsPlayer.cs) 挂到首场景对象，引用 Core 与 Unity 程序集。main 不定义 EJOY_OPERATION_CANDIDATE，两版分支定义该符号。只在独立 Development Player 运行，程序会暂时关闭 GC 并在结束时退出。每轮检查 ctrl 为正、计量项齐全及 COST end。CI 对 single 和 singleAmbient 检查分配及回收次数，耗时只记录。

## 本轮回归

- Unity EditMode 3815 通过、10 跳过。开启 EJOY_UNSAFE_STRING 后 3821 通过、4 跳过。另跑 10 项含资源包、签名内容及 LAN，覆盖 3 个显式用例。PlayMode 44 通过，SDK 与 SQLite 服务联调 1 通过。各组有重叠。
- 六组 .NET 测试通过 1061 项，macOS 跳过 1 项 Windows 专属测试。Windows 独占文件锁用例由 CI 执行。服务端通过 45 项。12 个 Unity Runtime 程序集通过无 Task 检查。
- .NET OperationProbe 在预热后运行 1 亿轮，分配 0 B，正向对照 536 B。50 万轮跨线程竞争中完成 250024 次、取消 249976 次。5 万个并发挂起操作释放后，热点槽位与运行器各缓存 256 个，活动租约均为 0。
