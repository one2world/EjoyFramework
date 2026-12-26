# 异步操作的耗时与分配

[接入与生命周期](GameOperation.md) · [独立进程采样](OperationCpuComparison.csv) · [同进程配对采样](OperationCpuPairs.csv) · [上一版报告](https://github.com/one2world/EjoyFramework/blob/855f34b76b1d9b2af93a84a59daf835f10c60207/docs/GameOperationCosts.md)

## 选择路径

需要共享或重复读取结果时使用 GameOperation。只消费一次、分配敏感的游戏循环优先考虑 SingleUseOperation。独占操作预热后可以做到零分配，但需要领取、仲裁和归还。共享挂起在本轮 .NET 测试仍为 160 B，在 Unity 上仍为 2 次 GC.Alloc。

异步引用池将首个空闲对象直接保存在原集合中，其余对象继续进入原队列。首项与队列共用容量、同步、严格检查和统计。运行器直接清空自己的状态，归还后才进入下一次 MoveNext，允许同步嵌套恢复。普通引用池仍按原队列顺序工作。无需迁移调用方或调整池容量。

执行上下文语义保持不变。.NET 默认隔离，Unity 帧级路径默认不隔离，需要时使用 OperationContext.RunIsolated。独占路径的零分配结论只覆盖预热后的成功路径，排除首次扩容、异常、AsyncLocal 写操作、跨线程派发及 Unity 显式上下文隔离。

## .NET 相对 main 的 10% 门槛

比较同一个执行器上同一个线程的等价工作。每项用独立程序集加载 main 与候选实现，反射绑定在计时前完成。先各预热 4 批，再以交替的先后顺序采集 41 对，每批 2048 次。每个进程取候选耗时除以 main 耗时的配对中位数。最终对 3 个独立进程的结果再取中位数，各项须不高于 1.10。记录批次 P95 观察尾部波动，门槛仅适用于中位数。计量的是墙钟时间，调频、抢占和 GC 仍会影响数据。

本机 macOS ARM64、.NET 8 Release 结果如下。1.00 表示两版等速。worker 在没有 SynchronizationContext 的同一线程完成，覆盖服务端常用路径，不计线程池排队时间。

| 等价路径 | 本版 / main |
| --- | ---: |
| 同步 async 返回 | 0.7701 |
| 共享挂起，有同步上下文 | 0.8983 |
| 共享挂起，无同步上下文 | 0.9838 |
| 四个等待者 | 0.2130 |
| 两个已完成操作 WhenAll | 0.1548 |
| 作用域句柄 | 0.7603 |
| 加载资源 | 0.7151 |
| 带取消令牌的正常加载 | 0.7419 |
| 加载再 await 一层 | 0.7399 |
| 预置 AsyncLocal，ConfigureAwait(false) | 0.0511 |

最后一项的 main 在自定义同步上下文上可能排队，计量包含等待这次完成的开销，不能将差异解释为 AsyncLocal 读写耗时。ctrl 和 baseline 仅为计量对照。main 无独占 API，独占路径单独核验分配和回收。

## 独立进程复测

各格依次为 main、上一版、本版的 ns/op，开启 GC。桌面每版两个独立进程的批次中位数取平均。此表用于观察进程间差异，不能用两列均值相除重建上面的逐批比值。

| 场景 | .NET 8 ARM64 | Unity macOS Mono | iPhone X IL2CPP |
| --- | ---: | ---: | ---: |
| 同步 async | 8.8 / 6.4 / 6.3 | 135.4 / 117.9 / 113.0 | 363.6 / 113.8 / 113.3 |
| 共享挂起 | 120.7 / 141.3 / 99.9 | 697.1 / 480.7 / 465.4 | 1752.2 / 1104.1 / 1029.9 |
| 独占挂起 | — / 207.2 / 150.8 | — / 656.2 / 628.5 | — / 1274.5 / 1305.8 |
| 四个等待者 | 2220.9 / 526.0 / 486.0 | 2625.0 / 1791.9 / 1784.3 | 7059.6 / 3653.0 / 3400.8 |
| 资源加载 | 280.8 / 219.3 / 202.3 | 2273.5 / 1205.4 / 1167.2 | 5758.8 / 3140.6 / 3179.8 |
| 加载再 await 一层 | 385.7 / 345.2 / 284.9 | 2846.4 / 1596.8 / 1556.8 | 7531.5 / 4095.7 / 4093.0 |

计时段停用 GC 后，macOS Mono 共享挂起为 516.8 / 415.2 / 400.2，iPhone 为 1469.4 / 922.3 / 897.5。iPhone 资源加载由上一版 2721.8 增至 3072.9，增幅 12.9%，仍低于 main 的 4276.0。iPhone 开启 GC 时独占挂起较上一版增加 2.5%。单次移动端运行无法排除设备温度及调频影响。

## 如何复测

固定 main 为 90bc48802efc2543faa4a48b61f981732fc04183，before 为 855f34b76b1d9b2af93a84a59daf835f10c60207，task-free 为本次候选。传入两个基线的只读源码目录。脚本只在临时目录生成比较用的三份输出，最后清理。

```sh
pwsh -NoProfile -File Tools~/Core/OperationCosts/Compare.ps1 -Main /path/to/main -Previous /path/to/previous
```

独立进程按 main、before、候选、候选、before、main 顺序运行，关闭 .NET 分层编译。每项预热 1024 次，另测 512 次分配，强制回收后计时 31 批，每批 1024 次。CSV 的分配列为 .NET 当前线程字节数或 Unity GC.Alloc 事件数除以 512。资源测试含手动完成加载器、作用域与释放，无磁盘和网络。单独进程内的 single 和 singleAmbient 必须同时为 0 B、0 次回收。

Unity 6000.6.5f1 ARM64 Development Player 使用独立工程，将 [OperationCostsPlayer.cs](../Tools~/Core/OperationCosts/OperationCostsPlayer.cs) 挂到首场景并引用 Core、Unity 程序集。main 不定义 EJOY_OPERATION_CANDIDATE，两版分支定义该符号。探针会临时停用 GC，完成后退出。本轮实跑三版 macOS 和本版 iPhone X（iOS 16.7.16），沿用同设备同配置的两份 iPhone 基线日志，各版一次。Unity 使用独立进程，未使用 .NET 程序集配对驱动。Android 真机按计划跳过。

## 回归与压力测试

- Unity EditMode 3817 通过、10 跳过。EJOY_UNSAFE_STRING 配置 3823 通过、4 跳过。另跑 10 项含资源包、签名内容及 LAN，覆盖 3 个显式用例。PlayMode 44 通过，SDK 联调 1 通过，12 个 Runtime 程序集通过无 Task 检查。测试组有重叠。
- 本地六组 .NET 测试通过 1063 项，macOS 跳过 1 项 Windows 独占文件锁测试，由 Windows CI 运行。服务端 45 项通过。
- 预热后 1 亿轮分配 0 B，正向对照 536 B。50 万轮竞争中正常完成 250024 次、取消 249976 次。5 万个挂起操作消费后热点池分别缓存 256 个，在用均为 0。
