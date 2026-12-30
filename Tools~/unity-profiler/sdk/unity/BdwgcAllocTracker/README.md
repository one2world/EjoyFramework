# Unity BDWGC Exact Alloc/Free Memory Tracker (`Plan A` & `Plan B`)

在**完全不依赖 Unity / IL2CPP / BDWGC 头文件**的前提下，以 `malloc / free` 的精确配对思路追踪 Unity IL2CPP 的 BDWGC 托管堆与底层 GC 块，跨平台支持 **iOS (`arm64`)**、**Android (`arm64-v8a` / `armeabi-v7a` / `x86_64`)** 与 **Windows (`x64`)**，生成的 `.gca` 二进制事件流由 `unity-profiler gc-trace` 回放分析。

---

## 目录结构

```text
sdk/unity/BdwgcAllocTracker/
├── package.json
├── README.md
├── Runtime/
│   ├── UnityProfiler.BdwgcAllocTracker.asmdef
│   └── BdwgcAllocTrackerBridge.cs               # iOS / Android / Windows C# 跨平台桥接 API
└── Native/
    ├── CMakeLists.txt                           # Windows DLL / Android NDK .so / iOS .a 独立构建
    ├── Common/
    │   ├── UProfGcFormat.h                      # .gca 二进制流协议 (UGCA v1) 与 C ABI
    │   ├── UProfGcPlatform.h                    # 零 malloc (VirtualAlloc/mmap)、无锁自旋锁、跨平台符号解析与栈回溯
    │   └── UProfGcEngine.h                      # 预分配开放寻址存活表、序列号消歧、泊松采样与流式落盘核心
    ├── PlanA_Plugin/
    │   └── UProfBdwgcPlanA.cpp                  # 方案 A：免改引擎插件 (IL2CPP Profiler + RECLAIM_END GC_is_marked)
    ├── PlanB_BdwgcPatch/
    │   ├── uprof_bdwgc_hook.h                   # 方案 B：供 bdwgc *.c 直接 include 的纯 C89 零依赖埋点宏
    │   ├── uprof_bdwgc_hook_stub.c              # 方案 B：15 行全局回调槽位桩文件
    │   ├── UProfBdwgcPlanBHooks.cpp             # 方案 B：reclaim/malloc/free 接收器 + ENABLE_DISCLAIM 动态注册
    │   └── unity_bdwgc_plan_b.patch             # 方案 B：bdwgc 7.7.0 (Unity 分支) 源码补丁
    └── Tests/
        └── MockBdwgcSelfTest.cpp                # 无引擎源码环境下的完整 Mock BDWGC/IL2CPP 离线自测程序
```

---

## 核心工程保证（零死锁 & 跨平台符号解析）

1. **STW / GC 回调内绝对零 `malloc`**：所有哈希表（`PreallocatedLiveTable`、类型驻留表、调用栈去重表、4 MiB 落盘缓冲）全部在启动时直接向 OS 申请页内存（Windows `VirtualAlloc`，iOS / Android `mmap(MAP_ANON)`），并采用纯原子 `AtomicSpinLock`，避免在 Stop-The-World 期间触碰被挂起线程持有的 libc 分配锁或 pthread 锁。
2. **无头文件跨平台运行时绑定（[UProfGcPlatform.h](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/Common/UProfGcPlatform.h)）**：
   - **Windows (`x64`)**：自动通过 `GetModuleHandleW(L"GameAssembly.dll")` + `GetProcAddress`（并兜底枚举进程模块）绑定 `il2cpp_*` 与 `GC_*`；调用栈走 `RtlCaptureStackBackTrace`（无需帧指针，直接利用 PE `.pdata` 表）。
   - **Android (`arm64-v8a` / `armeabi-v7a` / `x86_64`)**：针对 `libunity.so` 以 `RTLD_LOCAL` 加载 `libil2cpp.so` 导致 `RTLD_DEFAULT` 找不到符号的问题，自动使用 `dlopen("libil2cpp.so", RTLD_LAZY | RTLD_NOLOAD)` 获取句柄后 `dlsym`。
   - **iOS (`arm64`)**：支持直接把 `Native/` 下的 `.h/.cpp` 放入 `Assets/Plugins/` 随 `UnityFramework` 一并静态编译（若开启符号剥离，可加编译宏 `UPROF_GC_STATIC_LINK_SYMBOLS=1` 走静态链接声明），同时自动剥离 `arm64e` PAC 指针签名高位。
3. **单调递增 `seq` 解决延迟清扫与地址复用**：每次分配分配唯一 `uint64_t seq`，每次 `FREE` 事件精确携带原对象的 `seq`，即使同一 `obj_addr` 被反复回收复用上万次，回放器也能 `1:1` 严丝合缝配对。

---

## 如何使用方案 A（免改引擎，推荐首选）

### 方式 1：作为 Unity C++ 源码插件直接放入工程（iOS / Android / Windows 通用）
将以下文件拷入 Unity 工程 `Assets/Plugins/BdwgcAllocTracker/`（在 Unity Player Settings 中定义脚本宏 `UPROF_GC_SOURCE_PLUGIN`）：
- `Native/Common/*.h`
- `Native/PlanA_Plugin/UProfBdwgcPlanA.cpp`
- `Native/PlanB_BdwgcPatch/uprof_bdwgc_hook.h` 与 `UProfBdwgcPlanBHooks.cpp`

### 方式 2：独立预编译动态库 / 静态库（无需任何 Unity 头文件）
```bash
# Windows x64 -> UProfBdwgcTracker.dll (放入 Assets/Plugins/x86_64/)
cmake -S sdk/unity/BdwgcAllocTracker/Native -B build-win -A x64
cmake --build build-win --config Release

# Android NDK -> libUProfBdwgcTracker.so (放入 Assets/Plugins/Android/libs/arm64-v8a/)
cmake -S sdk/unity/BdwgcAllocTracker/Native -B build-android \
  -DCMAKE_TOOLCHAIN_FILE=$ANDROID_NDK/build/cmake/android.toolchain.cmake \
  -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-24
cmake --build build-android --config Release
```

### C# 录制示例
```csharp
using System.IO;
using UnityEngine;
using UnityProfiler.BdwgcAllocTracker;

public class GcCaptureController : MonoBehaviour
{
    void Start()
    {
        string gcaPath = Path.Combine(Application.persistentDataPath, "battle_session.gca");
        // sampleMeanBytes = 0 表示 100% 精确记录每一次 alloc/free；线上低开销可设 4096 字节泊松采样
        BdwgcAllocTrackerBridge.StartSession(gcaPath, sampleMeanBytes: 0, captureCallstacks: true, enumerateBaselineLiveHeap: true);
        BdwgcAllocTrackerBridge.MarkFrameOrPhase((uint)Time.frameCount, "EnterLobby");
    }

    public void OnEnterBattle() => BdwgcAllocTrackerBridge.MarkFrameOrPhase((uint)Time.frameCount, "EnterBattle");

    public void OnReturnedLobby()
    {
        System.GC.Collect();
        BdwgcAllocTrackerBridge.MarkFrameOrPhase((uint)Time.frameCount, "ReturnedLobby");
        BdwgcAllocTrackerBridge.StopSession();
    }
}
```

---

## 如何使用方案 B（修改 BDWGC 源码，覆盖非 C# 内部分配与物理 Sweep）

当你有一份专门用于 Profiling 的 Unity Editor 拷贝时：
1. 将 [uprof_bdwgc_hook.h](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanB_BdwgcPatch/uprof_bdwgc_hook.h) 与 [uprof_bdwgc_hook_stub.c](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanB_BdwgcPatch/uprof_bdwgc_hook_stub.c) 复制到 `il2cpp/external/bdwgc/`（**iOS 出包需同步修改 `PlaybackEngines/iOSSupport/il2cpp/external/bdwgc/`**）。
2. 在 `external/bdwgc/` 下应用 [unity_bdwgc_plan_b.patch](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanB_BdwgcPatch/unity_bdwgc_plan_b.patch)，清空工程 `Library/Bee` 与 `Library/Il2cppBuildCache`。
3. C# 启动录制前调用 `BdwgcAllocTrackerBridge.EnablePlanBSourceHooks()`（若同时编译了 `-DENABLE_DISCLAIM`，也可调用 `EnablePlanBDisclaimKinds()`）。

---

## 使用 Rust CLI 回放分析 `.gca`

```bash
# 分析真机采回的 .gca（自动输出存活类型、GC 寿命直方图、调用栈热点与 EnterBattle -> ReturnedLobby 窗口泄漏）
./target/release/unity-profiler gc-trace captures/battle_session.gca

# 指定任意微秒时间游标回放当时的精确存活堆，或自定义阶段窗口
./target/release/unity-profiler gc-trace captures/battle_session.gca --at-us 25000 --enter-phase EnterBattle --return-phase ReturnedLobby
```
