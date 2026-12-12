# Framework 目录与命名规范

**新增功能必须先遵守现有目录和命名。** 若认为现有结构不合适，先按当前规范完成接入，再通过单独、完整的重构统一调整；不得由一个新模块先建立另一套规则。

## 目录先按层，再按模块

包内目录不重复 `EjoyFramework.` 前缀：使用 `Runtime/Core`、`Runtime/Core.Unity`、`Runtime/GamePlay`，Editor 和 Tests 下的层目录同样遵守此规则。命名空间、程序集名称及 `.asmdef` 文件名保留 `EjoyFramework` 前缀，用于标识公共 API 和程序集归属；目录名不要求与程序集全名相同。

| 内容 | 位置 | 命名空间与程序集 |
|---|---|---|
| 平台无关基础功能 | `Runtime/Core/<Module>/` | 命名空间通常为 `EjoyFramework.Core.<Module>`；默认归 Core |
| Unity 基础适配 | `Runtime/Core.Unity/<Module>/` | 命名空间和程序集使用 `EjoyFramework.Core.Unity` |
| 平台无关玩法 | `Runtime/GamePlay/<Module>/` | 遵循所在玩法模块的命名空间和 asmdef |
| Unity 玩法适配 | `Runtime/GamePlay.Unity/<Module>/` | 遵循现有 GamePlay.Unity 层约定 |
| 编辑器代码 | `Editor/Core.Unity.Editor/<Module>/` 或对应 GamePlay 编辑器层 | 跟随所属编辑器层 |
| Core EditMode 测试 | `Tests/Editor/Core.Tests/<Module>/` | 加入 `EjoyFramework.Tests`；命名空间可用 `EjoyFramework.Tests.<Module>` |
| Core PlayMode 测试 | `Tests/Runtime/Core.Tests.PlayMode/<Module>/` | 加入 `EjoyFramework.Tests.PlayMode`；命名空间可用 `EjoyFramework.Tests.PlayMode.<Module>` |
| 包的可导入示例 | `Samples~/<Demo>/` | 保留既有示例命名空间与 GUID，避免破坏消费者引用 |
| 项目外部验证工具 | `Tools~/<Module>/` | csproj 文件名与输出程序集名一致；单独管理构建和测试产物 |
| 依赖 Unity 默认程序集的集成测试 | `Tests~/Unity/Assets/Tests/Editor/` | 独立测试工程；测试程序集引用包，包不引用测试工程 |

物理目录和程序集不是一一对应关系。确需隔离依赖的模块可以参照 `Core/Blobs/`，在层内模块目录放置独立 asmdef；不要因此在 Runtime 根下增加 `Core.<Module>` 目录。新 asmdef 必须有实际的依赖隔离用途。

层目录下不设与层同义的中间目录（`Base`、`Common`、`Kernel`、`Foundation`、`Core` 之类）：这类名字不提供分类信息，还会让目录与命名空间对不上。层根命名空间（如 `EjoyFramework.Core`）的内核类型直接放在层目录根，基础设施按主题建子目录（如 `Core/Text`、`Core/Pooling`）。新建目录前先确认名字与父目录、所在层不同义。

已有 `Core.Jobs.Unity` 等历史例外在专门重构之前保持兼容，不作为新增模块另起根目录的依据。本文不批量搬迁这些既有模块。

## 类型与文件命名

- 目录、文件、类型使用现有 PascalCase 风格；接口以 `I` 开头，私有字段沿用 `m_` 前缀。
- 普通类型文件以其主要类型命名；Unity MonoBehaviour 文件必须与类型名一致。分部类使用已有的 `Type.Part.cs` 风格。
- Core 内按模块分命名空间；Core.Unity 的模块子目录不额外创造 `<Module>.Unity` 命名空间。
- Unity 适配类型用有业务含义的 `XxxComponent`、`XxxHelper`、`XxxView` 等现有后缀，菜单放在 `EjoyFramework/Core/...` 或对应层。
- 示例中的局部数据类型、内部辅助系统可与示例入口放在同一文件；不要把示例专属类型提升为 Framework 公共 API。
- asmdef 的 `name`、文件名、消费者引用必须一致；`rootNamespace` 采用该程序集现有约定。

<a id="naming-migration"></a>

## 公共 API 命名与升级对照（未发布）

使用游戏引擎和 C# 的常用术语。帧回调沿用 Unity 的时间名，其他时长写明单位。区分目标值和实测值、请求和结果、容量和已用数量。布尔属性应说明能保证什么，例如 `HasValidServerEndpoint` 只检查主机名非空和端口范围，不能据此判断服务器可达。

升级时先更新接口实现、测试替身和类型引用，再检查命名实参、反射字符串与编辑器菜单。部分具体类型保留了标为 `Obsolete` 的转发成员。接口和类型名变更需要重新编译消费项目。

| 范围 | 原名称 | 新名称及含义 |
|---|---|---|
| 帧回调 | `elapseSeconds`、`realElapseSeconds` | `deltaTime`、`unscaledDeltaTime`，单位为秒 |
| 固定步长回调 | `fixedElapseSeconds`、`realFixedElapseSeconds` | `fixedDeltaTime`、`fixedUnscaledDeltaTime` |
| BaseComponent | `FrameRate`、`GameSpeed` | `TargetFrameRate`、`TimeScale` |
| 暂停与恢复 | `IsGamePaused`、`IsNormalGameSpeed`、`ResetNormalGameSpeed()` | `IsPaused`、`IsDefaultTimeScale`、`ResetTimeScale()` |
| ILocalizationManager | `DictionaryCount` | `EntryCount` 统计本地化条目 |
| IServerTimeManager | `Synced`、`OffsetMillis`、`NowUnixMillis` | `IsSynchronized`、`ClockOffsetMs`、`UnixTimeMs` |
| ITargetableUnit、UnitModel、TargetInfo | `Progress` | `PathProgress` 用于沿路径排序，不要求归一化 |
| IAbilitySystem | `GetCooldownRemaining` | `GetRemainingCooldownSeconds` |
| 技能和效果 | `Cooldown`、`Duration`、`Period`、`RemainingTime` | `CooldownSeconds`、`DurationSeconds`、`PeriodSeconds`、`RemainingSeconds` |
| MechanismSpawnParams、MechanismTrigger | `Cooldown`、`Interval` | `CooldownSeconds`、`TriggerIntervalSeconds`。触发器的 `CooldownRemaining` 改为 `RemainingCooldownSeconds` |
| Tween | `Duration`、`Elapsed` | `DurationSeconds`、`ElapsedSeconds`，按单次循环计 |
| Recipe | `WithTime`、`CraftTimeSec` | `WithCraftDuration`、`CraftDurationSeconds` |
| ActivityDefinition | `DailyStartSec`、`DailyEndSec` | `StartSecondOfDay`、`EndSecondOfDay`，从 UTC 午夜起算，适用于每日和每周窗口 |
| MatchAssignment | `IsValid` | `HasValidServerEndpoint` |
| ServerQueryClient | `QueryEndpoint`、`TryGetResult` | `RequestServerInfo` 发起查询，调用 `Poll()` 推进握手。`TryGetLatestResult` 读取最近成功的缓存，新请求超时后可能仍有旧结果 |
| TickServerOptions | `CommandWindow`、`MaximumFrameBytes` | `CommandWindowSize`、`MaxInputFrameBytes`，后者限制输入帧大小 |
| ECS 和 Tick 服务器 | `TickInterval`、`MaxFrameDelta` | `TickIntervalSeconds`、`MaxFrameDeltaSeconds` |
| 网络时钟与插值 | `TickIntervalSec`、`SmoothedRttSec`、`InterpolationDelaySec` | `TickIntervalSeconds`、`SmoothedRttSeconds`、`InterpolationDelaySeconds` |
| NetworkClock | `EstimatedServerTimeSec`、`RenderTimeSec` | `EstimateServerTimeSeconds`、`CalculateRenderTimeSeconds` |
| 类型 | `LeaderboardBoard`、`FrameWorkTimeSampler`、`ProcedureGraphViewer` | `LeaderboardModel`、`FrameWorkloadSampler`、`ProcedureBrowser`。流程浏览器菜单为 `EjoyFramework/Core/Procedure/Browser` |

使用 C# 命名实参时同步替换参数名，例如 `commandWindowSize`、`maxFrameDeltaSeconds`、`tickIntervalSeconds`、`pathProgress`、`serverUnixTimeMs`、`startSecondOfDay`、`durationSeconds` 和 `delaySeconds`。网络时间参数中的 `Sec` 改为 `Seconds`。协议数据字段（如 `WorldSnapshot.ServerTimeSec`）保持原名。

### 存档删除结果

`ISaveStorageHelper.Delete(int)` 改为 `SaveSlotDeleteResult DeleteSlot(int slotId)`，`ISaveManager.DeleteSlot` 也返回该枚举。自定义存储实现需区分三种结果。主存档已删除且清理完成时返回 `Deleted`，主存档原本不存在且清理完成时返回 `NotFound`，任一清理失败时返回 `Failed`。文件存储会分别尝试删除主文件、备份和临时文件。存档格式不变。

```csharp
SaveSlotDeleteResult result = saveManager.DeleteSlot(slotId);
bool deleted = result == SaveSlotDeleteResult.Deleted;
bool slotIsEmpty = deleted || result == SaveSlotDeleteResult.NotFound;
```

旧的 `SaveComponent.Delete` 与 `FileSaveStorageHelper.Delete` 仅在结果为 `Deleted` 时返回 true。需要区分缺失和失败的调用方应直接检查枚举。

### Unity 序列化

组件通过 `FormerlySerializedAs` 读取旧字段 `m_FrameRate`、`m_GameSpeed`、`m_MaxFrameDelta`。自定义 Inspector 和按路径访问的工具应改用 `m_TargetFrameRate`、`m_TimeScale`、`m_MaxFrameDeltaSeconds`。移动脚本时保留对应的 .meta 和 GUID。

## ECS 的落位

```text
EjoyFramework/
  Runtime/
    Core/Ecs/                  # 独立 EjoyFramework.Core.Ecs 程序集
    Core.Unity/Ecs/            # 并入 EjoyFramework.Core.Unity
  Tests/
    Editor/Core.Tests/Ecs/     # 并入 EjoyFramework.Tests
    Runtime/Core.Tests.PlayMode/Ecs/
  Samples~/EcsDemo/                         # EjoyGame.Samples.EcsDemo，保留兼容命名
  Tools~/Ecs/                               # 独立 .NET 验证、基准
  Tests~/Unity/                             # 自包含 Unity 测试工程
```

ECS 内核的独立程序集保证其不引用 Unity 或其他框架模块。Unity 适配层依赖内核，反向依赖禁止。目录调整不改变 World 的实例所有权，也不把它改为全局 FrameworkModule。

`~` 是 UPM 忽略导入目录的约定，仅用于示例、独立工具和测试工程边界；Runtime、Editor、Tests 内现有层和模块命名保持不变。Game 自己的示例及工具仍按 Game 的目录规范管理。

## 迁移要求

搬迁文件时保留 `.meta` GUID，同步修改 asmdef、命名空间、示例、构建入口和文档。移除被合并的 asmdef 后，确认源码确实进入目标程序集。验证必须覆盖独立编译、Unity 编译和受影响的测试，不能只依赖文本替换成功。历史测试报告保留原始内容，迁移后的结果另存，避免混淆程序集边界。

2026-09-13 的目录前缀重构统一调整了 12 个层目录。映射前后 1,236 个 `.meta`、asmdef、asmref 文件的 SHA-256 一致；ECS 独立 .NET 测试 32 项通过。编辑器和 Core EditMode 测试对本机 Unity 6000.4.8f1 程序集的静态编译通过，保留原有 9 / 12 项警告。证据位于本地忽略目录 `Tools~/Ecs/TestResults/DirectoryNaming/`。

本次不声明 Unity 运行验证通过：unity-cli 当前没有可连接的 Editor，最近一次独立工程测试在许可证检查阶段以 198 退出。后续使用 `unity-cli test Tests~/Unity` 补齐验证。

2026-09-25 的 R1 重构取消了 `Runtime/Core/Base`、`Runtime/Core.Unity/Base`、`Editor/Core.Unity.Editor/Base`：130 个条目以 git 重命名上移到层根，`.meta` GUID 全部保留，仅删除 3 个无引用的文件夹 `.meta`；两个编辑器类型的命名空间由 `EjoyFramework.Core.Unity.Editor.Base` 改为层根 `EjoyFramework.Core.Unity.Editor`。unity-cli 全量 EditMode 2544/2545、PlayMode 41/41，与搬迁前一致。
