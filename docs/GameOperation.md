# 无 Task 运行时实验分支

`feature/task-free` 从 `main` 的 `90bc48802efc2543faa4a48b61f981732fc04183` 分出。该分支用于验证异步实现，后续常规功能在 `main` 开发。尚未发布或合并。依赖旧版签名、反射返回类型或预编译 DLL 的项目需要重新编译和适配。

## 适用范围

12 个 UPM Runtime 程序集使用 Core 的 `GameOperation` 与 `GameOperation<T>`。Unity 专有的 PlayerLoop 等待继续用 Unity Awaitable。NUnit 的测试入口、独立 ASP.NET 宿主、数据库和 WebSocket API 保留各自要求的异步契约。现有 `ScheduledTask` 是帧预算调度器的版本化句柄。自定义异步方法生成器的 `Task` 属性是 C# 编译器要求的名称，其类型是 GameOperation。

## 迁移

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
| Task.WhenAll | GameOperation.WhenAll，输入为已启动的无返回值操作列表 |
| Task.Run | GameOperation.Run，用于同步后台工作，避免传入 async 委托 |
| Task.Delay | GameOperation.Delay，单位为毫秒，服务轮询使用真实时间 |
| Func&lt;Task&gt; | Func&lt;GameOperation&gt; |

资源、场景、内容、RPC、MVVM、匹配、组队、社交、云存档及在线 SDK 的实现者和测试替身都要更新签名。业务层若需要标准 Task 互操作，在业务程序集的 async 方法中直接 await 返回值即可。

## 所有权与线程

- 同步成功结果直接保存在结构体。default 表示已完成并返回默认值。要表达尚无操作，使用可空类型。避免把结构体转换为 object、接口或通过引用相等判断共享操作。
- 首次挂起时创建共享结果。框架内部等待者通过 ReferencePool 租用状态机载体。恢复前先取出状态再归还载体，允许同步重入和接续挂起。共享结果不归池，支持多个等待者以及完成后重复读取。
- OperationSource 只完成一次。并发完成使用 TrySetResult、TrySetCanceled 或 TrySetException。等待者收到原始异常。读取未完成的 Result 会立即抛出 InvalidOperationException。取消保留令牌，正常取消在取结果时创建异常。
- GameOperation 默认捕获当前 SynchronizationContext。ConfigureAwait(false) 允许在完成线程继续执行。没有上下文时不能假定回到 Unity 主线程。不要依赖 AsyncLocal 隐式传播业务身份。明确传递操作上下文和取消令牌。
- 不需要等待的 void 边界可以调用 Forget()，它记录未处理的非取消异常。可靠释放、提交、退出流程应显式 await。
- 游戏帧等待复用 UnityEngine.Awaitable.NextFrameAsync。游戏时间继续使用 ITimerManager。每帧逻辑优先使用预加载、同步借用、事件和预算调度器。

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
- 帧等待至少经过一次 Timer 更新。帧内重入创建的等待从后续更新起计数。令牌取消由计时器的下一次更新处理，清空计时器和关闭模块也会取消未完成的等待。自定义 ITimerManager 实现需要增加此方法。
- 框架内部的 awaiter 复用状态机载体。外部 awaiter 使用独立的一次性回调，防止重复通知误唤醒其他操作。同步嵌套调用达到 32 层时在当前线程排队，外层返回前继续派发。关闭调度上下文前应先取消并排空所属操作。上下文拒绝派发时记录错误，其他等待者继续收到通知。
- 匹配和在线会话只在内部 HTTP 等待使用单消费者。公开结果继续支持共享。WhenAll 复用 BufferPool 保存已启动的操作，按有效长度读取，在完成后归还快照。

## 单消费者性能探针

在独立验证进程执行，探针会手动驱动计时器。

```sh
dotnet run --project Tools~/Core/EjoyFramework.Core.OperationProbe.csproj -c Release -- 10000000
```

Unity Development Player 将 [GameOperationProbe.cs](../Tools~/Core/GameOperationProbe.cs) 放入验证程序集，主线程调用 `GameOperationProbe.Run(100000, new EjoyFramework.Core.Unity.UnityAllocationProbe(), UnityEngine.Debug.Log)`。每轮传递一个异步值，依次等待 1 次和 2 次 Timer 更新，检查过期生产者，最后组合两个已完成操作。预热 256 轮。正向对照必须检出分配，计量阶段验证结果总和、时序、分配量和计时器归零。

| 环境 | 计量轮数 | 对照 | 计量分配 |
| --- | ---: | ---: | ---: |
| .NET 8 Release，macOS ARM64 | 10,000,000 | 536 B | 0 B |
| Unity 6000.6.5f1 macOS Mono Development Player | 100,000 | 1 次 | 0 次 |
| Unity 6000.6.5f1 Android ARM64 IL2CPP，Xiaomi 2201123C，Android 15 | 100,000 | 1 次 | 0 次 |

同一 Android 探针中，使用共享完成源加一次挂起恢复仍为 2 次分配。以上指标限预热后的单消费者成功路径和已完成组，不包含取消异常、网络 IO、第三方等待者、池增长或 Unity 整帧。实际 PlayerLoop 时序另由 `FrameworkBootstrapTests.TimerComponent_ResumesOnTheRequestedPlayerLoopFrame` 验证。

## 共享操作复测

```sh
dotnet test Tools~/Core/EjoyFramework.Core.Requirements.Tests.csproj -c Release
pwsh -NoProfile -File Tools~/Repository/Test-TaskFreeRuntime.ps1 -ScriptAssemblies /path/to/UnityProject/Library/ScriptAssemblies
```

第二项在使用本分支完成 Unity 编译后运行，读取各 Runtime asmdef 对应 DLL 的类型引用。检查范围包含编译器生成的异步构建器，排除 Editor、测试与独立宿主。测试入口见 [GameOperationTests](../Tests/Editor/Core.Tests/GameOperationTests.cs)。

macOS ARM64、.NET 8 Release，同一个手动完成的加载器，预热 64 次后重复 512 次。成功路径包含作用域创建、一次加载与释放。给结构体结果使用强类型消费，避免计量器本身装箱。下表单位是计量线程每次调用分配的字节。

| 路径 | main 基线 | 实验分支 |
| --- | ---: | ---: |
| 返回已有对象 | 72 | 0 |
| 同步完成的外层 async | 72 | 0 |
| 完成源加一次挂起恢复 | 208 | 144 |
| 资源作用域加载 | 896 | 536 |
| 资源作用域加载加外层 await | 1,008 | 608 |
| 传入可取消令牌并正常完成 | 960 | 720 |
| 已取消，检查状态 | 216 | 72 |
| 已取消，消费异常 | 768 | 616 |

Unity 6000.6.5f1 macOS Mono Development Player 使用 UnityAllocationProbe，每次刻意分配的正向对照为 1 次。同步成功及同步 async 均为 0 次。完成源加一次挂起恢复为 2 次。资源作用域句柄、异步加载、加外层 await 分别为 7、8、9 次。Unity 指标是分配次数，不能换算成 .NET 字节。取消注册、共享结果、后台委托、计时器、异常和业务回调仍可能分配。

## 合并前验证

保留独立分支，待 iOS IL2CPP 真机验证、跨线程与取消压力测试、长时间内存测试、下游接口迁移演练、最新 main 回归及发布评审完成后，再决定合并和处理 main 后续新增的 Task 调用。不要将实验分支用作常规功能开发基线。
