# Android CPU 离线记录

两个命令直接调用 unity_analysis::platform_cpu。无需浏览器、Web 服务、手机或 ADB。
需要 Python 3.9+，默认解释器为 python3（Windows 为 python），可设置 UPROF_PYTHON。
导入 Simpleperf 时设置 UPROF_SIMPLEPERF_DIR 指向可信 NDK 自带的 simpleperf 目录，或设置 ANDROID_NDK_HOME。目录应含 simpleperf_report_lib.py 及主机报告库。
导入 System Trace 时设置 UPROF_TRACE_PROCESSOR 指向 trace_processor_shell 可执行文件，或使用 PATH 中的同名工具。
读取和导出已入库记录只使用 Python 标准库。

```sh
unity-profiler simpleperf import perf.data
unity-profiler simpleperf report "$SP_ID" --tid 11237
unity-profiler simpleperf export "$SP_ID" --output cycles.json
unity-profiler system-trace import capture.pftrace
unity-profiler system-trace report "$TRACE_ID"
unity-profiler system-trace export "$TRACE_ID" --utid 495 \
  --start-ns 1736200000000 --end-ns 1740200000000 --output selected.json
```

ID 取自 import 的 JSON 输出。示例线程与时间来自下方测试文件。两个入口均可用 --data-dir 指定仓库。
记录路径为 <data-dir>/android-cpu/<source>/<id>/，默认数据目录为 .unity-profiler。
original 保留原件，record.json 使用 android-cpu/v1，包含原文件名、来源、SHA-256、解析证据与可空采集身份。
rows.jsonl 保存标准化明细。导入在临时目录完成后整体发布。读取时核对原件与明细摘要。
时间窗口使用采样时钟的纳秒半开区间，不由导入时间推算实际采集时间。export 写入新文件，内容与相同选区的 report 相同。

- Simpleperf 按事件、PID、TID 汇总整数 period。样本保留叶端在前的栈。含 off-CPU 标记的混合记录暂拒绝。未验证多路复用校正及丢样数。
- System Trace 按 utid 汇总，空闲线程另按 CPU 分开。仅从 sched 计算 running_ns，thread_state.Running 用于核对。R 和 R+ 汇总为 runnable_ns，D 与 S 分列。忽略未闭合时长并报告条数。缺记录保持空值，只有 GPU 计数的轨迹拒绝发布为 CPU 数据。
- 此版本未接入原有 sessions、Web 页面、真机录制或跨记录比较。

## 设备互斥

同一主机用户的 CLI、REPL 和 Web 设备任务通过 ~/.unity-profiler-locks/ 下的文件使用系统独占锁。锁文件名为设备键的 UTF-8 字节十六进制编码。Android 使用精确 serial，iOS 使用小写 UDID，TCP 使用规范化 IP。同一设备的不同 App 共用锁。锁的有效期由打开的文件句柄决定，文件内容仅供冲突诊断，不应依据文件存在判断占用或手动删除锁文件。

USB 和网络身份没有可靠对应时无法合并。外部工具、不同系统用户、未接入锁的脚本及缺少稳定设备身份的旧 ALT SDK 不受该机制保证。进程退出会释放锁，不能证明独立的设备端作业已结束。

## 离线回归

```sh
cargo test --offline --locked -p profiler-server --lib operations::tests
cargo test --offline --locked -p profiler-transport --lib device_lock
python3 tests/platform_cpu_offline.py target/debug/unity-profiler perf.data wake.atr
```

测试脚本验证文件 SHA-256。使用 AOSP system/extras fc2494a2abd7ab21774d03deb09c1362bbb0bba8 的 simpleperf/testdata/perf_with_callchain_record.data 和 external/perfetto 40b529923598b739b2892a536a7692eedbed5685 的 test/data/sched_wakeup_trace.atr。不要将这些数据计入项目真机验收。
