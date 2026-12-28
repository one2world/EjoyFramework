# 无 Task 运行时 Release

主线已整合 `feature/task-free` 与 `96a25acc4914399a969ad530dd4ef2190e35d51d` 的业务修复。UPM 包版本号未变，依赖旧版签名、反射返回类型或预编译 DLL 的项目需要重新编译和适配。

项目接入时在 Packages/manifest.json 中将 com.ejoy.framework 指向 `https://github.com/one2world/EjoyFramework.git#<完整提交 SHA>`。解析后核对 Packages/packages-lock.json 的 hash，重新编译所有调用方。回退时恢复原依赖和对应的调用方代码。

[分支历史 CPU、分配与回归记录](GameOperationCosts.md) · [原 Task 接口到 GameOperation的签名变化](GameOperationMigration.csv)

## 适用范围

12 个 UPM Runtime 程序集使用 Core 的 `GameOperation` 与 `GameOperation<T>`。Unity 专有的 PlayerLoop 等待继续用 Unity Awaitable。NUnit 的测试入口、独立 ASP.NET 宿主、数据库和 WebSocket API 保留各自要求的异步契约。现有 `ScheduledTask` 是帧预算调度器的版本化句柄。自定义异步方法生成器的 `Task` 属性是 C# 编译器要求的名称，其类型是 GameOperation。

## 迁移

自定义 `IMatchmakerTransport` 的运行时实现和测试替身必须一起迁移。将 `ExchangeAsync` 返回类型改为 `EjoyFramework.Core.Scheduling.GameOperation<MatchmakingResult>`。同步测试替身用 `GameOperation.FromResult(result)`。已有异步实现可继续等待外部 API，保留原超时、取消和异常逻辑。依赖系统 Task 的第三方接口应由项目在边界处适配。

`AssetBundleLoader.PinBundleAsync` 可直接等待。完成时如果仍处于捕获的上下文，回调可以同步执行。分析耗时时请区分回调业务、异步调度和资源读取，不要将整个完成栈当作调度自耗。

```csharp
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Resource;
using System.Threading;

static async GameOperation<T> LoadAsync<T>(ResourceScope scope, string name,
    CancellationToken token) where T : class
{
    return await scope.LoadAssetAsync<T>(name, token);
}
```

如果方法只返回另一个操作，可直接返回 `scope.LoadAssetAsync<T>(name, token)`，省去外层状态机。资源作用域继续拥有借用资源。离开时等待 `scope.ReleaseAsync()` 后再销毁其依赖。

| 原有用法 | 分支用法 |
| --- | --- |
| Task / Task&lt;T&gt; | GameOperation / GameOperation&lt;T&gt; |
| Task.CompletedTask | GameOperation.Completed |
| Task.FromResult(value) | GameOperation.FromResult(value) |
| TaskCompletionSource&lt;T&gt; | OperationSource&lt;T&gt;，等待 source.Operation |
| RunContinuationsAsynchronously | new OperationSource&lt;T&gt;(deferContinuations: true) |
| Task.WhenAll | GameOperation.WhenAll，支持无返回值列表和同类型结果列表 |
| Task.Run | GameOperation.Run，用于同步后台工作，避免传入 async 委托 |
| Task.Delay | GameOperation.Delay，单位为毫秒，服务轮询使用真实时间 |
| Func&lt;Task&gt; | Func&lt;GameOperation&gt; |

资源、场景、内容、RPC、MVVM、匹配、组队、社交、云存档及在线 SDK 的实现者和测试替身都要更新签名。业务层若需要标准 Task 互操作，在业务程序集的 async 方法中直接 await 返回值即可。

## 所有权与线程

- 同步成功结果直接保存在结构体。default 表示已完成并返回默认值。要表达尚无操作，使用可空类型。避免把结构体转换为 object、接口或通过引用相等判断共享操作。
- 首次挂起时创建共享结果。独立 .NET 首次等待共享操作时将挂起状态保存在结果对象内。Unity 和独占路径通过 ReferencePool 租用状态机载体。恢复前先取出状态并清空存储，允许同步重入和接续挂起。共享结果不归池，支持多个等待者以及完成后重复读取。
- OperationSource 只完成一次。并发完成使用 TrySetResult、TrySetCanceled 或 TrySetException。等待者收到原始异常。读取未完成的 Result 会立即抛出 InvalidOperationException。取消保留令牌，正常取消在取结果时创建异常。
- GameOperation 默认捕获当前 SynchronizationContext。ConfigureAwait(false) 允许在完成线程继续执行。没有上下文时不能假定回到 Unity 主线程。不要依赖 AsyncLocal 隐式传播业务身份。明确传递操作上下文和取消令牌。
- 不需要等待的 void 边界可以调用 Forget()，它记录未处理的非取消异常。可靠释放、提交、退出流程应显式 await。
- 游戏帧等待复用 UnityEngine.Awaitable.NextFrameAsync。游戏时间继续使用 ITimerManager。每帧逻辑优先使用预加载、同步借用、事件和预算调度器。

## 上下文与生命周期

在 Unity 中，默认按同步上下文派发续体。帧热路径不自动隔离 AsyncLocal。需要隔离的请求从入口调用 `OperationContext.RunIsolated(() => FetchAsync(token))`，让框架异步方法在首次执行及恢复时捕获和还原 ExecutionContext。委托应直接返回异步方法，避免在委托本身修改环境。独立 .NET 进程默认启用逻辑上下文流转。显式抑制 ExecutionContext 流转时，.NET 续体使用完成线程的环境，返回后恢复该线程原有的逻辑上下文。ConfigureAwait(false) 仅控制同步上下文派发。

- 在主线程销毁前先取消并等待业务操作，再关闭框架。框架结束会话时撤销已投递、尚未被目标同步上下文领取的框架续体，旧上下文的迟到投递无效。此机制不终止已运行的工作、外部等待者或未绑定同步上下文的后台任务。
- 目标拒绝 Post 时，框架构建器将错误传给外层操作，避免在错误线程执行 Unity 代码。此时被拒绝的状态机不会恢复，不能依赖其内部 finally 收尾。为资源设置外部所有者，在关闭同步上下文前主动释放。手写回调和第三方构建器自行管理拒绝和销毁。
- `ReferencePool.OperationCapacity` 默认每个封闭异步类型缓存 256 个空闲对象。创建池时还受正值 DefaultMaxCapacity 约束。调整异步上限会立即裁剪空闲对象。在低内存或切场景时可调用 `ReferencePool.TrimOperations()`，活动租约继续有效。上限按类型独立计算，队列底层数组和业务持有的结果仍可能占用内存。
- `BackgroundWorkQueue(concurrency, capacity)` 用于同步文件或 CPU 工作，按优先级从高到低、同级先进先出。容量只计算等待项，超限返回失败操作。RunningCount 和 PendingCount 可供监控。Dispose 取消排队项，已获准的工作继续运行，执行中需主动检查令牌。ContentStore 跨实例共用 2 个执行名额与 128 个等待位。不要在队列内阻塞等待同一队列的其他工作。

## 组合与独立取消

```csharp
static async GameOperation<int[]> LoadPair(GameOperation<int> left,
    GameOperation<int> right, CancellationToken token)
{
    var both = GameOperation.WhenAll(new[] { left, right });
    return await both.WithTimeout(3000, token);
}
```

- WhenAll 在调用时保存输入，等待全部结束，结果按输入顺序返回。失败优先于取消。两个已成功完成的无返回值操作走同步路径。
- WhenAny 接收非空的共享无返回值操作列表。返回完成项索引，失败或取消也能胜出。再次 await 对应操作以取得异常。只解除其余监听，底层工作保留。
- WaitAsync(token) 和 WithTimeout(milliseconds, token) 只停止本次等待。超时抛出 TimeoutException，取消保留令牌。已完成的输入优先返回。需要终止请求时将令牌传给生产者。独占操作先 Preserve 一次再共享。
- 这些组合支持服务请求。数组、注册、计时器和失败异常可能分配。帧内独占等待继续使用 SingleUseOperation。

## 单消费者与跨帧等待

| 需求 | 选择 |
| --- | --- |
| 多人等待同一次加载、重复读取、共享释放 | `GameOperation<T>` / `OperationSource<T>` |
| 只有一个等待者的内部请求 | `SingleUseOperation<T>` / `SingleUseSource<T>.Rent()` |
| 等待一次或多次框架更新 | `ITimerManager.WaitFramesAsync` 或 `TimerComponent.WaitFramesAsync` |
| Unity 原生下一帧或特定 PlayerLoop 阶段 | Unity Awaitable |

```csharp
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Timer;

static async SingleUseOperation<int> ReadLater(
    ITimerManager timers, SingleUseOperation<int> input, CancellationToken token)
{
    int value = await input;
    await timers.WaitFramesAsync(2, token);
    return value;
}
```

- 每次租用都生成新的版本标识。将生产者结构体按值保存在回调中。迟到的 TrySetResult、TrySetException 或 TrySetCanceled 返回 false。不要在回调中读取已指向下一次请求的可变字段。
- 一个操作只消费一次。GetAwaiter 会占用消费权，GetResult 在成功、失败和取消时都归还池槽。只查询状态时读取操作本身的 IsCompleted。不要丢弃单消费者操作。如果需要多个等待者，首次使用前调用一次 Preserve，之后共享返回的 GameOperation。
- 创建回调或启动请求时若同步抛出异常，生产者在尚未交付操作时调用 TryAbandon 归还池槽。交付后应确保每条终止路径都完成操作。不要把池化操作用作长期缓存。
- 帧等待至少经过一次 Timer 更新。帧内重入创建的等待从后续更新起计数。令牌取消由计时器的下一次更新处理，清空计时器和关闭模块也会取消未完成的等待。自定义 ITimerManager 可继续仅实现原有回调方法。需要帧等待时同时实现 IFrameWaitScheduler，保证移除和关闭时结束所有等待。只支持回调的实现调用扩展方法会立即抛出 NotSupportedException，不会遗留等待。
- 独占操作的框架内部 awaiter 复用状态机载体。外部 awaiter 使用独立的一次性回调，防止重复通知误唤醒其他操作。同步嵌套调用达到 32 层时在当前线程排队，外层返回前继续派发。关闭调度上下文前应先取消并排空所属操作。上下文拒绝派发时记录错误，其他等待者继续收到通知。
- 匹配和在线会话只在内部 HTTP 等待使用单消费者。公开结果继续支持共享。WhenAll 复用 BufferPool 保存已启动的操作，按有效长度读取，在完成后归还快照。

## 资源与组合等待

LoadAssetOnceAsync 沿用 ResourceScope 的加载、取消和释放逻辑。Once 表示只消费一次异步结果，资源使用权仍属于作用域。BundleLease 提供同名方法。要重复读取结果，请调用 LoadAssetAsync，或在首次等待前调用一次 Preserve。不要把同一个池化操作传给组合等待的两个参数。

```csharp
using EjoyFramework.Core.Resource;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Timer;
using System.Threading;

static async SingleUseOperation Preload(ResourceScope scope, ITimerManager timer, CancellationToken token)
{
    await scope.LoadAssetOnceAsync<UnityEngine.GameObject>("Prefabs/Hero", token);
    var first = timer.WaitFramesAsync(1, token);
    var second = timer.WaitFramesAsync(2, token);
    await SingleUseOperation.WhenAll(first, second);
}
```

两个等待在调用 WhenAll 前已启动，合计等待两次更新。即使第一项失败或取消，组合操作仍会消费第二项，优先报告非取消异常。多项共享操作继续用 GameOperation.WhenAll。多个订阅者复用 ListPool，最后一个回调派发完毕后归还列表。共享结果可重复读取，完成源仍会分配。

跨线程取消时只向主线程发送原加载句柄的取消回调。已归还的观察者可安全绑定其他请求。调用方仍须等待操作完成，并在资源不再使用时释放作用域。

## 单消费者性能探针

下方历史数字及 Release 记录对应上一轮分支验收，基于 69e03aa 及之前的实现。本轮数据见 [A/B 复测](GameOperationCosts.md)。

在独立验证进程执行，探针会手动驱动计时器。

```sh
dotnet run --project Tools~/Core/EjoyFramework.Core.OperationProbe.csproj -c Release -- 100000000 500000
```

Unity Development Player 将 [GameOperationProbe.cs](../Tools~/Core/GameOperationProbe.cs) 放入验证程序集，主线程调用 `GameOperationProbe.Run(100000, new EjoyFramework.Core.Unity.UnityAllocationProbe(), UnityEngine.Debug.Log)`。每轮传递一个异步值，依次等待 1 次和 2 次 Timer 更新，检查过期生产者，最后分别组合两个已完成的单消费者操作及两个共享操作。预热 256 轮。正向对照必须检出分配，计量阶段验证结果总和、时序、分配量和计时器归零。计量区间外比对 ReferencePool 各类型的在用数和新增数。第二个命令行参数启用独立的跨线程竞争测试，包含异常分配，不计入稳态结果。

| 环境 | 计量轮数 | 对照 | 计量分配 |
| --- | ---: | ---: | ---: |
| .NET 8 Release，macOS ARM64 | 100,000,000 | 536 B | 0 B |
| Unity 6000.6.5f1 macOS Mono Development Player | 100,000 | 1 次 | 0 次 |
| Unity 6000.6.5f1 iOS ARM64 IL2CPP Development Player，iPhone X，iOS 16.7.16 | 100,000 | 1 次 | 0 次 |
| Unity 6000.6.5f1 Android ARM64 IL2CPP Development Player，Xiaomi 2201123C，Android 15 | 100,000 | 1 次 | 0 次 |

Android、iOS 和 macOS 上，共享完成源加一次挂起恢复仍为 2 次分配。以上指标限预热后的单消费者成功路径和已完成组，不包含取消异常、网络 IO、第三方等待者、池增长或 Unity 整帧。实际 PlayerLoop 时序另由 `FrameworkBootstrapTests.TimerComponent_ResumesOnTheRequestedPlayerLoopFrame` 验证。

## 共享操作复测

```sh
dotnet test Tools~/Core/EjoyFramework.Core.Requirements.Tests.csproj -c Release
pwsh -NoProfile -File Tools~/Repository/Test-TaskFreeRuntime.ps1 -ScriptAssemblies /path/to/UnityProject/Library/ScriptAssemblies
```

第二项在使用本分支完成 Unity 编译后运行，读取各 Runtime asmdef 对应 DLL 的类型引用。检查范围包含编译器生成的异步构建器，排除 Editor、测试与独立宿主。测试入口见 [GameOperationTests](../Tests/Editor/Core.Tests/GameOperationTests.cs)。

macOS ARM64、.NET 8 Release，同一个手动完成的加载器，预热 64 次后重复 512 次。成功路径包含作用域创建、一次加载与释放。给结构体结果使用强类型消费，避免计量器本身装箱。下表单位是计量线程每次调用分配的字节。

| 路径 | main 基线 | 当前分支 |
| --- | ---: | ---: |
| 返回已有对象 | 72 | 0 |
| 同步完成的外层 async | 72 | 0 |
| 完成源加一次挂起恢复 | 208 | 144 |
| 资源作用域加载 | 896 | 536 |
| 资源作用域加载加外层 await | 1,008 | 608 |
| 传入可取消令牌并正常完成 | 960 | 536 |
| 已取消，检查状态 | 216 | 72 |
| 已取消，消费异常 | 768 | 616 |

单消费者 LoadAssetOnceAsync 使用同一装载器，带或不带可取消令牌均为 464 B，与直接使用作用域句柄相同。共享路径带令牌从此前的 720 B 降到 536 B。

Unity 6000.6.5f1 macOS Mono、Android 与 iOS IL2CPP Development Player 使用 UnityAllocationProbe，每次刻意分配的正向对照为 1 次。同步成功及同步 async 均为 0 次。完成源加一次挂起恢复为 2 次。资源作用域句柄、异步加载、加外层 await 分别为 7、8、9 次。LoadAssetOnceAsync 为 7 次。传入可取消令牌后，单消费者和共享加载分别为 12、13 次。Unity 指标是分配次数，不能换算成 .NET 字节。取消注册、共享结果、后台委托、计时器、异常和业务回调仍可能分配。

## 上一轮 Release 验收记录

[跨平台工作流](https://github.com/one2world/EjoyFramework/actions/runs/51897249164) 对应提交 `22611febf3993fdf5352c06a4402c5855d5fb126`。与 Android 和 iOS 探针所用版本相比，运行时及探针源码均未变化。

- 默认 EditMode 3,806 通过，10 跳过。启用 EJOY_UNSAFE_STRING 后 3,812 通过，4 跳过。显式运行资源包、内容发布及本机回环测试共 10 项通过。按完整测试名称去重，只有 Windows 文件锁测试未在 macOS 覆盖。
- [Windows 文件锁测试](https://github.com/one2world/EjoyFramework/actions/runs/51897249164/job/160452182193) 在 windows-latest 的 .NET 8 上复用 Unity 测试源码。独占文件后分别验证内存映射与整块读取失败的原因及内部异常。GitHub Actions 读取 TRX，只有指定用例恰好通过一次才算成功。实测 1 项通过，0 跳过。该项使用 CoreCLR，未运行 Windows Unity Player。
- PlayMode 44 项通过。独立 SQLite 服务与 Unity SDK 联调 1 项通过。六组 .NET 测试在 macOS 上共 1,050 项通过，跳过 1 项 Windows 文件锁用例，服务端集成测试 45 项通过，PostgreSQL 配置另跑 27 项通过。三进程 UDP 弱网测试覆盖传输、60 Hz 和 30 Hz 权威同步。12 个 Runtime 程序集的标准 Task 类型引用检查通过。
- P0 版本预热后运行 5 亿轮，分配 0 B。最终版本另外运行 1 亿轮，分配 0 B，未增加池对象或占用计时器。最终 50 万轮跨线程测试完成 250,025 次，取消 249,975 次，没有重复完成或迟到写入成功。
- 旧版 ITimerManager 通过回调实现编译和运行测试。资源作用域、组队、匹配与 SDK 的迁移通过框架内测试验证。下游项目没有切换依赖。
- Android 真机复测使用候选版最终 APK。每轮均值 16.527 微秒，结束时活动计时器为 0。启动阶段记录了 Play Asset Delivery 的 AssetPackManager 类缺失提示，探针未使用该模块。已核对正向对照、计量结果与末项 HTTP 桥接输出，测试后已卸载探针。

常规开发仍使用 main。合并需另行评审当时的主线差异、消费项目兼容性与平台实测结果。
