# Native Memory Call Tree

## 本机部署与数据

工作台按工程 → 平台 → 档位 → 精确机型匹配。iOS 使用原始 .memgraph，Android 可导入离线报告。请在本机或获准的私有工作台运行，原始图可能含私有内存和路径。默认使用 127.0.0.1，公网部署不在本次范围内。

同级目录 ios-xtools 的 xmalloc-history 是独立 Rust 二进制包。可用 IOS_XTOOLS_ROOT 指定其本地 checkout。运行 `python3 tools/memgraph/build.py`，再运行 `cargo run -p unity-profiler -- serve --bind 127.0.0.1:8080`。release 构建时两条命令都加 --release。将生成的 up-memgraph-export 与 unity-profiler 放在同一目录。适配器直接调用解析器 build_tree 和 totals，不依赖终端缩进、四舍五入的大小文本或 Profiler/ios-tools 的 HTML 页面。适配器依赖上游内部 Rust 模块，更新 ios-xtools 后需重建、复核 schema 和根节点总量。

POST /api/memgraph/import 接收原始文件体。数据目录 memgraphs 下按内容摘要保存 .memgraph 原件、.json 派生树和 .summary 摘要。GET /api/memgraph/list、summary?id=、children?id=&pa=0 分别取列表、单份摘要和直接子节点。对比在 children 加 b 和 pb，缺侧省略对应父索引。schema 1 的每行包含 parent、symbol、module、uuid、offset、named、bytes、count、self_bytes、self_count。Total 为含子分支整数，Self 从 Total 扣除直接子节点，逐节点校验。计算范围是有栈 malloc 大小及 VM 计费大小（dirty + swapped out 减 volatile purgable，饱和减法）。无栈 malloc、无栈 VM、无法映射 VM 和未符号化节点独立报告。Footprint 仅在原图明确提供时显示。完整构建 UUID、硬件机型和口径一致才可对齐，按父路径、镜像 UUID、偏移与可用符号匹配。无 UUID 或重复身份不猜配。采集时刻来自 processDescriptionString 的 Date/Time，缺失时不借用上传时间。

## 函数预算

将 docs/examples/memgraph-budget.json 按需放在数据目录根下。无默认正式阈值。档位必须同时匹配 models、source、observation、domain、basis、sampling。每个规则需要镜像 module 和 exact 精确名称或 prefix 字面前缀二选一。ancestors 为从外向内的连续直接祖先签名。metric 支持 bytes 或 count，limit 为可选的同单位整数，留空只观察。沿树按父先子后遍历，同一路径命中后不再加后代，独立路径分别计数；不同规则不可相加。结果列出命中数和示例。镜像身份不明确、无命中、缺阈值或覆盖不完整时不会报告达标；可证的已观测值已超限仍标示超限。

## Android 下一阶段，尚未采集

仅限自有 App 的授权 Dev 环境。按进程身份、进程启动时刻和业务检查点关联两路独立原件，均保留内容摘要、时间基准、采集范围、丢失计数和版本，可单独回查。

* 事件原件保留官方 Bionic malloc instrumentation 或 Perfetto heapprofd 的分配、释放、realloc、栈、原始请求大小与采样参数。另采 mmap、munmap、mremap、原地址区间、代次、文件身份和 offset，区分逐笔与采样。采样权重与原始次数分列。
* 检查点原件保留同进程 /proc/&lt;pid&gt;/smaps 原文及读起止时间，包括匿名 VMA、路径、设备号、inode、权限、文件偏移、Size、RSS、PSS 和私有共享明细。RSS 与 PSS 各自独立，不相加。采集前已有映射缺栈归未知，首次观察时间不作为创建时间。
* 派生归因账以进程和启动时间、存活半开地址区间、映射代次、文件身份与偏移交集关联。保留两侧原件 ID、事件序号范围、VMA 行号、检查点、匹配证据、置信度、无法匹配原因、修正前后值、规则版本及差额。只修正派生账，绝不覆盖原件。VMA 合并拆分、部分解除映射、地址复用、分配器后备区间和采样窗口竞态都需保留不确定部分。不可把 VMA 驻留按比例摊给多个 malloc 子对象或调用者。分配和后备 VM 独立核对，不相加。
* 分开定义 requested / reserved / resident / attributed、采样和逐笔预算。ART Java 与 Graphics/GPU 分别接入，驱动私有或外部内存不假定由 smaps 覆盖。保留 other 和 unattributed。验收需覆盖 realloc 成败和移址、部分 munmap、mremap、跨检查点地址复用、VMA 合并拆分、事件丢失、缺栈和重复计账；用两份不可变原件重算并比较差额。当前未做任何 Android 设备操作。

## 采集入口

侧栏 Malloc Stack Log 是可折叠分组。iOS Malloc Stack Log 和 Android Malloc Stack Log 分开显示。Android 设备采集有运行后采样和独立测试探针两条路径，尚待真机验证。

iOS 的真机操作只允许在绑定回环地址的同源工作台执行。先在 ios-xtools 编译 release 版 xmsl-collector，再执行适配器构建脚本。选择框仅列出本机数据目录 memgraph-devices.json 明确允许、当前 USB 已连接的 UDID 与 Bundle ID 组合。文件为数组，例如 `[{"udid":"替换为已授权设备编号","bundle":"com.example.app"}]`。默认没有授权目标。网页不能写入授权名单。设备信任、开发模式、DVT 可用性及目标 App 的实际安装情况仍取决于设备环境。

点击启动时需要再次确认可能中断或重启 App。工作台只执行固定的 xmsl-collector --dvt --udid … --bundle … --out …。本机服务分阶段显示启动采集、解析入库和完成或失败。采集器超时仅停止本机子进程。成功才会打开调用树。未在本轮启动或重启真机 App。

## Android 历史报告只读接入

原始资料来自独立的 Profiler/android-tools。使用 `python3 -B tools/memgraph/import_android.py --data-dir <工作台数据目录> <报告.json> ...` 离线导入。脚本默认从相邻 Profiler/shared 载入已有的紧凑树校验和分组实现，可通过 PROFILER_SHARED 指向对应目录。不会执行采集或准备流程。每份原始 JSON 以内容摘要为文件名独立保存为 memgraphs/*.evidence，派生记录的 evidence_id 可回查原件。保留来源文件不变；报告中仅有路径的外部文件不自动跟随或复制。

* android_app_memory_calltree_compact_v1 支持直接读 rss、requested、usable、app_rss、collector_rss 独立树，验证父子大小与进程 RSS。复用上游已合并的调用路径，不重复累加来源。同名文本缺少稳定镜像信息时不启用预算和跨报告配对。
* android-tools 原始 raw_smaps 快照按 mappings 的 Size、RSS、PSS 分开逐项列示，单位由 KiB 还原为字节。保留原始映射地址、文件偏移、匿名映射和进程启动标识。与 meminfo 不同源的总计独立保存。
* Perfetto 原生采样分析的 top_callsites 只构建报告列出的调用点树。按 upid、pid、heap_name 匹配 profiles。未列出的估算量独立显示，不能据此分配 RSS/PSS。未核实的版本、机型及采集时刻不推断。当前仅有离线分析资料，原始逐笔事件与同检查点水位的联合归因尚未验证。

## 复用边界与离线对账

| 来源 | 已复用或核对 | 尚有限制 |
|---|---|---|
| ios-xtools | 通过本机辅助程序使用 xmalloc_history 的 build_tree 和 totals，保留整数大小与次数。xmsl-collector 仅在授权目标上编排 | 本轮没有重启应用或进行设备采集。无符号帧不能仅凭显示名跨构建配对 |
| Profiler/ios-tools | 核对 calltree.py 的 -allBySize -fullStacks 逐组解析口径 | 未复用 HTML 或缩进文本。该分组与 Rust 树不能默认互换 |
| Profiler/android-tools 和 Profiler/shared | 读取 compact_v1 的标签、类型、总量、自身、次数、子节点和分组索引，使用共享校验和已有聚合结果 | 工作台额外验证整数、树与汇总的一致性和映射区间。仅有函数文本时不判预算达标 |

工作台负责列表、筛选、详情、趋势、对比及预算入口。Android 历史水位只在同一设备标识、包、PID、启动标识且有采集时刻时比较。真实历史 ChentangGuard 的 PID 17240 两次检查点 RSS、PSS 分别减少 96 KiB。PID 20163 的采样报告单独保留。两次水位变化不能证明某个分配栈释放了内存。

可选关联两份独立原件，使用以下命令。

```sh
python3 -B tools/memgraph/import_android.py --data-dir <目录> --events events.json --smaps smaps.json compact.json
```

适配器 v2 按内容摘要保存三份原件，派生索引包含版本、来源及附属证据摘要。旧版索引不会自动合并。仅当 package、serial、pid、process_start_ticks、checkpoint_id 齐全且一致，附属 JSON 分别具有非空 events 列表和 raw_smaps 时，才对相应来源标记 identity_only。缺失或不一致保留原因。身份一致仍需另行核对映射代次、文件身份与偏移、采集窗口和事件丢失。

GET /api/memgraph/corrections 提供 RSS 导出对应的逐 VMA 修正账。用原 RSS 核对 malloc 驻留、剩余映射和未知项的和，再扣除已核实的工具独占部分。工具覆盖不完整时，扣除后保留量仍可能含工具开销。可从 compact 报告复算这些等式，尚未用真实同检查点的原始事件和 smaps 重放逐笔归因。

在相邻 Profiler 环境运行 `../Profiler/android-tools/.venv/bin/python -B tests/android_contract.py`。受控 test.app 样本的进程 RSS 为 12,288 B，工具独占 4,096 B，保留 8,192 B。请求 300 B、可用 320 B 各自独立。篡改请求或剩余映射汇总、重复区间、非整数大小均拒绝导入。此样本只验证适配器，不能作为真机预算或采集覆盖证据。

## Android 下一阶段真机验收（待执行，独立于 MOBA 交接）

交付单位为同一自有 Dev App、同一进程实例、同一业务检查点的一份整账。沿用 android-tools、Python 归账和受支持的应用内埋点，暂缓重写采集器。在正常授权范围内从冷启动尽早记录，禁止绕过权限、修改系统或自动重启设备。记录进程启动、首个有效事件、首次完整快照和每次检查点的前后时间界限，标明未观测窗口。

1. 启动前能取得的映射清单与进程继承映射建立基线，注明证据时刻。按地址区间、权限、设备号、inode、路径、文件偏移及映射代次追查系统库、文件和匿名来源。缺少历史创建栈时单列。首次看到的时间不能充当创建时间，无法证实继承的区间保留来源未知。
2. 启动后在旧 backing 上新建的子分配仍保留自己的事件、调用栈、请求字节和存活范围。按地址存活期核对复用、部分解除映射及迁移。在请求账中逐笔追踪，在驻留账中只认有独立证据的归属，剩余量留在相应 VMA。不得把整个旧映射的 RSS 重复计给子分配。
3. 为每个场景预先记录预期大小、调用点、操作顺序和检查点。保留事件流和原始 smaps 两份独立证据，派生账逐项给出原值、修正值、关联依据、可信度、未匹配原因和差额。重放结果应一致。

| 真机受控场景 | 核对操作和证据 |
|---|---|
| 继承区间及后续子分配 | 在已知旧区间验证新分配和释放。新分配有独立栈和字节，旧区间可缺历史栈。无可证重用时该用例仍待验 |
| 匿名映射 | 从已知函数映射已知页数，分批触页、部分解除映射、复用地址并释放。检查创建栈、存活范围和各检查点 RSS/PSS |
| 文件映射 | 已知文件与偏移，分别在建立、按页访问、共享及解除映射后核对。分开列映射 Size 和实际驻留，记录预读及共享影响 |
| GPU 与共享内存 | 用受支持图形 API 创建、绑定、使用、等待完成并释放已知资源。逐项核对 App 请求、实现报告的分配大小、共享缓冲标识和可见映射。相同 backing 去重，逻辑释放和实际回收分别记录。驱动私有、外部及无权限部分说明范围，无法测量时字节记未知 |

验收时分别对齐进程 RSS、PSS 与对应的原始 VMA 合计，列明工具独占、已归属、共享未分配、未知及差额。不得合加 RSS 与 PSS，禁止把 GPU 请求或驱动外部估算叠加到 smaps。逐笔请求单独按分配、realloc 与释放重放。对账守恒和栈覆盖分别判定，差额为零不能代替覆盖验收。

每项缺口列出原因、受影响记录数、可证字节或未知、证据位置及下一步。启动后自有可控分配缺栈按采集缺陷处理，定位插桩启动时机、事件丢失或展开失败并复测。已有栈但无符号时保留镜像身份和偏移，补符号后重解。采样未命中、权限受限、驱动不可见、历史栈缺失、检查点竞态各自单列。仅有采样或离线历史导出时，逐笔完整性仍待验收。

## Android 本机采集与验证范围

仅在本机回环服务使用。当前依赖相邻 Profiler/android-tools 的 .venv、Profiler/shared、本机 ADB 和本机缓存的 Perfetto Trace Processor。工作台数据目录中的 android-devices.json 是本机授权列表，网页不能设置命令、路径或任意目标。以下仅示意格式，摘要需替换为实际 APK 的 64 位十六进制 SHA-256。网页不自动安装 APK。

```json
[
  {"serial":"授权设备","package":"dev.example.app","build":"已核对的独立开发版 APK 摘要"},
  {"serial":"授权设备","build":"已安装 UP Allocation Probe 的 APK 摘要"}
]
```

* 指定 package 时，已有 android-tools 对运行中的独立可调试 APK 做 10 秒 heapprofd 采样，间隔 4096 字节。读取前后独立的 Memory Info 和 smaps，检查 PID 及启动时间。不会重启业务 App。保存原始 pftrace、前后报告及导出树。区间估算与两侧水位不能视为同一时刻。主机请求时间、结束观测时间和设备首末 dump 分开保存，首个 dump 不能代表第一笔分配时间。无逐帧次数时隐藏次数列，预算仅允许估算字节，覆盖不全不判达标。
* 不指定 package 时仅针对 dev.unityprofiler.probe。用 bash tools/memgraph/probe/build.sh 在 Mac 上生成独立 arm64 测试 APK，使用 Unity 自带 AndroidPlayer SDK、NDK 和 OpenJDK。构建产物位于临时目录，每次构建生成独立测试签名。启动测试进程，在 Instrumentation.onStart 建立初始基线，不能覆盖此前的系统初始化。记录真实操作完成时的 Java 调用点和行号，不代表完整原生回溯。测试包括 2 MiB malloc、2 MiB 匿名及 2 MiB 文件映射、写入触页、4 MiB RGBA 纹理、删除并等待完成及释放。GPU 仅记录应用逻辑请求与删除。读取 smaps 本身及保留报告会占用进程内存，此开销未完整隔离。
* up.dev.checkpoints.v1 仅接受完整增删事件。原文、事件数组和各检查点 smaps 按摘要独立保留。逐区间验证顺序、映射边界和文件 inode。只归属完整匹配的独占区间，拆分或合并的 VMA 留在剩余账中。基线身份相同不能证明沿用同一代映射。重映射、部分解除、驱动实际回收和系统启动前的栈尚待验证。直接从探针取出的 JSON 需要有经核对的 serial 和 build，工作台采集时由本机添加。
* iOS 和 Android 的 Call Tree 与火焰图共用方向，首次按源栈展示。优先读取导出或采集参数中的 `invert`、`source_direction`、`direction`。缺少参数时跳过明确标记的包装层，只检查首层真实函数。全部命中已知分配入口时推断为倒置，普通调用入口推断为正向。混合或符号不明时默认正向，界面区分参数、推断和默认值。
* 仅在显示方向与源栈不同时，从各节点独占值沿父帧重新聚合。切换方向不影响预算和总量。对比默认采用 B 的源方向，A、B 各自转换到显示方向后按路径对齐。火焰图按当前口径的累计字节绘制，点击色块聚焦，点击祖先可返回。

使用 tests/android_contract.py 和 tests/android_checkpoints.py 核对受控样本，数据不能作为实际性能指标。真机验收仍需从已授权目标执行并取得真实原件。
