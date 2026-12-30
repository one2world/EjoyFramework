# Web 真机录制的目标与配置

工作台在本机回环地址运行。启动授权由主机维护，网页只能选择授权范围内的目标。不要在仓库提交实际设备标识、构建摘要、符号、采集文件或本机配置。

| 入口 | 目标选择 | 可调整 | 约束 |
| --- | --- | --- | --- |
| CPU Profiler | Unity Player 连接 | 帧数上限、时长、读取超时、Deep、GC.Alloc 栈 | 帧数 0 仅按时间，非零时先到任一上限即停止 |
| Object Memory | Unity Player 连接 | 引用关系、读取超时 | 受保护目标禁止采样，关闭引用也不解除限制 |
| Memory Snapshot | Unity Player 连接 | 对象、原生分配、调用点、栈逐级增加，读取超时 | 范围对应协议位 3、7、15、31。协议不提供强制 GC |
| Asset Lifetime | 在线 SDK 的具体进程 | 场景、Marker、开始和结束 | 普通启动不能替代 SDK 心跳和同步加载检查 |
| iOS Malloc Stack Log | USB 设备及已安装的授权 bundle | 采集器超时、重启确认 | 由 XTools 开启 MallocStackLogging 和 MallocStackLoggingNoCompact |
| Android Malloc Stack Log | 授权序列号、包与 APK 摘要 | 通用 Perfetto 可选运行中或冷启动、时长、采样间隔 | 专用系统映射套件限已验证的开发构建和 ROM，检查点固定。独立探针只用于其自身测试 |

## 授权与发现

本机数据目录中的配置由服务端读取。示例中的值都要换成已授权测试目标的真实标识。

- `memgraph-devices.json` 保存 iOS 设备和应用配对的数组，例如 `[{"udid":"DEVICE_ID","bundle":"com.example.game"}]`。通过 USB 和 pymobiledevice3 校验用户应用。普通启动保留已有进程，MSL 启动需要单独确认。
- `android-devices.json` 的普通开发版条目形如 `[{"serial":"DEVICE_ID","package":"com.example.game","build":"BASE_APK_SHA256"}]`。需要独立 APK、64 位小写十六进制 SHA-256、可用的 run-as 及属于所选包的启动组件。缺少 package 是独立探针的专用格式，普通应用不可省略。
- `sysfirst.json` 单独授权系统映射套件。设备在线不保证套件可用。观察器、匹配的符号和 LLVM 工具、Trace Processor 均须就绪。不会自动转用其他包或用 Perfetto 堆采样代替映射账。
- 普通启动与 Player 连接分开。iOS USB 只能确定设备，不能凭 USB 断言前台包。Android 连接指定序列号和 Unity 套接字。手填 TCP 地址仅标识网络端点。启动后请核实前台应用和连接。
- iOS 工具默认从工作台可执行文件所在目录查找。可通过主机环境变量 `UNITY_PROFILER_XTOOLS_DIR` 指向绝对目录，内含 xmsl-collector、up-memgraph-export、xfootprint、xvmmap。Android 采集使用本机 ADB，端口可由 `ANDROID_ADB_SERVER_PORT` 指定。可通过 `ANDROID_TOOLS_TRACE_PROCESSOR` 指定本机 Trace Processor。

## 验收

分别测试设备断连、卸载、同名异包、摘要变化、重新授权和过期作业取消。核对发给设备的目标、进程、请求参数和产物 ID。只有从网页执行成功并核实对应新文件后才计入录制通过。文件选择器导入另测，核对原文件名、采集时间及列表和趋势，缺失时间不得用导入时刻代替。

## 同一工作台的任务协调

顶栏「任务」显示当前服务实例中正在进行的启动、真机采集和在线 SDK 录制。设备清单在打开窗口或点刷新时重查。USB 在线、发现 Player、存在可启动应用和采集工具可用分别核对。

- 每台 USB 设备同时只允许一个占用操作，包含启动其他应用。不同设备可并行。网络端点按 IP 协调，未提供设备身份时无法把网络与 USB 两条连接认定为同一部手机。
- 旧 Asset Lifetime SDK 只有进程和平台标识。SDK 活跃时保守阻止同平台和无法判断平台的设备操作，未提供平台时阻止所有可能冲突的设备操作。心跳超过 20 秒失效，恢复后网页须重新选择进程，旧命令不转发。
- 停止请求绑定具体任务。CPU 等待完整帧，原生采集等待采集器退出。等待期间仍占用目标，结束后才允许下一次操作。没有完整产物时不能据此判断保存成功。
- 本机独立工作台进程、Unity Editor 和外部工具不共享此任务表。请勿用多份服务实例并行操作同一台手机。
