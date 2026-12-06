# Unity Profiler (`unity-profiler`)

基于 Rust 构建的模块化 **Unity 与跨平台性能采集、深度诊断、对比及回归门禁套件**。底层以通用 USB（iOS `usbmuxd` / Android `adb`）与局域网组播设备连接层（`profiler-transport`）为底座，对 **Development Build** 真机实现**零 C# 脚本直连采集**（`.raw` / `.omem` / `.snap`），同时配套资源生命周期因果追踪引擎与轻量 C# SDK（`.alt`），并在 CLI 与单二进制可部署 Web 工作台中按四大独立性能域闭环呈现：

1. **⚡ CPU Profiler (`.raw` · `PD3U`)**：流式录制帧块并在完整边界无损停采；支持逐帧刷选时间轴、Profile Analyzer 四分位箱线直方图、`1% Low / 0.1% Low FPS`、PerfDog `Jank / BigJank`、`Left-Heavy` 聚合火焰图、多线程纳秒泳道、`Inverted` 反向调用树、`Sandwich` 上下游溯源，以及同文件双帧段 / 双流红蓝差分火焰图对比。
2. **🧩 Object Memory (`.omem` · `Take Sample` v3)**：毫秒级抓取已加载 `UnityEngine.Object` 与引用图；对标 Unity Memory Module `Detailed` 视图提供五大 Canonical Roots（`Assets` / `Scene Memory` / `Not Saved` / `Builtin Resources` / `Other`）、入度为 0 可回收孤儿资产（`UnloadUnusedAssets`）、同名重复驻留簇、`SerializedFile` 包头、常驻双栏 `Referenced By` 最短根保留链，以及 `A vs B` 与 `A → B → A'` 切场景卸载残留检测。
3. **🔬 Memory Snapshot (`.snap` v8–v19)**：字节级兼容 Unity Memory Profiler `1.1.12` 至 Unity 6 (`6000.6`) 全 102 个章节；构建 Native + Managed 统一对象图与快速支配树（Retained Size），支持 2D Squarified 支配树热力图、OQL 结构化分页查询、C# 托管字段 `dumpobj` 检视、Eclipse MAT 多实例合并最短 GC 根路径、6 类内存浪费审计（重复字符串、稀疏集合、空数组、`Read/Write` 双份资产、Leaked Shells）、64-bit 虚拟地址驻留映射，以及 `.snap` 全量对比与 `A → B → A'` 泄漏交集定位。
4. **🔗 Asset Lifetime Tracker (`.alt` 资源生命周期因果追踪)**：配套轻量无对象强引用的 Unity C# 接入 SDK（[sdk/unity/AssetLifetimeTracker](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/AssetLifetimeTracker/README.md)，以接入方满足同步加载为前提），严格分离五类边语义（`Lease` / `Retention` / `Reference` / `CatalogDependency` / `MemoryBinding`）与三类内存口径，支持任意 `asOfSeq` 时间游标回放、不可变首次加载因溯源、六层“为何未卸载”诊断、`Reach(G,R) \ Reach(G-E',R)` 唯一分配去重释放模拟，以及分段精确积分的预加载提前驻留成本（`MiB·s`）。

此外，工程在 `crates/platforms/{ios,android,third_party}` 预留了标准扩展槽位，便于后续无缝接入 iOS 原生（Instruments / MallocStackLogging）、Android 原生（Perfetto / Simpleperf）与第三方性能数据方案。详细分层说明见 [ARCHITECTURE.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/ARCHITECTURE.md)。

---

## 快速开始

### 1. 编译工程
```bash
cargo build --release
```
生成唯一主程序：`./target/release/unity-profiler`。

### 2. 启动四工作区独立 Web 分析与真机控制服务（推荐）
```bash
# 本地启动并自动索引 captures/ 目录下的 .raw / .omem / .snap 及 .alt 会话（互不混排）
./target/release/unity-profiler serve --bind 127.0.0.1:8080 captures

# 团队服务器部署模式（两级存储与 .alt 会话库默认位于 .unity-profiler/）
./target/release/unity-profiler serve --bind 0.0.0.0:8080 --data-dir .unity-profiler
```
打开 `http://127.0.0.1:8080` 即可分别进入 **`⚡ CPU Profiler (.raw)`**、**`🧩 Object Memory (.omem)`**、**`🔬 Memory Snapshot (.snap)`**、**`🔗 Asset Lifetime (.alt)`** 四个完全独立的工作区；每个工作区均内置各自专属的 **在线真机采集/远程控制面板**、**单格式本地导入**、**定制分析台** 与 **对比/诊断闭环**。

---

## 四大模块真机采集、远程追踪与 CLI 分析命令

### 0. 发现 USB / 局域网在线 Unity 真机
```bash
./target/release/unity-profiler discover
```

### 1. CPU Profiler (`.raw`)
```bash
# 真机录制 120 帧 PD3U 性能流并立即分析
./target/release/unity-profiler profile-capture --usb --frames 120 --alloc-stacks -o captures/live.raw --analyze

# 帧区间切片、四分位分布、反向调用树与 Sandwich 函数溯源
./target/release/unity-profiler profile captures/live.raw --frames 10..60 --inverted --sandwich "Canvas.RenderOverlays"

# 同一录制前后帧段对比 或 双 .raw 文件对比
./target/release/unity-profiler profile-diff captures/live.raw --frames-a 1..40 --frames-b 41..88
```

### 2. Object Memory (`.omem`)
```bash
# 真机抓取轻量 ObjectMemory 采样快照
./target/release/unity-profiler object-capture --usb -o captures/live.omem --analyze

# 查看五大 Canonical Roots 分类树、孤儿可卸载资产、AssetBundle 包头与根引用链
./target/release/unity-profiler object-memory captures/live.omem --tree --orphans --bundles
./target/release/unity-profiler object-memory captures/live.omem --refs "SimHei"

# A -> B -> A' 三点式切场景残留泄漏检测
./target/release/unity-profiler leak-check --enter a.omem --peak b.omem --return a_after.omem
```

### 3. Memory Snapshot (`.snap`)
```bash
# 真机抓取全量虚拟内存与托管堆快照
./target/release/unity-profiler capture --usb -o captures/live.snap --analyze

# OQL 结构化查询、托管堆与资产浪费审计、64-bit 虚拟内存段分析
./target/release/unity-profiler query captures/live.snap "type:Texture2D size:>1MB limit:20"
./target/release/unity-profiler waste captures/live.snap --top 20
./target/release/unity-profiler memmap captures/live.snap

# Eclipse MAT 多实例合并最短 GC 根路径 & 双快照对比
./target/release/unity-profiler backtrace captures/live.snap --merge-type Texture2D
./target/release/unity-profiler diff baseline.snap target.snap

# 交互式 REPL 与终端 TUI
./target/release/unity-profiler repl captures/live.snap
./target/release/unity-profiler tui captures/live.snap
```

### 4. 两级存储归档、远程推送、趋势与 CI 回归门禁
```bash
# 归档采集包或推送至团队 Web 服务
./target/release/unity-profiler ingest captures/live.snap --scene MainLobby --app-version 1.2.0 --pin
./target/release/unity-profiler push http://127.0.0.1:8080 captures/live.raw --scene BossFight

# 查看跨版本历史趋势与自动退化归因，执行 CI 性能预算门禁（输出 PR Markdown）
./target/release/unity-profiler trend --data-dir .unity-profiler
./target/release/unity-profiler gate captures/live.snap --baseline baseline.snap --markdown

# 按保留天数清理旧版大体积原始包（永久保留 Tier-1 轻量摘要与 Pinned 基线）
./target/release/unity-profiler prune --data-dir .unity-profiler --keep-days 14
```

### 5. Asset Lifetime Tracker (`.alt` 资源生命周期因果追踪与释放模拟)
```bash
# 生成 Boss 战斗全链路示范追踪会话（含预加载 MiB·s、对象池共持、Unload(false) 孤留与句柄泄漏）
./target/release/unity-profiler lifetime demo -o boss_case.alt.json

# 查看三口径内存总览、单资源因果详情、去重释放模拟、预加载积分审计与诊断 CSV 导出
./target/release/unity-profiler lifetime overview boss_case.alt.json --seq 50
./target/release/unity-profiler lifetime detail boss_case.alt.json 1003 --seq 50
./target/release/unity-profiler lifetime simulate boss_case.alt.json --drop-owner 30 --seq 50
./target/release/unity-profiler lifetime preload boss_case.alt.json
./target/release/unity-profiler lifetime diagnose boss_case.alt.json --csv diagnostics.csv

# 运行确定性 TraceSimulator 与随机循环图一致性属性测试
./target/release/unity-profiler lifetime verify-sim --seed 20261206 --ops 1000
```
