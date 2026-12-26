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
- 首次挂起时创建共享结果。等待者各自通过 ReferencePool 租用状态机载体。恢复前先取出状态再归还载体，允许同步重入和接续挂起。共享结果不归池，支持多个等待者以及完成后重复读取。
- OperationSource 只完成一次。并发完成使用 TrySetResult、TrySetCanceled 或 TrySetException。等待者收到原始异常。读取未完成的 Result 会立即抛出 InvalidOperationException。取消保留令牌，正常取消在取结果时创建异常。
- GameOperation 默认捕获当前 SynchronizationContext。ConfigureAwait(false) 允许在完成线程继续执行。没有上下文时不能假定回到 Unity 主线程。不要依赖 AsyncLocal 隐式传播业务身份。明确传递操作上下文和取消令牌。
- 不需要等待的 void 边界可以调用 Forget()，它记录未处理的非取消异常。可靠释放、提交、退出流程应显式 await。
- 游戏帧等待复用 UnityEngine.Awaitable.NextFrameAsync。游戏时间继续使用 ITimerManager。每帧逻辑优先使用预加载、同步借用、事件和预算调度器。

## 复测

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

保留独立分支，待目标设备 IL2CPP 运行验证、跨线程与取消压力测试、长时间内存测试、下游接口迁移演练、最新 main 回归及发布评审完成后，再决定合并和处理 main 后续新增的 Task 调用。不要将实验分支用作常规功能开发基线。
