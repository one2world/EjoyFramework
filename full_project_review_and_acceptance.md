# `unity-profiler` 全项目代码审查与功能验收报告

> [!IMPORTANT]
> 本次审查严格执行**零修改只读模式**：所有测试构建与 Web 服务验证均在隔离临时目录中完成，仓库工作区（含已修改及未跟踪文件）未改动任何字节。网页功能验收严格遵守 [AGENTS.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/AGENTS.md)，仅使用内置浏览器（iab），未启动本机 Chrome/Chromium。

## 1. 总体结论（Executive Verdict）

| 评估维度 | 结论 | 摘要 |
| --- | --- | --- |
| **整体发布门禁** | **暂不建议直接发布（存在多处 Critical 阻塞项）** | 核心分析引擎与 6 模块 Web 工作台主干功能完整、自动化单测全绿，但存在跨源可利用的路径穿越、DOM XSS、Unity 6 v19 抓包协议错位、`.snap` 畸形文件 OOM，以及 BDWGC C++ SDK 多处必现崩溃/死锁。 |
| **自动化单测基线** | **全部通过** | Rust Workspace **75/75**（2 项真机/样本测试按预期 ignored，`cargo check` 0 警告）、Node **28/28**、Python **40/40**、BDWGC C++ Mock 自测通过（Plan A + Plan B 输出可被 Rust `gc-trace` 正常解析）。 |
| **CLI 真机样本验收** | **主干通过，存在文档漂移与参数缺陷** | 实测 `profile` / `profile-diff` / `object-memory` / `leak-check` / `query` / `waste` / `memmap` / `backtrace` / `diff` / `advise` / `summary` / `leaks` / `heapdom` / `lifetime` / `gc-trace` / `trend` / `gate` / `generate-sample` 均成功跑通真实采集包；但 `README.md` 存在多处失效 CLI 命令/参数。 |
| **Web 工作台验收（内置浏览器）** | **6 大工作台主干通过，存在 UI 排版/交互缺陷** | 在隔离数据副本 `http://127.0.0.1:18923` 覆盖全部 6 模块，**0 JS 控制台报错、0 数据接口失败**；检出多处 991px 宽度下表格遮挡/裁切、筛选框竖排折行、CPU 对比初始空白、Android 归栈切换污染返回历史等体验问题。 |

---

## 2. 功能验收矩阵

### 2.1 自动化测试与构建验证

| 套件 | 执行方式（隔离不污染仓库） | 结果 | 说明 |
| --- | --- | --- | --- |
| **Rust 静态检查** | `CARGO_TARGET_DIR=/tmp/... cargo check --workspace --all-targets --locked --offline` | **通过（0 warnings）** | 覆盖全部 7 个 crate |
| **Rust 单元测试** | `CARGO_TARGET_DIR=/tmp/... cargo test --workspace --locked --offline` | **75 passed / 0 failed / 2 ignored** | `profiler-server` 23、`profiler-transport` 9(+1 ignored)、`unity-analysis` 33(+1 ignored)、`unity-asset-tracker` 4、`unity-bdwgc-tracker` 1、`unity-profiler` 4、`unity-snap-format` 1 |
| **Node 前端纯逻辑单测** | `ALT_REAL=captures/chentang_real_ab.alt.json node --test tests/{android-vma,archive-navigation,lifetime,ordered-trends,snap-metrics}.mjs` | **28 passed / 0 failed** | 包含 `chentang_real_ab.alt.json` 真实 730 事件回放验证 |
| **Python 工具链单测** | `PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest discover -s tests -p '*.py' -v` | **40 passed / 0 failed** | 覆盖 10 个测试文件（Android 合约/检查点/系统 VM/目标绑定、iOS 明细、Unity 启动与设备清单） |
| **BDWGC C++ 自测** | `c++ -std=c++14 -Wall -Wextra ... MockBdwgcSelfTest.cpp` + `unity-profiler gc-trace` | **通过（0 warnings）** | Plan A（7 alloc / 4 free / 3 live）与 Hybrid（4 alloc / 3 free / 1 live）均通过并被 Rust 正常解码 |
| **CLI 真机样本回放** | `./target/debug/unity-profiler` 针对 `captures/` 真实样本与 `/tmp` 隔离输出 | **通过（检出文档漂移）** | 见第 4.4 节文档与 CLI 缺陷 |

### 2.2 Web 工作台验收（内置浏览器 `http://127.0.0.1:18923`）

基于 `.unity-profiler` 隔离副本（含 9 份 `.raw`、1 份 `.omem`、8 份 `.snap`、2 份 `.alt`、1 份 iOS `.memgraph`、6 份 Android 记录与预算配置），在 `991×1042` 视口完成全链路操作验收：

| 工作台 / 区域 | 状态 | 验证详情与观察到的缺陷 |
| --- | --- | --- |
| **全局顶栏与侧栏** | **通过（含差异）** | 6 模块计数、侧栏收起/展开、中英切换（`zh` ↔ `en`）、采集/导入弹窗与任务弹窗均可打开关闭；但 `iOS / Android Malloc Stack Log` 为平级按钮而非 [native-memory-call-tree.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/native-memory-call-tree.md#L23) 所述的“可折叠分组”；且任务弹窗中文案与 `refreshInventory` 硬编码中文未随语言切换。 |
| **CPU Profiler (`.raw`)** | **通过（含 UI 缺陷）** | 9 份归档筛选、13 张有序趋势图（FPS、平均帧耗时置顶）、点击点位进详情并返回、单份详情（118 帧、预算明细折叠、帧时间轴点选/起止/帧数编辑、线程切换、Left-Heavy/Inverted/Timeline、Marker 折线联动、Sandwich）与双份对比（A/B 时间轴、TreeList、火焰图、交换基线翻转差值）均跑通。**缺陷**：时间轴左上 `33.3 ms` 预算标线与 Y 轴 `34 ms` 文字重叠；进入对比页后下方 TreeList/火焰图区域初始空白直到切换页签；991px 宽下 EN 模式归档表 `Budget` 列被粘性 `Actions` 列裁切。 |
| **Object Memory (`.omem`)** | **部分验收** | 单份详情（健康分与预算、5 根分类树含独立 Instance ID 列与搜索、引用链聚合树及下方 Self 实例列表与可折叠 Inspector、孤儿/重复页签）与单点趋势均通过。**限制/缺陷**：仅 1 份真实 `.omem` 样本，归档列表点击对比会停在等待第 2 份样本的状态，未能直接走完 [profiler-acceptance.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/profiler-acceptance.md#L12) 提到的同样本自对比验证；展开 Inspector 后 5 根分类树表格左右双向裁切、行元素易被遮挡。 |
| **Memory Snapshot (`.snap`)** | **通过（含 UI 缺陷）** | 8 份归档、6 张趋势图、单份详情全部 6 个子视图（二维支配图、引用链聚合、Native 分配、OQL、虚拟内存段、内存账本）、OQL 默认与预设查询（含合并 GC 根路径）及双份对比与交换基线均正常。**缺陷**：991px 宽下归档表 `可省 / Shells` 列被粘性 `操作` 列完全遮挡；OQL 右侧列及预设筛选芯片裁切。 |
| **Asset Lifetime (`.alt`)** | **通过（含轻微裁切）** | 2 份会话、2 张趋势图、730 事件真实会话详情（双轴 Footprint/活分配图、12 个阶段标记、加载堆栈/引用链聚合及 6 个扩展工具：原始统计/因果检视/业务域与释放模拟/Bundles/预加载/证据诊断）均正常渲染。**缺陷**：展开事件详情时表格右列及图表右缘标签轻微裁切。 |
| **iOS Malloc Stack Log** | **通过（含 UI 缺陷）** | 归档、单点趋势、详情（`81.95 MiB` 调用树 / `61.91 MiB` Footprint、展开节点、倒置切换、火焰图、`vmmap`/footprint 明细）均正常。**缺陷**：归档页 `采集时间` 下拉框过窄导致 `"全部时间"` 竖排单字折行（`全/部/时/间`）。 |
| **Android Malloc Stack Log** | **通过（含 UI/路由缺陷）** | 6 份归档、2 张趋势图、详情（`412.11 MiB` 系统对账表 19 类、smaps 覆盖拆分、调用树、创建/设权归栈切换、正向/倒置、火焰图、4,122 VMA / 23,081 系统调用明细）均正常。**缺陷**：同 iOS 的 `采集时间` 下拉框竖排折行；切换 `按映射创建归栈` / `按最后设权归栈` 会压入新的浏览器历史记录，导致点击 `← 返回` 回到上一归栈视图而非返回归档列表；VMA 表格右列溢出。 |

### 2.3 未覆盖 / 标为未验证范围

以下项受环境或规则约束，**未做真机或端到端实测**：
1. **物理移动设备 USB / LAN 真机在线采集与拉起**：iOS `usbmuxd` / `xmsl-collector` / `pymobiledevice3`、Android `adb` / Perfetto / `sysfirst` / `Probe` APK、Unity Player 实时 TCP/USB 抓包及 `6000.6.5f1` 崩溃拦截真机复测（沙盒内打开任务弹窗核验设备时，`/api/memgraph/capture/targets` 与 `/api/memgraph/capture/android/targets` 因无可用设备/ADB 返回 HTTP 400）。
2. **被忽略的本地外部依赖 Rust 测试**：`unity_analysis::cpu::profiler::tests_sample_metadata::verifies_real_pd3u_metadata_and_detail`（需外部 118 帧 `iphone.raw`，仓库内 `captures/iphone_live.raw` 为 88 帧）与 `profiler_transport::unity::profiler::tests::replay_main_loop_gate`（需 `OMEM_REPLAY_DIR`）。
3. **遗留 CDP 浏览器脚本**：`tests/{cpu-workbench,cpu-navigation,cpu-compare,omem-workbench}-cdp.mjs` 依赖独立本机 Chrome CDP，按 [AGENTS.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/AGENTS.md) 禁止执行，核心路径已改由内置浏览器手工走查覆盖；另未测试移动端触控拖拽趋势卡排序、大体积（>500 MB）`.snap` 压力与真实 Unity IL2CPP 进程加载 `BdwgcAllocTracker` / `AssetLifetimeTracker` SDK。

---

## 3. Critical 级别问题（发布阻塞项）

### C-1. `session_id` / `load_summary` 路径穿越导致任意目录创建与文件读写
- **位置**：
  - [crates/unity/asset-tracker/src/store.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/store.rs#L133-L135)（`session_dir`）及所有调用方（`import` / `start` / `stop` / `ingest-batch` / `export` 等）
  - [crates/unity/analysis/src/store/mod.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/store/mod.rs#L593-L597)、[L785-L832](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/store/mod.rs#L785-L832)（`get_session`、`update_session_metadata`、`load_summary`、`ingest_bytes`）
  - [crates/server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L892-L918)、[L1197-L1220](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L1197-L1220)、[L1810-L1951](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L1810-L1951)
- **问题分析**：客户端/HTTP 传入的 `session_id` 与 `.alt.json` 内的 `manifest.session_id` 未校验 `/`、`\`、`..` 或绝对路径，直接传给 `PathBuf::join`。在 Rust 中，`PathBuf::join("/abs/path")` 会完全丢弃基础目录。`load_summary` 同样直接 `self.root_dir.join(artifact_id_or_rel)`。
- **影响**：导入恶意 `.alt.json` 或发送特制请求可在服务端用户有权限的任意路径创建目录、覆写 `manifest.json`/`chunks/*.json` 或篡改 `<data_dir>` 下的 `memgraph-devices.json` / `android-devices.json` / `omem-blocked-targets.json` 等授权与安全配置文件。

### C-2. 全局通配 CORS（`*`）叠加捕获/设备/入库接口缺少 Origin/Host/回环校验
- **位置**：[crates/server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L522-L550)、[L965-L1249](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L965-L1249)、[L1803-L1868](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L1803-L1868)
- **问题分析**：`write_http_response` 对**全部响应**输出 `Access-Control-Allow-Origin: *`，且 `OPTIONS` 预检直接放行 `204`。除 `/api/memgraph/capture/*` 外，`/api/devices`、`/api/capture/raw|omem|snap`（支持任意 `tcp:<ip>:<port>`）、`/api/ingest`、`/api/lifetime/*`、`/api/sessions/update` 等全部缺少回环地址、`Host`、`Origin` 与 `Sec-Fetch-Site` 校验。
- **影响**：开发者浏览器访问任意外部网页时，该网页即可跨域枚举本机 USB/LAN 设备、对 USB 真机或内网任意 TCP 端口发起抓包（SSRF/设备干扰）、窃取快照内存数据，并直接跨域触发 **C-1** 任意路径写入。

### C-3. 前端内联 `onclick` 存在存储型 DOM XSS（可升级为本机设备操作）
- **位置**：[crates/server/assets/app.js](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L1373)、[L1381](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L1381)、[L3399](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L3399)、[L4299-L4374](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L4299-L4374)、[L5360-L5406](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L5360-L5406)、[L5512-L5515](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L5512-L5515)
- **问题分析**：
  1. 多处 `onclick="..."` 使用 `JSON.stringify(x).replace(/"/g, '&quot;')` 而未先转义 `&`。HTML 属性先做实体解码再交给 JS 解析，若采集包中的对象名/线程名/Bundle 名包含字面量 `&quot;`（如 `x&quot;);alert(1)//`），点击即执行任意 JS。
  2. `L5515` 等处使用 `'${esc(targetSid)}'`；`esc()` 将单引号转义为 `&#39;`，浏览器在执行 JS 前会将其还原为 `'`，含单引号的 `session_id` 直接逃逸字符串。
- **影响**：打开外部发来的 `.raw`/`.omem`/`.snap`/`.alt.json` 并在界面点选行，即以同源身份执行任意 JS，直接绕过 `/api/memgraph/capture/*` 的 `Origin`/`Sec-Fetch-Site` 防护，可触发本机设备应用拉起与抓包。

### C-4. Unity 6（v19）实时 `.snap` 抓包流打包索引基数传错，大工程必然解码失步
- **位置**：[crates/transport/src/unity/native_stream.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/transport/src/unity/native_stream.rs#L249-L301)（解码）、[L956-L990](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/transport/src/unity/native_stream.rs#L956-L990)（编码）
- **问题分析**：v19 打包索引宽度（`u16`/`u32`/`u64`）取决于**被引用表**的元素数，而非当前表长度：
  - `ManagedObjects_TypeIndex` 传入了 `mobj_count` 而非 `type_count`（`td_flags.len()`）；
  - `ManagedReferences_FromObjectIndex` / `ToObjectIndex` 传入了 `mref_count` 而非 `mobj_count`；
  - `ManagedRoots_ObjectIndex` 传入了 `mroot_count` 而非 `mobj_count`。
  单元测试仅构造了 `<= 14` 个对象的微型样本，未能暴露该错位。
- **影响**：任意真实 Unity 6（v19）游戏中，只要 `mobj_count > 65,534` 而 `type_count`/`mroot_count <= 65,534`（或 `mref_count > 65,534` 且 `mobj_count <= 65,534`），实时抓取 `.snap` 会立刻每条错位 2 字节并以魔数校验失败中止。

### C-5. `SnapshotReader` 对畸形 `.snap` 文件存在前置 OOM 与整数溢出崩溃
- **位置**：[crates/unity/snap-format/src/reader.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/snap-format/src/reader.rs#L172-L218)、[L283-L327](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/snap-format/src/reader.rs#L283-L327)
- **问题分析**：
  - 块表解析中 `offset_count = total_bytes / chunk_size` 在校验文件边界前直接传入 `Vec::with_capacity(offset_count)`（构造 `chunk_size=1, total_bytes=u64::MAX` 的百字节文件即可触发立即 OOM 中止）；
  - `read_block_range` 先 `Vec::with_capacity(len)`，且循环内 `chunk_file_off + offset_in_chunk` 与 `phys_start + to_read` 均未做 `checked_add`；
  - `read_single_bytes` 中 `(end - start) as usize` 在倒序 `dynamic_offsets` 下下溢 panic/回绕 OOM；多处偏移加法未检查溢出。
- **影响**：向 Web 服务上传或用 CLI 打开一个极小的损坏/恶意 `.snap` 文件即可令进程崩溃。

### C-6. `BdwgcAllocTracker` C++ 原生 SDK 存在多处必现崩溃、死锁与账本严重失真（暂不具备真机投产条件）
- **位置**：
  - [UProfBdwgcPlanA.cpp](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanA_Plugin/UProfBdwgcPlanA.cpp#L344-L376)、[L542-L575](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanA_Plugin/UProfBdwgcPlanA.cpp#L542-L575)、[L669-L695](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanA_Plugin/UProfBdwgcPlanA.cpp#L669-L695)
  - [UProfBdwgcPlanBHooks.cpp](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanB_BdwgcPatch/UProfBdwgcPlanBHooks.cpp#L193-L204)、[L269](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanB_BdwgcPatch/UProfBdwgcPlanBHooks.cpp#L269)
  - [unity_bdwgc_plan_b.patch](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanB_BdwgcPatch/unity_bdwgc_plan_b.patch#L18-L127)
  - [UProfGcPlatform.h](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/Common/UProfGcPlatform.h#L392-L422)
- **问题分析**：
  1. **必现 `SIGSEGV`**：默认 `enumerateBaseline = true` 时，`EnumerateReachableVisitor` 将每个 BDWGC 原始块（含 `PTRFREE` 字符串/字节缓冲/内部表）的首 8 字节在“不在 GC 堆内”时直接当 `Il2CppClass*` 传给 `il2cpp_class_get_name` 解引用。
  2. **无锁数据竞争**：`uprof_gc_start_session` 先启用分配回调再跑基线遍历，`EnumerateReachableVisitor` 无锁调用 `core.live.Find` 与并发分配线程的 `Upsert`/`CompactTombstones` 竞争。
  3. **AB-BA 死锁与 STW 自旋锁风险**：GC/基线路径按 `GC_alloc_lock -> core.lock` 加锁，而 `OnIl2CppAllocation` 持有 `AtomicSpinLock` 期间调用 IL2CPP 元数据 API 并执行阻塞式磁盘 `write()`/`WriteFile()`；`PlanB_OnAlloc` 无锁调用 `dlopen`/`dlsym`。
  4. **Hybrid 模式重复计账**：`PlanB_OnAlloc` 未跳过 `PTRFREE`，而 C# `string`/`byte[]`/`int[]` 同时走 `GC_malloc_atomic` 和 IL2CPP 分配回调，导致所有原子托管对象被重复插入并伪造 `FREE`；且 `GC_CYCLE` 释放计数恒为 0。
  5. **Plan B 补丁损坏且漏计全部整页死亡小对象**：`unity_bdwgc_plan_b.patch` hunk 行数错位且含 `#include "private/ specific.h"` 拼写错误无法 `git apply`；`GC_reclaim_block` 仅对 `sz > MAXOBJBYTES` 回调导致整块死亡的小对象永久漏发 `FREE`；慢路径大对象双挂 `GC_malloc_kind` + `GC_malloc_kind_global` 导致双计；静态链接（iOS）时与 `UProfBdwgcPlanBHooks.cpp` 符号重定义。
  6. **Android arm64 调用栈全面损坏**：`UProfGcPlatform.h:411` 对全部 `__aarch64__` 无条件做 `pc &= 0x0000007FFFFFFFFFULL`（39 位掩码），截断 Android 48 位用户态地址的高位。

---

## 4. High 级别问题（按子系统分类）

### 4.1 核心分析引擎（`crates/unity/analysis`）

| 编号 | 位置 | 缺陷与影响 |
| --- | --- | --- |
| **H-1** | [profiler.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/cpu/profiler.rs#L1176-L1178) | **PD3U 工作线程帧号永久锁死首帧**：不发 `0x0022` 帧标记的工作线程仅在 `current_frame_index.is_none()` 时按时间查找帧号并缓存，后续不再随时间戳推进更新，所有样本/GC 分配被全部堆进其碰到的第一帧。 |
| **H-2** | [profiler.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/cpu/profiler.rs#L841-L852)、[cpu_detail.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/cpu/cpu_detail.rs#L272-L276) | **末帧 `end_ns` 恒为 `None` 破坏“覆盖零”判定**：`ts_slice.end_ns` 仅在切到下一帧 `0x0022` 时写入，末帧与无尾标线程始终 `end_ns = None`，且 EOF 未闭合 `open_stack`，导致 `detail_marker_series` / `compare_marker_series` 将末帧未出现的 Marker 误报为缺测（`None`）而非 `0.0`，违反 [cpu-compare.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/cpu-compare.md)。 |
| **H-3** | [cpu/budget.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/cpu/budget.rs#L788-L810) | **同 `start_ns` 兄弟节点排序破坏调用树重建**：按 `(start_ns, depth, Reverse(duration_ns))` 排序会将同刻开始的 0 耗时兄弟排在有子节点的长兄弟之后并弹出后者，使子节点 `valid_parent` 校验失败并将整帧所有相关模块误标为 `ambiguous`（数据不足）。 |
| **H-4** | [cpu/budget.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/cpu/budget.rs#L814-L844) | **等待归因吞掉内联 Job 并掩盖冲突**：规则同时命中 `wait_only` 与执行模块时，等待分支先执行而跳过冲突检测；未配置等待预算时，`Owner::Wait` 分支会将 `WaitForJobGroupID` 下所有内联执行的 Job（即使命中了执行模块）继续算作等待，违反 [cpu-profiler-workbench.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/cpu-profiler-workbench.md#L12) 契约。 |
| **H-5** | [store/mod.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/store/mod.rs#L519-L646)、[L815](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/store/mod.rs#L815) | **非原子写入、并发 TOCTOU 与跨工程 `artifact_id` 覆写**：`ingest_bytes`/`update_session_metadata`/`prune_old_blobs` 无锁直接 `fs::write`；相同文件内容仅按 `sha256[..10]` 生成 `artifact_id`，重复导入到不同工程/会话会互相覆写唯一摘要文件。 |
| **H-6** | [crawler.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/crawler.rs#L784-L798)、[unity_views.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/unity_views.rs#L822-L863)、[dominator.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/dominator.rs#L93-L266) | **大型 `.snap` 算法退化**：`add_edge` 每次线性扫描去重（高度数节点退化 $O(D^2)$）；`find_leaked_managed_shells` 每个泄漏壳跑一次全图 BFS（入库一次重复调 3 遍，$O(L(V+E))$）；支配树热循环分配大量临时 `String`。 |
| **H-7** | [advisor.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/advisor.rs#L714-L730)、[snap_deep.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/snap_deep.rs#L828-L849) | **重复托管字符串按 80 字符 `string_preview` 分组**：前缀相同但内容不同的长字符串（URL/路径/JSON/本地化文案）被误合并为重复，且以首实例尺寸乘 `(copies - 1)` 严重失真浪费字节数。 |
| **H-8** | [omem/budget.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/omem/budget.rs#L294)、[snap_deep.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/snap_deep.rs#L1346-L1350)、[crawler.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/snap/crawler.rs#L978-L982)、[store/mod.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/analysis/src/store/mod.rs#L1149) | **多处可触发 Panic**：`omem::budget::score(&[])` 越界索引 `metrics[0]`；`build_virtual_memory_map` 未校 `start <= end` 切片越界；`parse_managed_object` 未校验 `bounds_off`/`size_off`；`&git_commit[..min(7)]` 在非 ASCII UTF-8 字符边界 panic。 |

### 4.2 Asset Lifetime 追踪引擎与 Unity C# SDK

| 编号 | 位置 | 缺陷与影响 |
| --- | --- | --- |
| **H-9** | [model.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/model.rs#L402)、[ledger.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/ledger.rs#L297-L391)、[analytics.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/analytics.rs#L241-L267) | **已销毁对象出边与 `RevokedDangling` 边仍参与可达性与释放模拟**：`ObjectDestroyed` / `BundleClosed(true)` 未关闭已销毁对象的出边且 `is_active_at` 把 `RevokedDangling` 视作活跃，导致“活业务域 → 已毁 Prefab → 活贴图”仍被判定为有效持有，低估可回收内存且令详情页内 `current_incoming_holds` 与 `active_roots` 自相矛盾。 |
| **H-10** | [analytics.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/analytics.rs#L902-L957) | **`simulate_release` 未落实 `Bundle.Unload(false)` 排除且 `drop_edge_ids` 漏报共持阻塞**：注释明确声明需排除 `Unload(false)` 孤留资源，实际循环未检查 `unloaded_with_false`；仅按 `drop_edge_ids` 模拟时 `still_blocked_assets` 恒为空。 |
| **H-11** | [analytics.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/analytics.rs#L371-L490)、[ledger.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/ledger.rs#L407-L420) | **六层“为何未卸载”诊断多处误判**：Layer 5 未过滤 `is_active_at`、未去重 `allocation_id`、未检查共享分配是否仍被其他存活资源持有，将已解绑或合法共享的分配误报为 `AllocationLingeringAfterDestroy`；槽位替换未检查旧目标失持，误落入 `Unexplained`。 |
| **H-12** | [analytics.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/analytics.rs#L1185-L1266) | **预加载 `MiB·s` 积分与口径错误**：曾发起过 `Preload` 的业务域后续再发 `Demand` 仍被当成纯预加载并误判 `Unclaimed`；`alloc_bytes` 用 `.max()` 而非求和丢弃多分配资源；未按时间片积分实时存活字节且重复计入共享分配。 |
| **H-13** | [server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L133-L152)、[asset-tracker/src/store.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/store.rs#L150-L183)、[analytics.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/analytics.rs#L990-L1238) | **缓存失效、全局锁阻塞心跳与立方级性能退化**：`load_lifetime_session` 每次先锁全局 `lifetime_store` 全量读盘解析再检查 `lifetime_cache`（命中后丢弃刚解析结果）且缓存无上限；`GET /api/lifetime/sessions` 每次轮询重读解析目录下全部 `.alt.json`；`analyze_preloads` 达 $O(E \cdot P \cdot |Edges|)$、`query_owners` 达 $O(O \cdot A \cdot |Edges|)$。 |
| **H-14** | [AssetLifetimeLedgerCore.cs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/AssetLifetimeTracker/Runtime/AssetLifetimeLedgerCore.cs#L35-L43)、[L176-L193](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/AssetLifetimeTracker/Runtime/AssetLifetimeLedgerCore.cs#L176-L193)、[AssetTrackerServerClient.cs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/AssetLifetimeTracker/Runtime/AssetTrackerServerClient.cs#L40-L143) | **C# SDK 瞬时网络错误永久丢批/丢完结与跨线程竞态**：`DrainBatchJson` 在 HTTP POST 前就出队并把 `State` 重置为 `Idle`，瞬时失败被 `catch {}` 吞掉导致事件永久丢失且服务端会话卡死在 `Finalizing`；缺乏单飞锁导致并发乱序上报；ARM64 上无锁属性读取可撕裂出 `"captured_at_utc":""`（触发 HTTP 400）；`ConfigureAwait(false)` 后在线程池线程调 `BeginRecordingAtSafePoint`。 |
| **H-15** | [AssetTrackerServerClient.cs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/AssetLifetimeTracker/Runtime/AssetTrackerServerClient.cs#L156-L187)、[AssetLifetimeLedgerCore.cs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/AssetLifetimeTracker/Runtime/AssetLifetimeLedgerCore.cs#L268-L404) | **C# SDK 命令解析脆弱与协议安全门绕过**：手写 `IndexOf` 解析 `pending_commands` 无法处理转义字符/空白/多命令；`Escape` 漏转义其余控制字符导致整批 512 事件 HTTP 400；`RecordUnloadStageChanged` 接收裸 `string` 易违背严格 Rust 枚举；`ReportSyncViolation` 将 `AsyncBypassDetected` 降级写为 `PartialCoverage`，直接绕过服务端与前端的启动拦截。 |
| **H-16** | [asset-tracker/src/store.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/asset-tracker/src/store.rs#L185-L228) | **心跳状态机竞态提前清空待启动会话**：首次心跳取走 `StartTrace` 后，若 Unity 主线程因卡顿未能在 250ms 内跑到 `TickSafePoint`，第二次 `Idle` 心跳会覆盖清除 `Starting`/`active_session_id`/`lease_token`，允许重复下发或释放设备互斥锁。 |

### 4.3 HTTP 服务、传输层与原生内存（Memgraph / Android VM）

| 编号 | 位置 | 缺陷与影响 |
| --- | --- | --- |
| **H-17** | [server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L485-L526)、[L235-L302](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L235-L302) | **手写 HTTP 解析器 2 GiB 预分配 OOM 与连接走私风险**：仅凭请求头 `Content-Length` 就立即 `vec![0u8; content_len]`（上限 2 GiB）再读 body；请求行/头数量无上限；忽略 `Transfer-Encoding: chunked` 且非法 `Content-Length` 静默按 `0` 处理导致 keep-alive 流失步；每连接无上限 `thread::spawn`。 |
| **H-18** | [memgraph.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/memgraph.rs#L781-L793)、[server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L855-L858)、[L1011-L1024](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L1011-L1024) | **DNS Rebinding 绕过本机限制**：`/api/memgraph/*`、`/api/capture/operations`、`/api/capture/stop` 校验 `Origin == http://{host}` 但未将 `Host` 限制为回环/localhost；`/api/capture/stop` 先查任务再查 `Origin` 形成存在性探测。 |
| **H-19** | [server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L1076-L1086) | **`omem-blocked-targets.json` 安全拦截可被非规范端点字符串绕过**：按原始输入字符串精确查表，变换 iOS UDID 大小写（`ios:ABCD` vs `ios:abcd`）或增删 `tcp:` 前缀即可绕过防崩溃黑名单并直连同一台设备。 |
| **H-20** | [memgraph.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/memgraph.rs#L208-L280) | **倒置源图的原生内存函数预算误判**：`evaluate()` 直接沿 `n.parent` 核对 `ancestors` 与外层覆盖，未对 `source_direction == "inverted"` 的源图做方向归一化，违背 [native-memory-call-tree.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/native-memory-call-tree.md#L82)（切换方向不影响预算）。 |
| **H-21** | [memgraph_capture.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/memgraph_capture.rs#L144-L261)、[sysfirst.py](file:///Users/longyonggang/Documents/GitHub/unity-profiler/tools/memgraph/sysfirst.py#L153-L203)、[startup.py](file:///Users/longyonggang/Documents/GitHub/unity-profiler/tools/memgraph/startup.py#L41-L113) | **部署路径硬编码、未转义 `$` Activity 与孤儿/僵尸进程**：`memgraph_capture.rs` 硬编码编译期 `CARGO_MANIFEST_DIR` 和裸 `python3`，移动二进制即全部失效；`startup.py:80` 未 `shlex.quote(component)` 导致含 `$` 的内部类 Activity 被远端 shell 展开，且异常路径 `finally: pull()` 仍阻塞长达 121s 并泄漏手机端 `.pftrace`；`sysfirst.py` 终止仅杀本机 `adb` 遗留远端跟踪器；Rust 端 `stdin`/管道出错直接丢弃子进程产生僵尸进程且无超时。 |
| **H-22** | [transport/src/unity/profiler.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/transport/src/unity/profiler.rs#L336-L431)、[usb.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/transport/src/usb.rs#L236-L251)、[L754-L787](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/transport/src/usb.rs#L754-L787)、[native_stream.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/transport/src/unity/native_stream.rs#L1026-L1275) | **传输层卡死、管道死锁与静默失败**：CPU 抓包在设备暂停/断连（`kMessageDisconnect` 被忽略）时无法响应 `stop`/超时且退出未关闭 `memory_record_mode`/`deep_profiler`；`adb_host_command` 把 `host:forward` 第二段 `FAIL` 解析成长度 `0` 误判成功；`iproxy` 接管 `stderr` 却不读取易满管死锁；`encode_snap_to_unity_stream` 存在多处未检查下标、无环检测递归及 $O(N^2)$ 连接扫描。 |
| **H-23** | [bdwgc-tracker/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/unity/bdwgc-tracker/src/lib.rs#L348-L360) | **`.gca` `UPROF_REC_ALLOC` 长度校验少 4 字节**：载荷为 48 字节却仅校验 `< 44`，导致 44..=47 字节畸形记录穿透后 `UnexpectedEof` 中止整个文件解析。 |
| **H-24** | [UProfBdwgcPlanA.cpp](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/PlanA_Plugin/UProfBdwgcPlanA.cpp#L356-L370)、[UProfGcPlatform.h](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/Common/UProfGcPlatform.h#L139-L146)、[L264-L276](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/Common/UProfGcPlatform.h#L264-L276)、[UProfGcEngine.h](file:///Users/longyonggang/Documents/GitHub/unity-profiler/sdk/unity/BdwgcAllocTracker/Native/Common/UProfGcEngine.h#L183-L189) | **BDWGC SDK 其余高危问题**：`strchr(cname, '[')` 将泛型类（如 `List\`1[System.Byte[]]`）误当数组触发越界读取；Windows `MonotonicMicros()` 开机 21 天即乘法溢出；POSIX `WriteAll` 遇 BDWGC 挂起信号 `EINTR` 直接中止截断 `.gca`；活对象表 75% 满后静默丢事件且 `dropped_events == 0`；卸载 Plan B 未复位 `core.mode` 导致后续 Plan A 零 `FREE`。 |

### 4.4 前端交互、CLI、REPL 与 TUI

| 编号 | 位置 | 缺陷与影响 |
| --- | --- | --- |
| **H-25** | [app.js](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L447-L569)、[L4365-L4366](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L4365-L4366)、[L5086-L5516](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L5086-L5516)、[memgraph.js](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/memgraph.js#L906-L1293) | **异步导航竞态覆盖当前页面与污染 URL**：`switchModule` 与 `renderApp` 缺少全局代次校验，慢请求返回后可覆写新模块 DOM/URL，或在目标节点已卸载时抛 `null.innerHTML` 异常并触发顶层 `catch` 清空当前正常工作区。 |
| **H-26** | [crates/cli/src/tui.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/cli/src/tui.rs#L157-L197) | **TUI 终端未做 RAII 恢复且 `Ctrl+C` 无法退出**：无 `Drop` 守卫或 panic hook，一旦异常将终端永久滞留在 raw mode 与备用屏；事件循环未检查 `KeyModifiers::CONTROL`，按 `Ctrl+C` 被当作清空过滤词或输入字母 `c`。 |
| **H-27** | [crates/cli/src/editor.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/cli/src/editor.rs#L374-L386) | **REPL 按 `Ctrl+W` 在中文全角空格后必现 Panic**：`rfind(char::is_whitespace).map(|i| i + 1)` 假定空白字符占 1 字节，遇到 `\u{3000}`（3 字节）或 NBSP（2 字节）后 `buf.drain` 因非 UTF-8 字符边界直接崩溃。 |
| **H-28** | [crates/cli/src/main.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/cli/src/main.rs#L1571-L1581) | **CI `gate` 失败时未刷新 `stdout` 即调用 `std::process::exit(1)`**：在 CI 管道重定向（如 `gate ... > gate.md`）块缓冲模式下可能输出截断或空报告。 |

---

## 5. Medium / Low 级别重点问题汇总

### 5.1 后端与工具链（Medium）
- **CPU 分析细节**：`cpu_analysis.rs` 默认 `max_depth = 20` 在 `recompute_from_kept_work` 下直接丢弃深层子树耗时（而非折叠进截断节点），`select_frames_by_bounds` 越界帧号静默回退序号切片，`origin_ns == 0` 破坏泳道坐标；`cpu_detail.rs` 倒置对比未过滤 0 自耗时包装帧且过滤后的 wait 节点仍作为 0-call 壳层残留；`profiler.rs` 跨帧缺口回退帧时长未校验帧号连续、Pass 2 未传入自定义 VSync 分类表。
- **对比与泄漏检查**：`multi_compare.rs` 旧版 CPU 对比仅按名称合并（忽略分类）并在分母为 0 时伪造 `+100%`/`99.9`；`detect_scene_unload_leaks_snap`/`omem` 在跨会话或 GC 地址复用下仍按局部 ID/裸地址求交集。
- **Object Memory 与 Snapshot 预算/视图**：`omem/budget.rs` `Budget::merge` 静默覆盖同层重复 ID、空 `class_name` 归一化与 `workbench.rs`/`snap_deep.rs` 不一致、`OmemTier1Metrics.serialized_files_bytes` 与工作台口径冲突；`snap_budget.rs` 缺失的 0 实例类型被判 `missing` 导致总分失效、未拦截重复归一化平台别名、`record_devices` 无法补全 `"Unknown"` 平台；`snap/crawler.rs` Unity 6 v19 补充对象未连边；`unity_views.rs` 把 `-1` 未分配区钳到区 0（若区 0 为 GPU 则误分类）；`advisor.rs`/`snap_deep.rs` 存在重复资产与未引用 Bundle 资产双重计省；`backtrace.rs`/`object_memory.rs` 路径枚举缺少全局节点/队列上限。
- **服务端缓存与一致性**：`memgraph::CACHE` 持全局锁做磁盘 IO 且仅 2 槽 FIFO（单次 `view=frames` 即占满并在对比时抖动），大写十六进制 ID 触发缓存失效与 `vm-detail` 不匹配；`memgraph::reverse_flame` 按索引而非 `same_frame` 过滤合并帧、重复计入 `root.self_bytes`；`memgraph_capture::authorized` 任一锁屏 iPhone 阻断全部健康设备；`unity_launch.py` 畸形 `sysfirst.json` 拖垮全部普通 Android 目标；`system_vm.py` 多线程 `mmap` `fd` 证人交错误报错、0 字节 `mprotect` 误拆分 VMA；`/api/snap/{allocations,references,dominators}` 缺乏分页易产生超大 JSON；`load_snap`/`load_omem`/`load_raw` 无并发单飞去重（首开并行请求放大 4–6× 峰值内存）；`/api/memgraph/list` 在缺少部分 XTools 时每次列表刷新同步反复拉起子进程；全局 `.lock().unwrap()` 存在锁中毒雪崩风险；所有错误统一返回 HTTP `400`。
- **存储与持久化**：`store/mod.rs` 入库单文件计算 3 遍 SHA-256 并全量拷贝缓冲区（约 4× 文件体积内存峰值）；`evaluate_budget_gate` 0 检查项静默通过、基线为 0 时 `delta_pct` 返回 `0.0`；`prune_old_blobs(dry_run=true)` 重复统计共享 blob；`asset-tracker/store.rs` 批次哈希 `fnv64_hex` 仅哈希序号忽略载荷、非原子写 `chunks_index.json`/`manifest.json`、迟到批次可把 `Complete` 回退为 `Recording`、重复导入使 `gap_count` 翻倍。

### 5.2 前端、SDK 与 CLI（Medium / Low）
- **Web 前端**：
  - [app.js](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L1373)、[L1479-L1502](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/app.js#L1479-L1502)：CPU 详情点击线程行与推荐项“Investigate”仅修改已废弃的 `threadFilter`/`categoryFilter`，页面重绘无任何过滤效果。
  - [lifetime.js](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/lifetime.js#L49-L115)、[L238-L285](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/assets/lifetime.js#L238-L285)：未实现 `bundle_closed`/槽位替换/`ambiguous_release`、`UnknownRoot` 名称键不匹配；每事件重建全图边（$O(E \cdot |Edges|)$）；时间戳轻微倒退抛未捕获异常打崩详情页；中段录制遇前置 `allocation_freed` 清空整条分配曲线；`altTrend` 失败会话残留空行；极窄容器触发 `NaN`。
  - 交互与布局缺陷：ALT 对比选同会话后下拉框被销毁导致卡死；`snap` `leak3` 未同步 URL hash；`omReturn` 用 `replaceState` 重复历史项；Android 归栈切换用 `pushState` 污染返回历史；iOS 采集失败后 `<select>` 永久置灰、CPU 停止失败后按钮永久置灰；`res.json()` 未先判 `res.ok`/MIME；991px 宽多处粘性列遮挡与下拉框竖排折行；`styles.css` 缺少 `native`/`android` 主题变量。
- **CLI / REPL / TUI**：
  - [README.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/README.md#L88-L96) 文档漂移：示例中的 `ingest --app-version`（实际为 `--version`）、`ingest --pin`（无该参数，仅 `--baseline`）与顶层 `prune` 子命令（实际为 `sessions --prune-older-than-days`）均无法执行。
  - TUI Tab 4/5/6（Leaks、All Memory、Diff）游标移动无滚动渲染且忽略 `KeyEventKind::Repeat`；REPL 有 6 个已实现命令（`query`/`waste`/`memmap`/`mergedroots`/`sandwich`/`inverted`）缺失于 `COMMAND_SPECS`（无帮助、无补全、无高亮），裸 `'android` 失效，`\"` 转义引号破坏分号切分，表达式求值溢出截断；CLI `object-memory --refs --json` 忽略 `--json`、`profile --calltree` 与深度参数互斥被静默忽略、`capture --no-gc` 为空操作、`repl -c` 遇未知命令仍退出码 0、`lifetime` 子命令忽略 `--lang en`、`repl.rs` 横幅硬编码 `v0.1.0`（实际 `0.2.0`）。
- **敏感/内部标识提交与文档漂移**：[tools/memgraph/sysfirst.py](file:///Users/longyonggang/Documents/GitHub/unity-profiler/tools/memgraph/sysfirst.py#L7-L9)、[crates/server/src/lib.rs](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/server/src/lib.rs#L822) 与 [tools/memgraph/vm_leaf.py](file:///Users/longyonggang/Documents/GitHub/unity-profiler/tools/memgraph/vm_leaf.py#L10) 中直接提交了真实内部包名、APK/so SHA-256 摘要及设备型号，与 [docs/web-capture-targets.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/web-capture-targets.md#L3) 规范冲突；[crates/platforms/README.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/crates/platforms/README.md) 描述的 crate 布局与实际实现在 `server/src/memgraph*.rs` + `tools/memgraph/` 脱节；[docs/native-memory-call-tree.md](file:///Users/longyonggang/Documents/GitHub/unity-profiler/docs/native-memory-call-tree.md#L29) 提及的 `PROFILER_SHARED` 已不再使用。

---

## 6. 建议修复优先级（Roadmap）

1. **P0（安全与崩溃阻断 — 建议立即修复）**：
   - 统一对 `session_id` / `artifact_id` 实施严格字符集校验，关闭全局 `Access-Control-Allow-Origin: *`，将回环 + `Host` + `Origin` + `Sec-Fetch-Site` 守卫覆盖全部本机数据/入库/抓包接口，并规范化 `omem-blocked-targets.json` 键比对。
   - 清除 `app.js` 内联 `onclick` 字符串拼接，改为 `data-*` 属性 + 事件委托彻底根除 DOM XSS。
   - 加固 HTTP 解析器（流式/分接口大小限制、拒绝无界行长与 `chunked` 失步）与 `SnapshotReader`（全部容量/偏移先校验边界与 `checked_add`/`checked_sub`）。
   - 修复 `native_stream.rs` Unity 6 v19 打包索引基数，避免真实 Unity 6 项目抓包必败。
   - 在实机接入 `BdwgcAllocTracker` 前重构基线遍历、锁顺序、arm64 PAC 剥离、Hybrid `PTRFREE` 去重与 Plan B 补丁（或显式标记为实验原型）。
2. **P1（核心分析正确性与可用性）**：
   - 修复 PD3U 工作线程帧号锁死、末帧 `end_ns` 缺失、`cpu/budget.rs` 同刻兄弟排序与 `Owner::Wait` 内联 Job 归因、`memgraph::evaluate` 倒置源图预算评估。
   - 修复 Asset Lifetime 的 `RevokedDangling`/死对象出边、`simulate_release` `Unload(false)` 排除、`analyze_preloads` 多分配与积分口径、`load_lifetime_session` 缓存顺序，以及 C# SDK 丢批/命令解析/并发竞态。
   - 修复 `editor.rs` 中文空格 `Ctrl+W` panic、`tui.rs` 终端 RAII 恢复与 `Ctrl+C`、`gate` 退出前 flush `stdout`、两处非原子 store 写入及 `startup.py`/`sysfirst.py`/`memgraph_capture.rs` 的子进程回收与部署路径。
3. **P2（大规模性能、前端体验与文档对齐）**：
   - 消除 `.snap` 图构建 $O(D^2)$ 与 3× 泄漏壳全图 BFS，修复长字符串 80 字符误去重；为 `load_snap`/重型分析加单飞去重与分页。
   - 前端增加全局导航渲染代次防竞态，修复 991px 表格遮挡、筛选框竖排折行、CPU 对比初始空白、Android 归栈切换污染返回历史、侧栏分组及 1 份 `.omem` 自对比入口；同步修正 `README.md` 与 `docs/` 漂移并清理源码中的内部包名/摘要。
