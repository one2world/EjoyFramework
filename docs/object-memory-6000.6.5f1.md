# Unity 6000.6.5f1 移动端 Take Sample 对照

本轮未取得新的真机 `.omem`。同一版本的官方 Editor 和工作台都能触发对象遍历崩溃。以下结果限于测试的 Development Player，不代表其他 Unity 版本的行为。

## 官方 Editor 的发送顺序

临时 Editor 脚本通过 ProfilerDriver.DirectIPConnect 连接本机记录器，调用 RequestObjectMemoryInfo。记录器先用已录制的 PlayerInfo 做回环测试，再通过 ADB 转发到 Android SysFirst。转发时不改动 Editor 消息。约 1.5 秒的请求间隔由测试脚本设置，并非 Editor 强制等待时间。

| Android 转发相对时间 | 方向 | 消息 |
| --- | --- | --- |
| 0.1 ms | Editor → Player | EnableCapture，4 字节零 |
| 0.3 ms | Editor → Player | SetEnabledCategories，空负载 |
| 0.4 ms | Editor → Player | SetMemoryRecordMode，4 字节零，随后发送连接信息 |
| 8.9 ms | Player → Editor | PlayerInfo v2 |
| 11.6 ms | Player → Editor | 连接信息 |
| 1494.7 ms | Editor → Player | ObjectMemory 请求，负载 `01 00 00 00` |

回环测试还确认关闭引用时负载为 `00 00 00 00`。工作台先等 PlayerInfo，再开启帧录制并等待主线程推进。官方 Editor 在本次实验中关闭了帧录制，仍触发同一遍历路径，因而开启帧录制并非复现所必需。

## 真机证据

独立测试包 `com.uprobe.omem1222` 使用 IL2CPP、ARM64、Development Build 和单相机场景。补齐内置模块并保留 ContentLoadModule 后进入主循环。最初缺少 ProcessResults 的启动崩溃不计入采样结果。

| 目标与入口 | 结果 |
| --- | --- |
| Android SysFirst，官方 Editor | libunity.so Build ID 3fda2bce6aba8eff，PC 0xfa6d20，上层 IterateLoadedEntities +344 |
| Android Probe，Web，开启引擎裁剪 | Build ID 5019ef0d8077e55c，PC 0x90d984，上层 IterateLoadedEntities +344 |
| Android Probe，Web，关闭引擎裁剪 | Build ID 2e1e45ac965803d00a37920c268d3b616e0eee12，PC 0x2165560，FindAllLiveObjectsCallback +24 |
| iOS Probe，Web | UnityFramework 偏移 0x810070，FindAllLiveObjectsCallback +20 |

最后两组的故障指令都是 `str x1, [x8]`。寄存器显示传入对象 x1 非零，目标地址 x8 和索引 w9 均为零。地址计算是缓冲区基址加索引乘 24。iOS 的 GarbageCollectorState 构造函数在 0x80f944 清零偏移 0x68，FindAllLiveObjects 在 0x80cb18 读取该值决定是否扩容，随后调用 IterateLoadedEntities。调用栈和寄存器支持首次写入时目标缓冲区为空。这里没有直接读取运行时的完整状态，不能据此推断所有版本的分配逻辑。

## 从网络请求追到对象数量

在 UnityMemoryManager 的 `unity/unity/Runtime/` 下核对了以下复原代码。标为 S:P 的函数用于解释控制流，实际构建的行为另用二进制核实。

| 位置 | 协议或状态 |
| --- | --- |
| Network/PlayerCommunicator/GeneralConnection.h:93 和 .cpp:492 | 24 字节包头依次为魔数、16 字节 GUID 和负载字节数。收包时由连接提供 ID，写入回调数据 +0x1c。 |
| Profiler/Public/ProfilerConnection.h:70 和 .cpp:226 | 连接回调记录当前连接 ID，发送 31 字节的 PlayerInfo v2。平台在 +7，五个版本整数从 +11 开始。 |
| Profiler/Public/ProfilerConnection.cpp:303、418 | 请求 GUID 为 `14473694eb0a4963870aaab63efb7507`。只接受当前连接，负载首个 int 非零表示包含引用，空指针默认开启。响应 GUID 为 `8584ee18ea264718873cd92b109a0761`，长度为整数个数乘 4。 |
| Profiler/Runtime/ObjectMemoryProfiler.cpp:52 | TakeMemorySnapshot 先计算所有对象引用，随后收集分配根并序列化。此时还没有发送响应。 |
| Misc/GarbageCollectSharedAssets.cpp:1049、1067 | 先枚举对象再判断是否跳过引用。每个对象写入的是引用数量，读取时累加得到起始索引。 |

复原的 ObjectMemoryProfiler 写入格式 v2。历史样本 `captures/iphone_live.omem` 的前两字为 1、2。iOS Probe 的 0x8a5284 和 0x8a52a8 对应写入 1、3 的代码，实际崩溃发生在 0x8a5158 调用内部，未执行到序列化。PlayerInfo 的协议版本与样本格式独立。

### 两条调用路径的差异

复原头文件 `Misc/GarbageCollectSharedAssets.h` 将 +0x68 标为 liveObjectCountBeforeGC，初值为零。复原实现的 FindAllLiveObjects 从对象表取大小，调用 reserve 并逐个 push_back。两份实际构建采用另一种写法，先按 +0x68 准备数组，再用回调按下标写入。

| 步骤 | iOS UnityFramework | Android libunity.so，关闭引擎裁剪 |
| --- | --- | --- |
| 普通 GC 计算实体数 | 0x80b7c4 | 0x215fd6c |
| 普通 GC 写入 state +0x68 | 0x80b7e4，基址 FP−0xd8，写入 FP−0x70 | 0x215fd8c，基址 SP+0x1a0，写入 SP+0x208 |
| 构造函数清零 +0x68 | 0x80f944 | 0x215fa28 |
| 对象采样构造独立状态后只写 +0x6c、+0x6f | 0x80d78c 至 0x80d798 | 0x2161974 至 0x2161984 |
| 对象采样进入 FindAllLiveObjects | 0x80d7a0 | 0x2161988 |
| 读取 +0x68 决定数组大小 | 0x80cb18 | 0x2160cf4 |
| 第一次写入时目标为空 | 0x810070 | 0x2165560 |

iOS 映像 UUID `B9B01416-537C-3A6A-BCD3-04283648DA65` 与崩溃报告一致。Android 映像 Build ID 与上表关闭裁剪的记录一致。采样分支缺少设置实体数的步骤，零长度数组与首次写入的寄存器值相符。请求中的引用开关只影响 +0x6c。提前做一次普通 GC 也不会填充下一次采样新建的局部状态。

若可修改对应 Player 源码，应在与普通 GC 相同的实体遍历约束下准备数量，并验证计数与实际枚举一致。此处未修改引擎，也未验证该修复。现有设备和版本匹配仅用于避免重复崩溃，不能据此划定其他版本的影响范围。

## 回归边界

传输层按 PlayerInfo v2 中的平台 8 或 11 和版本五元组 (6000, 6, 5, 2, 1) 在发送命令前拒绝 Take Sample。两个独立包通过 Web USB 路径均收到明确提示且进程继续运行。已建立的对象采样会话遇到断开或新的 PlayerInfo 时终止，防止使用跨会话帧或响应。

本轮协议复核后，服务端 20 项、传输层 9 项、分析库 33 项和另行执行的真实 PD3U 主线程回放测试通过。另有四组回环测试使用修改了补丁号的模拟握手、两端历史帧流和既有 iPhone 样本，覆盖引用开关及入库。这些测试不能证明其他版本可在真机成功采集。

额外的 CPU 元数据测试要求 118 帧的 iphone.raw。使用 88 帧的 iphone_live.raw 时帧数断言失败，未修改预期值。
