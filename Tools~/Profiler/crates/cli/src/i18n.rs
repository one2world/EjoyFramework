use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// Supported UI and documentation languages for the `lang` system.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
pub enum Lang {
    #[default]
    #[value(name = "zh", alias = "cn", alias = "zh-cn")]
    Zh,
    #[value(name = "en", alias = "en-us")]
    En,
}

impl Lang {
    pub fn detect_default() -> Self {
        if let Ok(v) = std::env::var("UPROF_LANG") {
            if let Some(l) = Self::parse_str(&v) {
                return l;
            }
        }
        if let Ok(v) = std::env::var("LANG").or_else(|_| std::env::var("LC_ALL")) {
            let lower = v.to_lowercase();
            if lower.starts_with("en") {
                return Self::En;
            }
            if lower.starts_with("zh") {
                return Self::Zh;
            }
        }
        Self::Zh
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "zh" | "cn" | "zh-cn" | "zh_cn" | "chs" | "chinese" | "中文" => Some(Self::Zh),
            "en" | "us" | "en-us" | "en_us" | "eng" | "english" | "英文" => Some(Self::En),
            _ => None,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Zh => Self::En,
            Self::En => Self::Zh,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Zh => "简体中文 (zh)",
            Self::En => "English (en)",
        }
    }

    pub fn pick<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CommandCategory {
    Advisor,
    Context,
    Unity112,
    ObjectMemory,
    CpuProfiler,
    Dominator,
    LowLevel,
    System,
}

impl CommandCategory {
    pub const ALL: [CommandCategory; 8] = [
        CommandCategory::Advisor,
        CommandCategory::Context,
        CommandCategory::Unity112,
        CommandCategory::ObjectMemory,
        CommandCategory::CpuProfiler,
        CommandCategory::Dominator,
        CommandCategory::LowLevel,
        CommandCategory::System,
    ];

    pub fn title(self, lang: Lang) -> &'static str {
        match self {
            CommandCategory::Advisor => lang.pick(
                "★ 智能诊断与优化向导 (Optimization Advisor — 推荐首选)",
                "★ Smart Diagnosis & Optimization Guide (Start Here)",
            ),
            CommandCategory::Context => lang.pick(
                "设备连接与上下文加载 (Device Connection & Loading)",
                "Device Connection & Snapshot Loading",
            ),
            CommandCategory::Unity112 => lang.pick(
                "Unity 1.1.12 全量内存快照 (Memory Snapshot Analysis)",
                "Unity 1.1.12 Memory Snapshot Analysis",
            ),
            CommandCategory::ObjectMemory => lang.pick(
                "Unity 对象内存采样 (ObjectMemory / Take Sample)",
                "Unity ObjectMemory Profiler (Take Sample .omem)",
            ),
            CommandCategory::CpuProfiler => lang.pick(
                "Unity CPU / 帧性能分析 (CPU Frame Profiler / PD3U)",
                "Unity CPU / Frame Profiler (PD3U .raw)",
            ),
            CommandCategory::Dominator => lang.pick(
                "支配树与引用链回溯 (Dominator & Backtracer)",
                "Dominator Tree & Backtracer",
            ),
            CommandCategory::LowLevel => lang.pick(
                "底层内存段与对象检视 (Low-Level Heap Inspection)",
                "Low-Level Heap & Object Inspection",
            ),
            CommandCategory::System => lang.pick(
                "环境、语言与辅助命令 (System & Language)",
                "System, Language & Utilities",
            ),
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct FlagSpec {
    pub name: &'static str,
    pub takes_value: Option<&'static str>,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
}

impl FlagSpec {
    pub fn desc(&self, lang: Lang) -> &'static str {
        lang.pick(self.desc_zh, self.desc_en)
    }
}

#[derive(Copy, Clone, Debug)]
pub struct SubArgSpec {
    pub token: &'static str,
    pub desc_zh: &'static str,
    pub desc_en: &'static str,
}

impl SubArgSpec {
    pub fn desc(&self, lang: Lang) -> &'static str {
        lang.pick(self.desc_zh, self.desc_en)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArgCompletionKind {
    None,
    AdviceIssueId,
    FilePathSnap,
    FilePathAny,
    ContextId,
    CommandName,
    NodeOrAddress,
    RawAddress,
    ManagedTypeName,
    IgnoreBackrefArgs,
    SubKeywords,
}

#[derive(Copy, Clone, Debug)]
pub struct CommandSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub category: CommandCategory,
    pub usage_zh: &'static str,
    pub usage_en: &'static str,
    pub summary_zh: &'static str,
    pub summary_en: &'static str,
    pub details_zh: &'static str,
    pub details_en: &'static str,
    pub subargs: &'static [SubArgSpec],
    pub flags: &'static [FlagSpec],
    pub arg_completion: ArgCompletionKind,
    pub examples: &'static [&'static str],
}

impl CommandSpec {
    pub fn usage(&self, lang: Lang) -> &'static str {
        lang.pick(self.usage_zh, self.usage_en)
    }

    pub fn summary(&self, lang: Lang) -> &'static str {
        lang.pick(self.summary_zh, self.summary_en)
    }

    pub fn details(&self, lang: Lang) -> &'static str {
        lang.pick(self.details_zh, self.details_en)
    }

    pub fn matches_name(&self, word: &str) -> bool {
        let lower = word.to_lowercase();
        self.name == lower || self.aliases.contains(&lower.as_str())
    }
}

pub fn find_command_spec(name_or_alias: &str) -> Option<&'static CommandSpec> {
    COMMAND_SPECS.iter().find(|c| c.matches_name(name_or_alias))
}

const FRAME_RANGE: FlagSpec = FlagSpec {
    name: "frames",
    takes_value: Some("N-M"),
    desc_zh: "帧范围",
    desc_en: "Frame range",
};

pub static COMMAND_SPECS: &[CommandSpec] = &[
    // --- Smart Optimization Advisor ---
    CommandSpec {
        name: "advise",
        aliases: &["doctor", "opt"],
        category: CommandCategory::Advisor,
        usage_zh: "advise [优化项编号] ['relativeto 基准ctx] ['out \"report.html\"]",
        usage_en: "advise [issue_id] ['relativeto base_ctx] ['out \"report.html\"]",
        summary_zh: "★ 自动体检内存健康分，按节省收益排序输出 Unity 具体优化方案与一键下钻",
        summary_en: "★ Audit memory health score, rank actionable Unity fixes by MB saved & drill down",
        details_zh: "一站式内存优化顾问：\n  1. 不带参数执行 `advise`：自动扫描托管壳泄漏、重复 Native 资产、开启 Read/Write 的双倍内存贴图/网格、未压缩大尺寸贴图、高占用静态缓存、Boehm GC 堆碎片及重复字符串，按 P0~P3 优先级和预计节省内存排序给出具体 Unity 修复步骤。\n  2. 传入编号执行 `advise 1`：一键自动执行该问题的底层对象检视与引用回溯命令，直达根因代码字段！\n  3. 配合 `'out \"report.html\"`：导出一份包含健康评分、优化行动卡片与可交互缩放热力树图的独立网页报告。",
        details_en: "One-stop Unity memory optimization advisor:\n  1. Run `advise` with no args to get a 0–100 Health Score, total recoverable RAM estimate, and P0–P3 ranked optimization cards with concrete Unity/C# fix instructions.\n  2. Run `advise <id>` (e.g. `advise 1`) to automatically execute deep-dive backtrace & object inspection on that exact culprit!\n  3. Pass `'out \"report.html\"` to generate a standalone executive HTML5 diagnosis dashboard.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "relativeto",
                takes_value: Some("CTX_ID"),
                desc_zh: "联合基准 Context 快照进行前后净增长回归诊断",
                desc_en: "Include net memory growth regression analysis against a baseline context",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"report.html\""),
                desc_zh: "导出图文并茂的 HTML5 内存优化体检报告",
                desc_en: "Export a self-contained HTML5 optimization diagnosis report",
            },
        ],
        arg_completion: ArgCompletionKind::AdviceIssueId,
        examples: &[
            "advise",
            "advise 1",
            "advise 'relativeto 0 'out \"diagnosis_report.html\"",
        ],
    },
    CommandSpec {
        name: "guide",
        aliases: &["workflow", "howto"],
        category: CommandCategory::Advisor,
        usage_zh: "guide [all | leaks | assets | gc | diff]",
        usage_en: "guide [all | leaks | assets | gc | diff]",
        summary_zh: "★ 交互式实战排查方法论向导：手把手教你定位泄漏、压降贴图与治理 GC 峰值",
        summary_en: "★ Step-by-step practical methodology guide for leaks, assets, GC & snapshot diffs",
        details_zh: "针对“不知道拿到快照该从何下手”的场景，提供结构化的五步内存排查SOP（总览定界 -> 抓悬空泄漏壳 -> 砍重复与双倍贴图网格 -> 查支配树静态大户与 GC 碎片 -> 双快照前后回归验证），并自动结合当前快照中的真实对象地址生成可直接运行的示范命令。",
        details_en: "Provides a structured 5-step memory investigation playbook (Macro Triage -> Leaked Shells -> Asset Import & Duplication -> Dominator & GC Heap -> A/B Snapshot Regression), dynamically tailored with real addresses from your currently loaded snapshot.",
        subargs: &[
            SubArgSpec {
                token: "all",
                desc_zh: "完整五步内存分析与优化全景向导",
                desc_en: "Complete 5-step memory analysis & optimization playbook",
            },
            SubArgSpec {
                token: "leaks",
                desc_zh: "专项指南：如何精准定位并切断 C#/Native 内存泄漏链",
                desc_en: "Playbook: Hunting & severing C#/Native memory leaks",
            },
            SubArgSpec {
                token: "assets",
                desc_zh: "专项指南：贴图/网格压缩、Read/Write 与 AssetBundle 去重",
                desc_en: "Playbook: Texture/Mesh compression, Read/Write & AB deduplication",
            },
            SubArgSpec {
                token: "gc",
                desc_zh: "专项指南：治理 Boehm GC 托管堆只涨不降与大数组峰值",
                desc_en: "Playbook: Taming Boehm GC heap growth, fragmentation & static caches",
            },
            SubArgSpec {
                token: "diff",
                desc_zh: "专项指南：利用进出场景双快照 Diff 抓净增残留对象",
                desc_en: "Playbook: Using A/B snapshot diffs across scene transitions",
            },
        ],
        flags: &[],
        arg_completion: ArgCompletionKind::SubKeywords,
        examples: &["guide", "guide leaks", "guide assets", "guide gc", "guide diff"],
    },

    // --- Context & Loading ---
    CommandSpec {
        name: "load",
        aliases: &[],
        category: CommandCategory::Context,
        usage_zh: "load \"<快照路径.snap>\" ['replace] | load 'synthetic ['b]",
        usage_en: "load \"<path.snap>\" ['replace] | load 'synthetic ['b]",
        summary_zh: "加载 Unity .snap 快照文件或内置测试快照到上下文",
        summary_en: "Load a Unity .snap file or built-in synthetic snapshot into a context",
        details_zh: "将磁盘上的 Unity 内存快照（v8~v18）解析并爬取对象图后载入新的 Context；若当前 Context 为空或指定了 'replace，则直接替换当前 Context。使用 'synthetic 可一键加载内置 v17 示例快照（配合 'b 加载对比快照 B）。",
        details_en: "Parses and crawls a Unity .snap memory snapshot (v8–v18) into a new isolated Context, or replaces the active context when empty or when 'replace is passed. Pass 'synthetic (and optionally 'b) to load built-in v17 test snapshots.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "replace",
                takes_value: None,
                desc_zh: "替换当前激活 Context 中的快照而不新建 Context",
                desc_en: "Replace snapshot in the active context instead of creating a new one",
            },
            FlagSpec {
                name: "synthetic",
                takes_value: None,
                desc_zh: "加载内置合成的 Unity 1.1.12 (v17) 示例快照",
                desc_en: "Load the built-in synthetic Unity 1.1.12 (v17) demo snapshot",
            },
            FlagSpec {
                name: "b",
                takes_value: None,
                desc_zh: "配合 'synthetic 加载波次后对比快照 B（含泄漏壳与重复纹理）",
                desc_en: "With 'synthetic, load post-wave variant B (with leaked shell & duplicate texture)",
            },
        ],
        arg_completion: ArgCompletionKind::FilePathSnap,
        examples: &[
            "load \"samples/StarArena_Baseline_A.snap\"",
            "load 'replace \"samples/StarArena_PostWave_B.snap\"",
            "load 'synthetic 'b",
        ],
    },
    CommandSpec {
        name: "discover",
        aliases: &["devices"],
        category: CommandCategory::Context,
        usage_zh: "discover",
        usage_en: "discover",
        summary_zh: "扫描局域网 Wi-Fi (225.0.0.222) 与 USB (ADB / iproxy) 在线 Unity 真机",
        summary_en: "Scan LAN Wi-Fi (225.0.0.222) and USB (ADB / iproxy) for live Unity Players",
        details_zh: "无需安装任何 C# 插件脚本，同时探测局域网 UDP 组播（225.0.0.222:54997/...）广播的 Unity Development Player 以及通过 USB 连接的 Android (`@Unity-<pkg>`) 和 iOS 设备，给出可直接执行的 `capture` 命令。",
        details_en: "Scans both LAN UDP multicast (`225.0.0.222`) and USB (`adb` `@Unity-<pkg>` abstract sockets / `idevice_id`) for running Unity Development Players, printing ready-to-run zero-script `capture` commands.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["discover"],
    },
    CommandSpec {
        name: "capture",
        aliases: &["snap"],
        category: CommandCategory::Context,
        usage_zh: "capture [<ip>:<port>] ['usb] ['android \"包名\"] ['ios] ['out \"live.snap\"] ['replace]",
        usage_en: "capture [<ip>:<port>] ['usb] ['android \"pkg\"] ['ios] ['out \"live.snap\"] ['replace]",
        summary_zh: "★ 零 C# 脚本直连 Unity 真机 (Wi-Fi / USB) 实时抓取内存快照并载入当前会话",
        summary_en: "★ Zero-script live memory snapshot capture from Unity Player (Wi-Fi / USB) into context",
        details_zh: "原生实现 Unity 6 / 2022 `GeneralConnection` (`0x67a54e8f`) 与 `MemorySnapshotProcess` 引擎底层二进制流协议，无需在 Unity 工程挂载任何 C# 脚本即可直接向 Development Build 真机请求抓取完整内存快照（支持 v8~v19）并立即载入分析上下文！",
        details_en: "Speaks Unity's native C++ `GeneralConnection` (`0x67a54e8f`) + `MemorySnapshotProcess` binary stream protocol directly in Rust — zero C# scripts required on any Unity Development Build (Unity 2021..6000.6+, v8–v19)! Automatically tunnels over Android `adb forward` (`'usb` / `'android`) or iOS `iproxy` (`'ios`), saves optional `.snap` via `'out`, and loads the captured snapshot directly into a REPL context.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "usb",
                takes_value: None,
                desc_zh: "自动发现 USB 连接的 Android/iOS Unity 真机并建立端口转发",
                desc_en: "Auto-discover USB-connected Android/iOS Unity Player and tunnel automatically",
            },
            FlagSpec {
                name: "android",
                takes_value: Some("\"com.company.game\""),
                desc_zh: "指定 Android 包名通过 ADB localabstract:Unity-<pkg> 抓取",
                desc_en: "Tunnel to specific Android package via `adb forward localabstract:Unity-<pkg>`",
            },
            FlagSpec {
                name: "ios",
                takes_value: None,
                desc_zh: "通过 usbmuxd 转发 iOS USB 真机端口抓取",
                desc_en: "Tunnel to iOS Unity Player over USB via usbmuxd",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"live.snap\""),
                desc_zh: "将抓取到的 .snap 快照同步保存到磁盘文件",
                desc_en: "Save captured .snap binary file to disk as well",
            },
            FlagSpec {
                name: "replace",
                takes_value: None,
                desc_zh: "替换当前激活 Context 中的快照",
                desc_en: "Replace snapshot in the active context",
            },
        ],
        arg_completion: ArgCompletionKind::None,
        examples: &[
            "capture 'usb 'out \"live_usb.snap\"",
            "capture 192.168.1.42:55012 'out \"live_wifi.snap\"",
            "capture 'android \"com.studio.game\"",
        ],
    },
    CommandSpec {
        name: "context",
        aliases: &["ctx", "contexts"],
        category: CommandCategory::Context,
        usage_zh: "context [上下文ID] | contexts",
        usage_en: "context [id] | contexts",
        summary_zh: "列出所有已加载的快照上下文，或切换到指定 ID 的上下文",
        summary_en: "List all loaded snapshot contexts or switch active context ID",
        details_zh: "支持同时在内存中驻留多个时间点的快照（如 Context 0 与 Context 1），不带参数时打印所有 Context 的内存指标与激活标记 `*`，带数字参数时切换当前工作 Context。",
        details_en: "Manages multiple snapshots simultaneously in isolated contexts. Without arguments, lists all loaded contexts and marks the active one with `*`; with an ID, switches the active context.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::ContextId,
        examples: &["contexts", "context 0", "ctx 1"],
    },
    CommandSpec {
        name: "unload",
        aliases: &[],
        category: CommandCategory::Context,
        usage_zh: "unload [上下文ID]",
        usage_en: "unload [id]",
        summary_zh: "卸载当前或指定 ID 的快照以释放内存",
        summary_en: "Unload the snapshot in the current or specified context",
        details_zh: "从内存中移除指定 Context（省略参数则默认卸载当前激活的 Context）。",
        details_en: "Drops the loaded snapshot in the specified context ID (defaults to the active context).",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::ContextId,
        examples: &["unload", "unload 1"],
    },
    CommandSpec {
        name: "diff",
        aliases: &[],
        category: CommandCategory::Context,
        usage_zh: "diff [基准上下文ID]",
        usage_en: "diff [base_context_id]",
        summary_zh: "对比当前快照与另一上下文快照的内存增量与类型变化",
        summary_en: "Compare active context snapshot against another loaded context",
        details_zh: "对比两个 Context 的总提交内存（Committed）、五大内存分类增量、Unity Objects 变化以及各类型 Retained Size（保留大小）增量。",
        details_en: "Computes memory deltas between a base context and the active context across OS categories, Unity Objects, and Dominator Retained Sizes.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::ContextId,
        examples: &["diff 0", "diff"],
    },

    // --- Unity 1.1.12 Analysis ---
    CommandSpec {
        name: "summary",
        aliases: &["issues"],
        category: CommandCategory::Unity112,
        usage_zh: "summary",
        usage_en: "summary",
        summary_zh: "显示 Unity 1.1.12 内存全景分类（Committed/Resident）与健康诊断",
        summary_en: "Display Unity 1.1.12 memory category breakdown & Top Issues diagnostics",
        details_zh: "对齐 Unity Memory Profiler 1.1.12 Summary 面板，输出 Native、Managed、Graphics & Drivers、Executables & Mapped、Untracked 的虚拟提交与物理驻留（Resident）内存，并自动检测 Editor 抓包、System Allocator、泄漏壳、重复资源及开启 Read/Write 的纹理/网格。",
        details_en: "Displays Unity 1.1.12 memory categories (Committed & Resident pages) and automatically diagnoses Editor captures, System Allocator usage, Leaked Managed Shells, Duplicate Assets, and CPU-readable Textures/Meshes.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["summary", "issues"],
    },
    CommandSpec {
        name: "stats",
        aliases: &[],
        category: CommandCategory::Unity112,
        usage_zh: "stats [types | unity | allocators | labels] ['limit N]",
        usage_en: "stats [types | unity | allocators | labels] ['limit N]",
        summary_zh: "按托管类型、Unity 对象、底层分配器或内存标签汇总统计表",
        summary_en: "Show aggregated tables for types, Unity objects, native allocators, or labels",
        details_zh: "提供多维度聚合报表：\n  - types: 统一对象图各类型的实例数、Shallow Size 与非重叠 Retained Size\n  - unity: 按 NativeType（并对 MonoBehaviour/ScriptableObject 细分 C# 脚本类）聚合 Native + Managed 总体积\n  - allocators: Unity v14 底层分配器 Used / Reserved / Peak 指标\n  - labels: Native Memory Labels 内存标签排行",
        details_en: "Displays aggregated statistics:\n  - types: Instance count, Shallow Size, and non-overlapping Retained Size per type\n  - unity: Unity Objects grouped by NativeType & disambiguated C# MonoBehaviour/ScriptableObject class\n  - allocators: v14 Native Allocators (Used, Reserved, Allocation count)\n  - labels: Native Memory Labels sorted by size",
        subargs: &[
            SubArgSpec {
                token: "types",
                desc_zh: "按托管/统一类型统计数量、自身大小与保留大小 (Retained)",
                desc_en: "Managed & unified types sorted by Retained Size",
            },
            SubArgSpec {
                token: "unity",
                desc_zh: "按 Unity NativeType 与 C# 脚本类分组统计",
                desc_en: "Unity Objects grouped by NativeType & C# script type",
            },
            SubArgSpec {
                token: "allocators",
                desc_zh: "查看 Unity v14 Native Allocators 分配器使用率",
                desc_en: "Unity v14 Native Allocator Used/Reserved stats",
            },
            SubArgSpec {
                token: "labels",
                desc_zh: "查看 Native Memory Labels 内存标签占用排行",
                desc_en: "Native Memory Labels ranked by byte size",
            },
        ],
        flags: &[FlagSpec {
            name: "limit",
            takes_value: Some("N"),
            desc_zh: "限制最大输出行数（默认 25）",
            desc_en: "Maximum number of rows to display (default 25)",
        }],
        arg_completion: ArgCompletionKind::SubKeywords,
        examples: &["stats types 'limit 30", "stats unity", "stats allocators", "stats labels"],
    },
    CommandSpec {
        name: "leaks",
        aliases: &["leakedshells"],
        category: CommandCategory::Unity112,
        usage_zh: "leaks",
        usage_en: "leaks",
        summary_zh: "检测 C++ 对象已销毁 (m_CachedPtr == 0) 但仍被 C# 引用滞留的泄漏壳",
        summary_en: "Detect Leaked Managed Shells (destroyed C++ UnityEngine.Objects still held in C#)",
        details_zh: "扫描所有继承自 `UnityEngine.Object` 的托管实例，找出 `m_CachedPtr == NULL`（或对应 Native 对象已不存在）却仍被静态变量/容器/事件引用的悬空壳，并计算每个泄漏壳在支配树中锁死的 **Retained Size** 与最短根引用路径。",
        details_en: "Finds `UnityEngine.Object`-derived managed wrappers whose native C++ counterpart was destroyed (`m_CachedPtr == 0`) while still reachable from GC roots, reporting each shell's Dominator Retained Size and shortest retaining reference chain.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["leaks"],
    },
    CommandSpec {
        name: "duplicates",
        aliases: &[],
        category: CommandCategory::Unity112,
        usage_zh: "duplicates",
        usage_en: "duplicates",
        summary_zh: "检测疑似重复加载的 Texture / Mesh / Audio 等 Native 资产",
        summary_en: "Detect potential duplicate NativeObjects (same type, name, and byte size)",
        details_zh: "识别类型、名称与字节大小完全一致的多份 NativeObject 实例（常见于 AssetBundle 与 Resources 重复打入或未卸载），并汇总浪费的内存字节与 InstanceID 列表。",
        details_en: "Identifies multiple NativeObjects sharing identical type, name, and byte size (>= 1 KiB), calculating wasted RAM and listing offending InstanceIDs.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["duplicates"],
    },

    // --- Dominator & Backtracer ---
    CommandSpec {
        name: "heapdom",
        aliases: &["dom"],
        category: CommandCategory::Dominator,
        usage_zh: "heapdom [目标节点/地址] ['depth N] ['limit N] ['bytype] ['relativeto ctx] ['out \"路径\"]",
        usage_en: "heapdom [target] ['depth N] ['limit N] ['bytype] ['relativeto ctx] ['out \"file\"]",
        summary_zh: "计算并展示对象图支配树 (Dominator Tree)，定位谁独占持有了大块内存",
        summary_en: "Compute & inspect the Object Graph Dominator Tree and Retained Sizes",
        details_zh: "如果从根集合到达节点 B 的所有引用路径都必须经过节点 A，则称 A 支配 B（一旦切断 A，其支配的整棵子树都可被 GC 回收）。支持树状展开、按类型汇总（'bytype）、跨快照对比（'relativeto）以及导出交互式 HTML5 Treemap（.html）或 GraphViz（.dot）。",
        details_en: "Node A dominates node B iff every path from the RootSet to B must pass through A. Displays dominated subtrees sorted by Retained Size, aggregates by type ('bytype), diffs against another context ('relativeto), or exports interactive HTML5 Treemap (.html) / GraphViz (.dot).",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "depth",
                takes_value: Some("N"),
                desc_zh: "支配树展开最大深度（默认 3）",
                desc_en: "Maximum tree expansion depth (default 3)",
            },
            FlagSpec {
                name: "limit",
                takes_value: Some("N"),
                desc_zh: "每层最多展示的子节点数量（默认 20）",
                desc_en: "Maximum sibling/row count per level (default 20)",
            },
            FlagSpec {
                name: "bytype",
                takes_value: None,
                desc_zh: "按类型聚合非重叠 Retained Size",
                desc_en: "Aggregate non-overlapping Retained Sizes by type",
            },
            FlagSpec {
                name: "relativeto",
                takes_value: Some("CTX_ID"),
                desc_zh: "与指定 Context 快照对比各类型 Retained Size 变化",
                desc_en: "Diff Retained Sizes relative to another loaded context ID",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"FILE\""),
                desc_zh: "导出为可缩放交互式网页 (.html) 或 GraphViz (.dot)",
                desc_en: "Export to interactive HTML5 treemap (.html) or GraphViz (.dot)",
            },
        ],
        arg_completion: ArgCompletionKind::NodeOrAddress,
        examples: &[
            "heapdom 'depth 4",
            "heapdom #4 'depth 3",
            "heapdom 'bytype 'limit 25",
            "heapdom 'relativeto 0 'out \"treemap.html\"",
        ],
    },
    CommandSpec {
        name: "backtrace",
        aliases: &["bt"],
        category: CommandCategory::Dominator,
        usage_zh: "backtrace <0x地址 | #节点ID | po:序号> ['lifelines] ['groupstatics] ['depth N] ['out \"bt.dot\"]",
        usage_en: "backtrace <0xAddr | #node_id | po:idx> ['lifelines] ['groupstatics] ['depth N] ['out \"bt.dot\"]",
        summary_zh: "反向追踪对象的 GC/Native 根引用路径与 Lifeline 关键支配链",
        summary_en: "Trace how an object is kept alive from roots & show lifeline dominators",
        details_zh: "分析指定对象为何没有被回收：同时输出【Lifeline 支配瓶颈链】（切断链上任一环节即可释放目标）与【最短根引用路径】，并支持导出前驱引用关系图到 `.dot` 文件。",
        details_en: "Answers why an object is still alive in memory by computing both its Lifeline Dominator chain (severing any link releases the target) and shortest Root-to-Target reference path, with optional GraphViz `.dot` export.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "lifelines",
                takes_value: None,
                desc_zh: "仅显示压缩后的关键支配瓶颈链 (Lifelines)",
                desc_en: "Show only the compressed Lifeline dominator chain",
            },
            FlagSpec {
                name: "groupstatics",
                takes_value: None,
                desc_zh: "将静态字段根节点合并归组展示",
                desc_en: "Group static type roots together in predecessor trees",
            },
            FlagSpec {
                name: "depth",
                takes_value: Some("N"),
                desc_zh: "反向前驱搜索最大深度（默认 6）",
                desc_en: "Maximum reverse predecessor traversal depth (default 6)",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"bt.dot\""),
                desc_zh: "将反向前驱引用图导出为 GraphViz .dot 文件",
                desc_en: "Export reverse reference predecessor graph to a .dot file",
            },
        ],
        arg_completion: ArgCompletionKind::NodeOrAddress,
        examples: &[
            "backtrace 0x10000500",
            "backtrace 0x10000500 'lifelines",
            "bt #9 'depth 8 'out \"leak_bt.dot\"",
        ],
    },
    CommandSpec {
        name: "ignorebackref",
        aliases: &[],
        category: CommandCategory::Dominator,
        usage_zh: "ignorebackref <类型名子串|#源节点> <字段名|#目标节点> | ignorebackref 'list | ignorebackref 'clear",
        usage_en: "ignorebackref <type_substr|#from> <field_name|#to> | ignorebackref 'list | ignorebackref 'clear",
        summary_zh: "动态忽略指定字段或节点间的引用并重算支配树，用于逐个剥离多重泄漏",
        summary_en: "Ignore specific field/node references & recompute dominators to isolate leaks",
        details_zh: "复刻 MemorySnapshotAnalyzer 的 `ignorebackref` 利器：当你在单个快照中定位到第一处引用泄漏后，可通过该命令在分析器内虚拟“置空”该字段或边，立即重算全图支配树与可达性，验证目标是否彻底不可达或暴露出第二条隐藏泄漏链。",
        details_en: "Virtually severs references matching `(type_substring, field_name)` or `(#from_node, #to_node)` and immediately recomputes reachability and the Dominator Tree, letting you verify fixes or uncover secondary retaining leaks in a single snapshot.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "list",
                takes_value: None,
                desc_zh: "列出当前生效的所有忽略引用规则",
                desc_en: "List all active ignored backref rules",
            },
            FlagSpec {
                name: "clear",
                takes_value: None,
                desc_zh: "清空所有忽略规则并恢复原始支配树",
                desc_en: "Clear all ignored backref rules and restore full dominator tree",
            },
        ],
        arg_completion: ArgCompletionKind::IgnoreBackrefArgs,
        examples: &[
            "ignorebackref \"Game.BattleManager\" \"m_LeakedEnemy\"",
            "ignorebackref #4 #9",
            "ignorebackref 'list",
            "ignorebackref 'clear",
        ],
    },

    // --- ObjectMemory (Take Sample) ---
    CommandSpec {
        name: "objcapture",
        aliases: &["ocap"],
        category: CommandCategory::ObjectMemory,
        usage_zh: "objcapture [<ip:port>] ['usb | 'ios | 'android \"<包名>\"] ['out \"sample.omem\"]",
        usage_en: "objcapture [<ip:port>] ['usb | 'ios | 'android \"<pkg>\"] ['out \"sample.omem\"]",
        summary_zh: "直接从 Unity 真机抓取轻量级 ObjectMemory (Take Sample) 对象快照",
        summary_en: "Capture a live Unity ObjectMemory (Take Sample .omem) snapshot from device",
        details_zh: "复用统一的 GeneralConnection 通道发送 `kObjectMemoryProfileSnapshot` 请求，毫秒级抓取全部已加载 UnityEngine.Object、LoadedObjectReason 驻留原因与 GC 根引用链，并自动载入当前会话分析。",
        details_en: "Uses the shared GeneralConnection transport (`kObjectMemoryProfileSnapshot`) to capture all loaded UnityEngine.Objects, LoadedObjectReason codes, and GC Root retention graphs into an `.omem` snapshot.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "usb",
                takes_value: None,
                desc_zh: "通过 USB 自动连接 Android (adb) 或 iOS (iproxy) 真机",
                desc_en: "Auto-connect via USB (Android adb or iOS iproxy)",
            },
            FlagSpec {
                name: "ios",
                takes_value: None,
                desc_zh: "通过 iproxy 连接 iOS USB 真机",
                desc_en: "Connect to iOS USB device via iproxy",
            },
            FlagSpec {
                name: "android",
                takes_value: Some("\"<package>\""),
                desc_zh: "通过 adb forward 连接指定 Android 包名",
                desc_en: "Connect to Android package via adb forward",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"sample.omem\""),
                desc_zh: "同时将原始 .omem 二进制快照保存到磁盘",
                desc_en: "Save raw .omem binary snapshot to disk",
            },
        ],
        arg_completion: ArgCompletionKind::None,
        examples: &[
            "objcapture 'ios 'out \"captures/live.omem\"",
            "objcapture 'usb",
            "objcapture 192.168.1.42:55000",
        ],
    },
    CommandSpec {
        name: "objload",
        aliases: &["oload"],
        category: CommandCategory::ObjectMemory,
        usage_zh: "objload \"<文件.omem>\" ['replace] | objload 'synthetic ['b]",
        usage_en: "objload \"<file.omem>\" ['replace] | objload 'synthetic ['b]",
        summary_zh: "加载离线 `.omem` Unity 对象内存快照或内置合成样本",
        summary_en: "Load an `.omem` Unity ObjectMemory snapshot file or synthetic sample",
        details_zh: "解析 Unity ObjectMemoryProfiler v2 或 v3 二进制快照，建立双向对象引用图（References / Referenced By）并设为当前活跃 ObjectMemory 上下文。",
        details_en: "Parses a Unity ObjectMemoryProfiler v2 or v3 binary snapshot, builds bidirectional reference graphs, and activates it for `objadvise` and `objrefs`.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "synthetic",
                takes_value: None,
                desc_zh: "加载内置合成 ObjectMemory 样本用于演示",
                desc_en: "Load built-in synthetic ObjectMemory sample",
            },
            FlagSpec {
                name: "b",
                takes_value: None,
                desc_zh: "加载战斗后增长版合成样本 (配合 'synthetic)",
                desc_en: "Load post-wave synthetic variant (with 'synthetic)",
            },
            FlagSpec {
                name: "replace",
                takes_value: None,
                desc_zh: "替换当前 ObjectMemory 槽位而非新建槽位",
                desc_en: "Replace active ObjectMemory slot instead of adding a new slot",
            },
        ],
        arg_completion: ArgCompletionKind::FilePathSnap,
        examples: &[
            "objload \"captures/live.omem\"",
            "objload 'synthetic",
            "objload 'synthetic 'b",
        ],
    },
    CommandSpec {
        name: "objadvise",
        aliases: &["omem", "objstats"],
        category: CommandCategory::ObjectMemory,
        usage_zh: "objadvise [类型过滤词] ['relativeto 基准ID] ['out \"omem_report.html\"]",
        usage_en: "objadvise [class_filter] ['relativeto base_id] ['out \"omem_report.html\"]",
        summary_zh: "★ 分析 Unity 对象内存分布、驻留原因 (MarkedDontSave 等)、重复资产与前后对比",
        summary_en: "★ Analyze Unity ObjectMemory classes, LoadedObjectReason, duplicates & diff",
        details_zh: "输出 ObjectMemory 全景体检：Unity 对象总量、托管堆 Used/Unused、Native 子系统分配、按类型与驻留原因 (SceneObject / BuiltinResources / MarkedDontSave / NativeCodeOnly) 汇总、同名同尺寸重复对象及优化建议；支持 `'relativeto` 双采样对比与 HTML5 报告导出。",
        details_en: "Prints Unity ObjectMemory health score, breakdown by class and LoadedObjectReason, duplicate Unity Objects, MarkedDontSave retention warnings, optional diff against another `.omem` slot, and HTML5 report export.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "relativeto",
                takes_value: Some("OMEM_ID"),
                desc_zh: "与另一份已加载的 ObjectMemory 采样进行增量对比",
                desc_en: "Diff against another loaded ObjectMemory slot",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"omem_report.html\""),
                desc_zh: "导出独立 HTML5 ObjectMemory 诊断报告",
                desc_en: "Export standalone HTML5 ObjectMemory diagnosis report",
            },
        ],
        arg_completion: ArgCompletionKind::None,
        examples: &[
            "objadvise",
            "objadvise Texture2D",
            "objadvise 'relativeto 0 'out \"omem_report.html\"",
        ],
    },
    CommandSpec {
        name: "objrefs",
        aliases: &["orefs"],
        category: CommandCategory::ObjectMemory,
        usage_zh: "objrefs <\"对象名\" | #索引 | id:InstanceID> ['depth 6]",
        usage_en: "objrefs <\"Name\" | #idx | id:InstanceID> ['depth 6]",
        summary_zh: "追查任意 Unity 对象的 Referenced By 根保留链与向下引用列表",
        summary_en: "Inspect 'Referenced By' GC/Scene retention chains and outgoing refs for an Object",
        details_zh: "复刻并增强 Unity Profiler 'Referenced By:' 面板：支持按对象名称子串、`#序号` 或 `id:InstanceID` 检索对象，输出从 GC Handle / 场景组件 / 材质一路引用到该对象的多跳保留链，定位资产无法卸载的根本原因。",
        details_en: "Finds a UnityEngine.Object by name, `#index`, or `id:<InstanceID>` and traces multi-hop 'Referenced By' retention paths from GC Roots / Scene components down to the target asset.",
        subargs: &[],
        flags: &[FlagSpec {
            name: "depth",
            takes_value: Some("N"),
            desc_zh: "最大向上回溯跳数 (默认 6)",
            desc_en: "Max upward retention chain hops (default 6)",
        }],
        arg_completion: ArgCompletionKind::None,
        examples: &[
            "objrefs \"SimHei\"",
            "objrefs #0 'depth 8",
            "objrefs id:10200",
        ],
    },

    // --- CPU / Frame Profiler (PD3U) ---
    CommandSpec {
        name: "cpucapture",
        aliases: &["pcap", "profcap"],
        category: CommandCategory::CpuProfiler,
        usage_zh: "cpucapture [<ip:port>] ['usb | 'ios | 'android \"<包名>\"] ['frames 120] ['deep] ['out \"cpu.raw\"]",
        usage_en: "cpucapture [<ip:port>] ['usb | 'ios | 'android \"<pkg>\"] ['frames 120] ['deep] ['out \"cpu.raw\"]",
        summary_zh: "直接从 Unity 真机实时录制 N 帧 CPU Profiler (`PD3U` `.raw`) 性能流并自动归零开销",
        summary_en: "Capture live Unity CPU Profiler (`PD3U` `.raw`) frames from device & auto-disable",
        details_zh: "通过 GeneralConnection 发送 `kProfilerEnableCaptureMessage` 启动真机采样，流式接收 `PD3U` 帧块并在达到目标帧数后自动在完整块边界停止、关闭远程 Profiler 开销并自动完成瓶颈诊断。",
        details_en: "Enables Unity's native Profiler over GeneralConnection, streams `PD3U` frame blocks until `frames` is reached on a clean block boundary, disables remote profiling overhead, and loads the session for analysis.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "usb",
                takes_value: None,
                desc_zh: "通过 USB 自动连接 Android 或 iOS 真机",
                desc_en: "Auto-connect via USB (Android adb or iOS iproxy)",
            },
            FlagSpec {
                name: "ios",
                takes_value: None,
                desc_zh: "通过 iproxy 连接 iOS USB 真机",
                desc_en: "Connect to iOS USB device via iproxy",
            },
            FlagSpec {
                name: "android",
                takes_value: Some("\"<package>\""),
                desc_zh: "通过 adb forward 连接指定 Android 包名",
                desc_en: "Connect to Android package via adb forward",
            },
            FlagSpec {
                name: "frames",
                takes_value: Some("N"),
                desc_zh: "采样目标帧数 (默认 120 帧)",
                desc_en: "Number of frames to capture (default 120)",
            },
            FlagSpec {
                name: "deep",
                takes_value: None,
                desc_zh: "开启 Deep Profiler 深度函数采样",
                desc_en: "Enable Unity Deep Profiler mode",
            },
            FlagSpec {
                name: "out",
                takes_value: Some("\"cpu.raw\""),
                desc_zh: "同时将原始 PD3U .raw 性能流保存到磁盘",
                desc_en: "Save raw PD3U .raw stream to disk",
            },
        ],
        arg_completion: ArgCompletionKind::None,
        examples: &[
            "cpucapture 'ios 'frames 120 'out \"captures/live.raw\"",
            "cpucapture 'usb 'frames 180",
            "cpucapture 192.168.1.42:55000 'deep 'frames 60",
        ],
    },
    CommandSpec {
        name: "cpuload",
        aliases: &["pload"],
        category: CommandCategory::CpuProfiler,
        usage_zh: "cpuload \"<文件.raw>\" | cpuload 'synthetic",
        usage_en: "cpuload \"<file.raw>\" | cpuload 'synthetic",
        summary_zh: "加载离线 `.raw` (`PD3U`) Unity CPU Profiler 帧流文件或内置合成样本",
        summary_en: "Load an offline `.raw` (`PD3U`) Unity CPU Profiler stream or synthetic sample",
        details_zh: "解析 Unity PD3U 性能流（符号表、线程表、纳秒级分层采样栈与 GC.Alloc 事件），供 `cpuadvise` 与 `hotspots` 分析。",
        details_en: "Parses a Unity PD3U binary stream (markers, threads, nanosecond sample hierarchies, and GC.Alloc events) for `cpuadvise` and `hotspots`.",
        subargs: &[],
        flags: &[FlagSpec {
            name: "synthetic",
            takes_value: None,
            desc_zh: "加载内置合成 CPU Profiler 帧流样本用于演示",
            desc_en: "Load built-in synthetic PD3U frame stream",
        }],
        arg_completion: ArgCompletionKind::FilePathSnap,
        examples: &["cpuload \"captures/live.raw\"", "cpuload 'synthetic"],
    },
    CommandSpec {
        name: "query",
        aliases: &["oql"],
        category: CommandCategory::Unity112,
        usage_zh: "query [limit:50]",
        usage_en: "query [limit:50]",
        summary_zh: "查询快照对象",
        summary_en: "Query snapshot objects",
        details_zh: "查询快照对象",
        details_en: "Query snapshot objects",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["query"],
    },
    CommandSpec {
        name: "waste",
        aliases: &[],
        category: CommandCategory::Unity112,
        usage_zh: "waste",
        usage_en: "waste",
        summary_zh: "检查内存浪费",
        summary_en: "Audit memory waste",
        details_zh: "检查内存浪费",
        details_en: "Audit memory waste",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["waste"],
    },
    CommandSpec {
        name: "memmap",
        aliases: &["fragmentation"],
        category: CommandCategory::Unity112,
        usage_zh: "memmap",
        usage_en: "memmap",
        summary_zh: "查看虚拟内存分布",
        summary_en: "Show virtual memory regions",
        details_zh: "查看虚拟内存分布",
        details_en: "Show virtual memory regions",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["memmap"],
    },
    CommandSpec {
        name: "mergedroots",
        aliases: &[],
        category: CommandCategory::Unity112,
        usage_zh: "mergedroots [Texture2D]",
        usage_en: "mergedroots [Texture2D]",
        summary_zh: "合并引用链",
        summary_en: "Merge retaining paths",
        details_zh: "合并引用链",
        details_en: "Merge retaining paths",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["mergedroots"],
    },
    CommandSpec {
        name: "sandwich",
        aliases: &[],
        category: CommandCategory::CpuProfiler,
        usage_zh: "sandwich [PlayerLoop] ['frames N-M]",
        usage_en: "sandwich [PlayerLoop] ['frames N-M]",
        summary_zh: "查看调用者和被调用者",
        summary_en: "Show callers and callees",
        details_zh: "查看调用者和被调用者",
        details_en: "Show callers and callees",
        subargs: &[],
        flags: &[FRAME_RANGE],
        arg_completion: ArgCompletionKind::None,
        examples: &["sandwich"],
    },
    CommandSpec {
        name: "inverted",
        aliases: &["cpudeep"],
        category: CommandCategory::CpuProfiler,
        usage_zh: "inverted ['frames N-M] ['thread NAME]",
        usage_en: "inverted ['frames N-M] ['thread NAME]",
        summary_zh: "查看倒置 CPU 调用树",
        summary_en: "Show inverted CPU call tree",
        details_zh: "查看倒置 CPU 调用树",
        details_en: "Show inverted CPU call tree",
        subargs: &[],
        flags: &[FRAME_RANGE, FlagSpec { name: "thread", takes_value: Some("NAME"), desc_zh: "线程", desc_en: "Thread" }],
        arg_completion: ArgCompletionKind::None,
        examples: &["inverted"],
    },
    CommandSpec {
        name: "cpuadvise",
        aliases: &["profile", "cpustats"],
        category: CommandCategory::CpuProfiler,
        usage_zh: "cpuadvise ['out \"cpu_report.html\"] ['limit 20]",
        usage_en: "cpuadvise ['out \"cpu_report.html\"] ['limit 20]",
        summary_zh: "★ 诊断帧率/分位数 (P50/P95/P99)、主线程 vs 渲染线程瓶颈、卡顿尖峰帧与 CPU 优化建议",
        summary_en: "★ Diagnose FPS, P50/P95/P99 frame times, CPU vs Render bottleneck, spikes & fixes",
        details_zh: "自动剥离 WaitForTargetFPS / WaitForSignal 等空闲等待时间，精准定性当前属于 VSync 限帧健康态、Main Thread CPU 逻辑受限还是 GPU/RenderThread 受限，定位最慢卡顿帧、每帧 GC.Alloc 源头及具体 C#/UGUI 优化建议。",
        details_en: "Separates idle/VSync waits from real CPU work, classifies Main-Thread vs Render/GPU bottlenecks, highlights worst hitch frames and per-frame GC.Alloc culprits, and exports an HTML5 report.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "out",
                takes_value: Some("\"cpu_report.html\""),
                desc_zh: "导出包含帧耗时柱状图与调用树的独立 HTML5 报告",
                desc_en: "Export standalone HTML5 CPU Profiler & Frame Histogram report",
            },
            FlagSpec {
                name: "limit",
                takes_value: Some("N"),
                desc_zh: "展示热点条数上限 (默认 15)",
                desc_en: "Max hotspot rows to display (default 15)",
            },
        ],
        arg_completion: ArgCompletionKind::None,
        examples: &["cpuadvise", "cpuadvise 'out \"cpu_report.html\""],
    },
    CommandSpec {
        name: "hotspots",
        aliases: &["markers"],
        category: CommandCategory::CpuProfiler,
        usage_zh: "hotspots ['total | 'tree | 'gc] ['limit 25]",
        usage_en: "hotspots ['total | 'tree | 'gc] ['limit 25]",
        summary_zh: "查看 CPU Marker 自耗时榜、总耗时榜、主线程分层调用树 (`'tree`) 或 GC.Alloc 榜 (`'gc`)",
        summary_en: "Inspect top CPU markers by Self/Total ms, Call Tree (`'tree`), or GC.Alloc (`'gc`)",
        details_zh: "默认按去除子函数后的 Self Time 排序展示最耗 CPU 的底层函数；传 `'total` 按包含子调用的总耗时排序；传 `'tree` 展示主线程层级调用路径；传 `'gc` 展示触发托管内存分配最多的调用点。",
        details_en: "Lists top markers sorted by Self ms (default), Total ms (`'total`), aggregated Main Thread Call Tree (`'tree`), or per-frame `GC.Alloc` bytes (`'gc`).",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "total",
                takes_value: None,
                desc_zh: "按包含子调用的 Total Time 排序",
                desc_en: "Sort markers by inclusive Total Time",
            },
            FlagSpec {
                name: "tree",
                takes_value: None,
                desc_zh: "输出主线程聚合分层调用树 (Call Tree)",
                desc_en: "Show aggregated Main Thread Call Tree hierarchy",
            },
            FlagSpec {
                name: "gc",
                takes_value: None,
                desc_zh: "仅展示触发 GC.Alloc 的分配热点榜",
                desc_en: "Show GC.Alloc memory allocation hotspots",
            },
            FlagSpec {
                name: "limit",
                takes_value: Some("N"),
                desc_zh: "最大显示行数 (默认 25)",
                desc_en: "Maximum rows to print (default 25)",
            },
        ],
        arg_completion: ArgCompletionKind::None,
        examples: &[
            "hotspots",
            "hotspots 'total 'limit 30",
            "hotspots 'tree",
            "hotspots 'gc",
        ],
    },

    // --- Low-Level Heap Inspection ---
    CommandSpec {
        name: "listsegs",
        aliases: &["ls"],
        category: CommandCategory::LowLevel,
        usage_zh: "listsegs",
        usage_en: "listsegs",
        summary_zh: "列出快照中的所有托管 GC 堆段、VM 元数据段、线程栈与 OS 内存段",
        summary_en: "List committed Managed GC Heap, VM, Stack, and OS memory segments",
        details_zh: "展示每个已捕获内存段的起止虚拟地址、字节容量及段类型（GarbageCollector / VirtualMachine / ManagedStack / SystemMemoryRegions）。",
        details_en: "Lists start/end virtual addresses, sizes, and types for all captured Managed GC Heap sections, VM sections, Stack sections, and v16 OS System Memory Regions.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["listsegs", "ls"],
    },
    CommandSpec {
        name: "dumpseg",
        aliases: &["ds"],
        category: CommandCategory::LowLevel,
        usage_zh: "dumpseg <地址表达式> [字节长度表达式]",
        usage_en: "dumpseg <addr_expr> [byte_len_expr]",
        summary_zh: "十六进制 + ASCII 转储指定内存段，并自动解析标注其中的对象与类型指针",
        summary_en: "Hex + ASCII memory dump with automatic ManagedObject & TypeInfo pointer annotations",
        details_zh: "读取任意托管堆或栈地址处的原始字节（支持如 `0x10000100 + 16` 的算术表达式），并在每行右侧自动标注指针字所指向的 `TypeInfo<T>` 或托管对象名称。",
        details_en: "Dumps raw bytes from any captured heap or stack address (supports arithmetic expressions like `0x10000100 + 16`), automatically annotating pointer-sized words with target `TypeInfo<T>` or ManagedObject symbols.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::RawAddress,
        examples: &["dumpseg 0x10000100 64", "ds 0x10000500 + 16 32"],
    },
    CommandSpec {
        name: "describe",
        aliases: &[],
        category: CommandCategory::LowLevel,
        usage_zh: "describe <地址表达式>",
        usage_en: "describe <addr_expr>",
        summary_zh: "识别任意内存地址归属的对象（含对象内部字段偏移）、TypeInfo 或内存段",
        summary_en: "Identify what ManagedObject, NativeObject, TypeInfo, or segment owns an address",
        details_zh: "给定任意指针或内部偏移地址，反查它是否是某个类的 `TypeInfo`、落在哪个托管对象/Native 对象内部（并给出 `+0xOffset` 偏移），以及所属的内存段范围。",
        details_en: "Resolves an arbitrary address (including interior pointers!) to its enclosing ManagedObject (`+0xOffset`), NativeObject, Managed `TypeInfo`, and memory section.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::RawAddress,
        examples: &["describe 0x10000128", "describe 0x70000A00"],
    },
    CommandSpec {
        name: "dumptype",
        aliases: &["dt"],
        category: CommandCategory::LowLevel,
        usage_zh: "dumptype [类型名过滤词] ['fields] ['recursive]",
        usage_en: "dumptype [type_pattern] ['fields] ['recursive]",
        summary_zh: "查看 C# 类型的内存大小、TypeInfo 地址、继承字段偏移与静态字段布局",
        summary_en: "Inspect C# type sizes, TypeInfo addresses, instance field offsets & static fields",
        details_zh: "按名称子串检索快照中的 `TypeDescriptions`，展示实例大小、是否为值类型/数组，以及每个实例字段和静态字段的精确字节偏移（`+0xOffset`）。",
        details_en: "Searches `TypeDescriptions` by substring and prints object size, `TypeInfo` pointer, value-type/array flags, and exact `+0xOffset` layout for inherited instance and static fields.",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "fields",
                takes_value: None,
                desc_zh: "展开显示所有实例字段与静态字段偏移",
                desc_en: "Display all instance and static field offsets",
            },
            FlagSpec {
                name: "recursive",
                takes_value: None,
                desc_zh: "递归包含基类继承字段布局",
                desc_en: "Include inherited base type fields",
            },
        ],
        arg_completion: ArgCompletionKind::ManagedTypeName,
        examples: &["dumptype \"BattleManager\"", "dt \"UnityEngine.Object\" 'fields"],
    },
    CommandSpec {
        name: "dumpobj",
        aliases: &["do"],
        category: CommandCategory::LowLevel,
        usage_zh: "dumpobj <0x地址 | #节点ID | po:后序索引>",
        usage_en: "dumpobj <0xAddr | #node_id | po:index>",
        summary_zh: "检视单个托管或 Native 对象的详细字段值、字符串内容与保留大小",
        summary_en: "Inspect all decoded field values, string preview & sizes of a specific object",
        details_zh: "按对象地址、`#node_id` 或 `po:后序编号` 解码对象的全部字段值（基本数值类型、`IntPtr`、`String` 文本预览、数组长度及子对象指针目标），并标识是否为泄漏壳。",
        details_en: "Decodes and prints every instance field of a ManagedObject (primitives, `IntPtr`, UTF-16 `String` preview, array length, and target references) or metadata of a NativeObject.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::NodeOrAddress,
        examples: &["dumpobj 0x10000500", "dumpobj #4", "do po:9"],
    },
    CommandSpec {
        name: "find",
        aliases: &[],
        category: CommandCategory::LowLevel,
        usage_zh: "find \"<搜索文本>\" ['utf16] | find <0x目标指针> 'ptr",
        usage_en: "find \"<text>\" ['utf16] | find <0xTargetPtr> 'ptr",
        summary_zh: "在所有托管堆与线程栈内存段中搜索字符串（UTF-8/UTF-16LE）或指针引用",
        summary_en: "Search all heap & stack segments for ASCII/UTF-8, UTF-16LE strings, or pointers",
        details_zh: "扫描全部托管堆和栈原始字节：默认按 UTF-8 搜索，加 `'utf16` 可直接匹配 C# 托管堆中的 `System.String` 字符内容，加 `'ptr` 可按机器字长搜索指向特定地址的所有内存位置。",
        details_en: "Scans raw heap and stack bytes for UTF-8 text (default), C# `System.String` UTF-16LE payloads (`'utf16`), or pointer-sized little-endian addresses (`'ptr`).",
        subargs: &[],
        flags: &[
            FlagSpec {
                name: "utf16",
                takes_value: None,
                desc_zh: "按 UTF-16LE 编码匹配 C# 字符串内容",
                desc_en: "Encode search string as UTF-16LE (matches C# System.String)",
            },
            FlagSpec {
                name: "ptr",
                takes_value: None,
                desc_zh: "将输入解析为地址表达式并搜索所有指向它的指针",
                desc_en: "Evaluate query as pointer address and search for raw pointer references",
            },
        ],
        arg_completion: ArgCompletionKind::RawAddress,
        examples: &[
            "find \"DragonKnight\" 'utf16",
            "find 0x10000500 'ptr",
        ],
    },

    // --- System & Language ---
    CommandSpec {
        name: "print",
        aliases: &["p"],
        category: CommandCategory::System,
        usage_zh: "print <算术/十六进制表达式>",
        usage_en: "print <hex_or_math_expr>",
        summary_zh: "计算十六进制/十进制/二进制算术表达式（支持 + - * / 与括号）",
        summary_en: "Evaluate hex/decimal/binary math expressions (+, -, *, /, parentheses)",
        details_zh: "方便计算对象头偏移、数组元素地址或字节大小，同时输出十六进制与十进制结果。",
        details_en: "Evaluates address and offset arithmetic expressions and prints both 64-bit hex and decimal values.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["print 0x10000100 + 0x28", "p (1024 * 1024) * 4"],
    },
    CommandSpec {
        name: "exportcsv",
        aliases: &[],
        category: CommandCategory::System,
        usage_zh: "exportcsv \"<输出路径.csv>\"",
        usage_en: "exportcsv \"<out.csv>\"",
        summary_zh: "导出统一类型与 Unity Objects 内存占用报表为 CSV 文件",
        summary_en: "Export Unified Graph & Unity Objects memory tables to a CSV file",
        details_zh: "将当前快照的类型数量、Shallow Size 与 Retained Size 汇总写入标准 CSV，便于用 Excel 或脚本二次透视。",
        details_en: "Writes aggregated type instance counts, shallow bytes, and retained bytes to a CSV file.",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::FilePathAny,
        examples: &["exportcsv \"report.csv\""],
    },
    CommandSpec {
        name: "lang",
        aliases: &["language"],
        category: CommandCategory::System,
        usage_zh: "lang [zh | en | toggle | status]",
        usage_en: "lang [zh | en | toggle | status]",
        summary_zh: "查看或实时切换界面与命令帮助语言（简体中文 / English）",
        summary_en: "Show or switch interactive UI & help language (Chinese / English)",
        details_zh: "实时切换交互式 REPL 的提示信息、表格标题、`help` 命令详解以及 `<Tab>` 自动补全候选说明的语言（支持 `zh`/`cn`、`en`、`toggle` 一键互切）。",
        details_en: "Dynamically switches the language used for REPL messages, table headers, `help` documentation, and `<Tab>` completion candidate descriptions between Simplified Chinese (`zh`) and English (`en`).",
        subargs: &[
            SubArgSpec {
                token: "zh",
                desc_zh: "切换为简体中文界面与中文命令解释",
                desc_en: "Switch to Simplified Chinese",
            },
            SubArgSpec {
                token: "en",
                desc_zh: "切换为英文界面与英文命令解释",
                desc_en: "Switch to English",
            },
            SubArgSpec {
                token: "toggle",
                desc_zh: "在中英文之间快速切换",
                desc_en: "Toggle between Chinese and English",
            },
            SubArgSpec {
                token: "status",
                desc_zh: "查看当前激活的语言设置",
                desc_en: "Show current active language",
            },
        ],
        flags: &[],
        arg_completion: ArgCompletionKind::SubKeywords,
        examples: &["lang", "lang zh", "lang en", "lang toggle"],
    },
    CommandSpec {
        name: "help",
        aliases: &["?"],
        category: CommandCategory::System,
        usage_zh: "help [命令名] ['bilingual]",
        usage_en: "help [command_name] ['bilingual]",
        summary_zh: "显示分类命令总览，或查看单个命令的中/英详细说明、参数与示例",
        summary_en: "Show categorized command list or detailed help/flags/examples for a command",
        details_zh: "不带参数时按模块分类展示全部命令简述；传入具体命令名（如 `help backtrace`）时展示详细原理解释、所有 `'flag` 选项说明及示例；加 `'bilingual` 可同屏对照中英文解释。",
        details_en: "Without arguments, displays all commands grouped by category. Pass a command name (e.g. `help backtrace`) for detailed explanation, `'flag` options, and examples. Pass `'bilingual` to view Chinese and English side-by-side.",
        subargs: &[],
        flags: &[FlagSpec {
            name: "bilingual",
            takes_value: None,
            desc_zh: "同屏对照输出中英文双语命令解释",
            desc_en: "Display both Chinese and English explanations side-by-side",
        }],
        arg_completion: ArgCompletionKind::CommandName,
        examples: &["help", "help heapdom", "help backtrace 'bilingual", "help 'bilingual"],
    },
    CommandSpec {
        name: "quit",
        aliases: &["exit", "q"],
        category: CommandCategory::System,
        usage_zh: "quit",
        usage_en: "quit",
        summary_zh: "退出交互式命令行",
        summary_en: "Exit the interactive REPL",
        details_zh: "安全退出当前 REPL 会话（也可按 Ctrl-D）。",
        details_en: "Cleanly exits the interactive REPL session (or press Ctrl-D).",
        subargs: &[],
        flags: &[],
        arg_completion: ArgCompletionKind::None,
        examples: &["quit", "q"],
    },
];
