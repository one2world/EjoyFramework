# Android 冷启动整包内存验收台账

目标是同一业务检查点、同一安装版本下所有包内进程的实测水位和有证据的来源树。当前结论为未通过整包验收。新增 API 按实际内存状态变化归到下列路径，未归类者单列待查，禁止因采集器不支持而删除目标。表中“补”均为待实现观测。

## 证据合同

- 先记录设备启动标识、包与签名、构建摘要、UID、进程角色、PID、启动 ticks、时钟与偏差、检查点窗口。冷启动要求预布置、确认旧进程退出、新进程创建、首条可观测事件、最早 maps、首帧和可交互标记分开记录。对已继承的库和匿名区保留文件身份、偏移及未知创建者。主进程、服务、隔离进程分别列出，不能单凭 UID 认领。外部进程只保留系统提供的可归属汇总。
- 原始事件、smaps、Memory Info、运行清单和符号索引独立保存及校验。原始事件留线程与序号、开始/结束时间、参数、返回值、栈 ID、Build ID/相对 PC、缺栈与丢失标志。派生记录保留事件行号、存活代次、前后范围、请求长度、修正长度与理由、交叠候选、置信度和未配原因。不可把派生值回填原件。
- 栈归属分为请求、映射创建、最后设权、页面首次访问、当前持有。每棵树各自对账。只有确认唯一归属才向下分配字节，合并区只给共同帧，未知独立保留。每个 Root 加总独占值一次。失败操作保留但不修改账。底层唯一事件保留一次，上层转发和逻辑资源通过关联 ID 连接。
- 按进程列 PSS、RSS、SwapPss、Graphics、驱动可见量和差额。仅在确认全体进程、同口径及时间窗口后报告包内 PSS 合计。RSS 不跨进程当作去重实占。GPU 请求、进程内映射、系统计费、外部共享持有和物理驻留分列。不能以请求量补足水位。
- 缺失原因分未接入、启动前、事件丢失、缺符号、有地址无栈、合并歧义、跨窗口、权限及厂商不可见。可控新分配缺栈算缺陷。可观测状态不等于事件全覆盖。

## API 覆盖与验证矩阵

每行以进程身份和检查点为公共键。实证仅指开发版 PID 27040，静态代码出现不代表该轮执行。

|路径及代表 API|实际变化与取证选择|额外去重键、启动风险|现有证据与真机验收正反例|
|---|---|---|---|
|进程、线程、动态加载，fork、clone、pthread_create、dlopen、dlclose|补系统进程时间线、首份 maps、线程创建栈和加载回调。加载器转发沿用 VM 事件|进程启动、TID 代次、ELF Build ID、文件 offset。zygote 和线程池可预先存在|有主进程和 clone 通知，缺完整进程清单。验继承映射、重复加载、线程退出后栈缓存|
|C/C++ malloc/calloc、对齐分配、new/delete、free、realloc、brk/sbrk|补自有分配接口成功返回及释放栈。heapprofd 只作同窗口采样交叉检查。转发 operator new 不重计|分配器、地址代次、事件 ID。静态初始化可能更早|本轮无 malloc 存活账。验原址扩容、搬迁、失败保旧、零长度依实际语义、跨线程释放和地址复用|
|Unity MemoryManager、MimallocAllocator、mi_malloc/mi_realloc/mi_free、arena、TLS、线性池、批量 reset|在可修改的实际分配边界补请求、可用大小、池 ID、块代次、释放和重置。无引擎源码时用官方 Unity 分配记录核覆盖，自有封装仅覆盖经过它的请求|父池与块分层。既有池上的新块独立记，池保留不等于块存活|有 ReserveMemoryBlock 和 CommitMemory，无块生命周期。验预热池上两个栈分配，释放其一及 reset 后 PSS 可不降|
|匿名/文件 mmap、mmap64、munmap、mremap、MAP_FIXED、直接 VM 调用|复用成功系统调用和返回栈，复核实际页粒度、文件描述符当时代次、设备/inode、offset。转发不重复|地址区间、代次。重映射移动、保留旧映射和替换分别处理|已有四类事件含设权。仅末次无路径区完成核对。部分解除、同址替换和跨界合并必测。mremap 暂使相关重叠失配，不猜迁移|
|mprotect、pkey_mprotect、madvise、mlock/unlock、mseal、prctl VMA 命名等设备支持的属性操作|补有效设权、丢弃、延迟回收、锁页与重命名结果，按系统支持单列不可用。保留创建栈|VMA 代次和受影响子区间。保护、命名变化可拆分或合并|仅 mprotect 有栈。验失败不变、PROT_NONE 转可写未访问、DONTNEED/FREE 后再触页|
|open/dup/close、memfd、ashmem、ASharedMemory、ftruncate、fallocate、文件装载及写时复制|补自有文件生命周期、映射身份与共享交接，按实际变化记扩缩，普通读写不逐次采栈|文件身份、偏移、句柄代次与共享对象 ID。close 后映射仍可能存在|有路径快照，缺完整 FD 代次。验文件只映射、触页、私写、共享、关闭后保留映射|
|IL2CPP GC、GC_malloc、GC_expand_hp、GC_unix_mmap_get_mem、GC 回收、NativeArray/Dispose|补托管分配与回收快照、容器拥有者及批量释放标记。GC 扩堆复用 VM 账|对象代次、GC 周期和堆段，避免移动或重新使用地址误配|已核对 GC 扩堆入口。验对象死亡但堆未缩、跨帧 Native 容器、多副本共享|
|ART Java/Kotlin、JNI 引用、DirectByteBuffer、Bitmap、ClassLoader、JIT|补官方堆记录和 JNI 自有边界，引用增长不重复记对象。对直接缓冲区关联 Native backing|对象或句柄生命周期、GC 周期、加载器。启动类可继承|仅 Java 分类。验 JNI 引用释放与 GC 分时、直接缓冲区与底层别名|
|AssetBundle、Resources、Addressables、Instantiate、Texture2D.Apply、Mesh、Audio、FMOD、Destroy/Unload|补自有资源 ID、提交线程、异步完成和销毁时点。链接 CPU、上传中转和 GPU 多份分配|运行时实例代次与请求 ID，跨线程传递。启动预加载可能早于首场景|有 Texture、字体、FMOD 等设权栈。验同资源多引用、卸持有未释放、后台上传、销毁延迟|
|Vulkan vkAllocate/FreeMemory、Bind、Map/Unmap、稀疏绑定、导入导出、memory budget|补支持的引擎或自有渲染层分配、绑定、别名、栅栏和销毁。预算查询只作设备级上下文|设备、VkDeviceMemory 代次、offset、外部对象 ID。初始化早于首帧|缺请求和实占关联。验多资源共用一块、导入不重计、提交后销毁与 fence 完成分离|
|GLES/EGL glTexImage/Storage、BufferData、Renderbuffer、Delete、EGLImage、Surface、AHardwareBuffer、gralloc、dma-buf、驱动 ioctl|补自有创建/导入/释放、缓冲队列交接，配合官方 GPU 轨迹、memtrack 与 smaps。只观察已文档化的资源状态变化|上下文共享组、对象代次、buffer ID、外部句柄。系统合成器与驱动可外部持有|有 Graphics、kgsl 和 mtrack 汇总，缺逐资源证据。验三缓冲、重分配、跨进程共享、最后持有者释放及驱动不可见量|
|插件、游戏网络、媒体解码、相机、Binder、socket 和系统服务缓冲|从插件清单与自有源码补分配和交接，系统账外只接受明确计费。调用次数不代表字节|插件版本、会话、队列或缓存代次。组件可能独立进程|有源码线索，缺当次归属。验进程重启、服务断开、缓冲复用和共享引用|
|page fault、COW、预读、回收、换入换出、压缩、内核迁移|依赖系统快照和获准事件。无对应 API 时无调用栈，仅标观察窗口|同代区间和页范围。首次看到不等于首次访问|七份快照。验无新映射而驻留变化，同范围不同代次不得串联|
|查询 malloc_usable_size、Profiler 计数、MemoryInfo、mincore、GPU 统计等|默认仅在检查点读取，不插桩每次调用。若查询实际触发分配，按下层真实事件记录|来源、时间、单位、覆盖率与采样率|验缺测不置零、只查不新增分配、重叠指标不相加|

## 自有构建核对与下一次最小验证

构建目录为 moba/Artifacts/Jade/AndroidDev-1797791620708/Project。Assets/GameMain/Runtime/Unity/MobaMinimapWidget.cs 第 38、55、68–72、762 行可对照 Texture2D 创建、上传和销毁。Simulation/MobaNetSession.cs 第 847–851 行有连接对象清理。MobaSmokeCaptureDriver.cs 第 51–63 行仅检查按钮并调用事件，不能证明用户已可交互。建议由正式运行路径记录 lobby 模型就绪、RoomAction 可交互、完成一帧呈现和首次真实输入响应四个时点，测试驱动动作另标。

Library/Bee/Android/Prj/IL2CPP/Gradle/unityLibrary/src/main 下 AndroidManifest.xml 第 20 行是 UnityPlayerGameActivity。cpp/GameActivity/UGAApplication.cpp 第 71、79、94、373 行含 new/delete 和 savedState malloc，UGASoftKeyboard.cpp 第 70、78 行含成对分配。jniLibs 有 libmain、libunity、libil2cpp。此目录不是最终 APK 全依赖清单。Unity 6000.6.5f1 的 il2cpp/external/bdwgc/os_dep.c 第 2150、2178 行与 GC 调用点相符。未取得可改的 Unity mimalloc 实现，不能假设 libc 观测可见池内块。

下一轮仅需授权自有开发版单独构建、指定测试机上的并存安装与冷启动、官方诊断记录及 App 内生命周期标记。先核对引擎可提供的分配事件和 GPU 计数权限，再决定最小自有源码变更。若无池内事件或驱动归属接口，保留缺口，不改变设备安全设置。测量空载与启用观测两轮，记录开销和丢失，禁止跨轮拼账。

## 离线复核入口

运行 `python3 tools/memgraph/vm_coverage.py <本次 repeat 目录> <新输出目录>`，然后用 unity-profiler serve 的 --data-dir 指向新目录。仅支持本轮 4 KiB 页、原始事件及已解析 segments 的存档，按校验和复核，独立重查存活区间和两树总量，未重新展开符号或证明采集零丢失。读取窗口内冲突保守拒绝。当前样本 Memory Info 分类之和加 SwapPss 等于其总 PSS，此关系不得推广到其他系统版本。合并映射多个设权事件仍可能没有共同栈。未对相同水位做跨账重复加总。
