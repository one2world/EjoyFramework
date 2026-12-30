# 平台 CPU 工作台

使用本机回环地址启动服务。三个入口共用记录列表、按文件名或 ID 搜索、线程筛选、纳秒区间和 JSON 导出。筛选使用左闭右开区间，时间使用原记录时钟。分析详情可复制地址，筛选参数保留在 URL 中。

| 入口 | 数据来源 | 解释 |
| --- | --- | --- |
| Android Simpleperf | 导入 perf.data | 按事件、PID、TID 汇总 period，按事件分别解释单位 |
| Android System Trace | 导入 Perfetto 支持的调度记录，如 .pftrace、.atr | 按 UTID 查询调度、就绪、休眠和不可中断时长，保留未知和未完成项 |
| Apple Time Profiler | 后端调用 Xcode xctrace 或导入单次运行的 time-profile XML | 按 PID、TID 汇总样本及纳秒权重。采样权重不能当作墙钟时间 |

Android 使用[离线工具和配置](android-cpu-offline.md)，需在启动服务之前配置 NDK ReportLib、Trace Processor 和 Python。CLI 与 Web 使用同一个数据目录时可读取相同记录。两个 Android 模块目前提供离线分析，未提供设备录制。两个采样模块展示每个分组按权重排序的前 50 条调用路径，叶端在前。总样本和权重覆盖整个选区，JSON 中的 paths 也只包含前 50 条。

## Time Profiler

在服务数据目录建立 `time-profiler-targets.json`，只列出允许附加的目标。无此文件时仍可导入 XML。以下值为示例，iOS 使用设备 UDID 和进程可执行名，macOS 使用 macos 和进程名。也可临时填写字符串形式的 PID，进程退出后请立即清除，避免 PID 复用。

```json
[
  {"udid":"macos","process":"MyGame"},
  {"udid":"00000000-0000000000000000","process":"MyGame"}
]
```

目标需已运行并允许 Instruments 附加。选择目标后可录制 1 到 120 秒，后端持有设备锁直到处理完成。Xcode 的准备、保存和导出会增加等待时间。关闭对话框不会终止任务。成功后 `apple-cpu/time-profiler/<id>/` 保存 capture.trace、original（XML）、rows.jsonl 和 record.json。导入 XML 时不含 capture.trace。失败时清理暂存目录。每次读取报告会校验 XML 和行数据的 SHA-256。

已有 .trace 是目录包，请先在有 Xcode 的 Mac 上导出单次运行的 XML，再用网页导入。按需修改运行编号。

```sh
xcrun xctrace export --input capture.trace \
  --xpath '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]' \
  --output time-profile.xml
```

## 接口与验证

前端 `crates/server/assets/platform_cpu.js` 只负责交互和展示。Rust `platform_cpu_api.rs` 校验请求、授权目标和设备互斥，分析层 `platform_cpu::execute` 运行内嵌适配器。所有接口前缀为 `/api/platform-cpu/`，必须指定 source 为 simpleperf、system-trace 或 time-profiler。POST 要求同源 Origin。

| 方法 | 路径 | 参数 |
| --- | --- | --- |
| GET | list | 返回 items |
| POST | import | name 为原文件名，正文为文件字节 |
| GET | report | id，选填 tid 或 utid、成对的 start_ns 和 end_ns。导出直接下载此响应 |
| GET | targets | 仅 time-profiler，读取配置，不代表设备在线 |
| POST | capture | 仅 time-profiler，正文为含 target 对象和 seconds 的 JSON |

在隔离数据目录的测试服务上运行以下命令。集成测试写入三份记录，Android 测试数据使用离线文档中的 AOSP 样本，XML 使用真实导出。

```sh
python3 tests/platform_cpu_web.py 18780 perf.data wake.atr time-profile.xml
node --test tests/platform_cpu_web.mjs tests/archive-navigation.mjs
python3 tests/platform_cpu_edge.py
```
