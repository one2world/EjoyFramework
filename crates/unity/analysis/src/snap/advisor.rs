use crate::crawler::NodeKind;
use crate::diff::compare_snapshots;
use crate::unity_views::{format_bytes, format_signed_bytes};
use crate::AnalyzedSnapshot;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use unity_snap_format::NativeObjectMeta;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Priority {
    P3Info,
    P2Medium,
    P1High,
    P0Critical,
}

impl Priority {
    pub fn badge(self) -> &'static str {
        match self {
            Priority::P0Critical => "P0-紧急",
            Priority::P1High => "P1-高优",
            Priority::P2Medium => "P2-中等",
            Priority::P3Info => "P3-建议",
        }
    }

    pub fn badge_en(self) -> &'static str {
        match self {
            Priority::P0Critical => "P0-CRITICAL",
            Priority::P1High => "P1-HIGH",
            Priority::P2Medium => "P2-MEDIUM",
            Priority::P3Info => "P3-LOW",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OptimizationAction {
    pub id: usize,
    pub priority: Priority,
    pub category: String,
    pub title_zh: String,
    pub title_en: String,
    pub estimated_savings_bytes: u64,
    pub summary_zh: String,
    pub summary_en: String,
    pub evidence: Vec<String>,
    pub fix_steps_zh: Vec<String>,
    pub fix_steps_en: Vec<String>,
    /// Ready-to-run REPL commands to inspect the exact culprit objects/references.
    pub drilldown_commands: Vec<String>,
    /// Optional primary graph `node_id` for TUI / REPL automatic one-step drill-down.
    pub primary_node_id: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OptimizationReport {
    pub health_score: u8,
    pub grade: String,
    pub total_committed_bytes: u64,
    pub total_estimated_savings_bytes: u64,
    pub savings_ratio_percent: f64,
    pub executive_summary_zh: String,
    pub executive_summary_en: String,
    pub actions: Vec<OptimizationAction>,
}

/// Runs a comprehensive multi-rule Unity memory audit (optionally incorporating a baseline snapshot for regression detection)
/// and produces ranked, quantified, actionable optimization guidance.
pub fn analyze_optimizations(
    snap: &AnalyzedSnapshot,
    baseline: Option<&AnalyzedSnapshot>,
) -> OptimizationReport {
    let sum = snap.summary();
    let mut actions: Vec<OptimizationAction> = Vec::new();

    // -------------------------------------------------------------------------
    // Rule 1: Leaked Managed Shells (`m_CachedPtr == 0` destroyed Unity objects)
    // -------------------------------------------------------------------------
    let leaks = snap.leaked_shells();
    if !leaks.is_empty() {
        let total_leak_retained: u64 = leaks.iter().map(|l| l.retained_size).sum();
        let mut evidence = Vec::new();
        let mut cmds = Vec::new();
        let primary_node_id = Some(leaks[0].node_id);

        for l in leaks.iter().take(6) {
            evidence.push(format!(
                "Node #{} @ 0x{:X} [{}] — 锁死保留内存 (Retained): {} | 引用链: {}",
                l.node_id,
                l.address,
                l.managed_type,
                format_bytes(l.retained_size),
                l.shortest_retaining_path
            ));
            cmds.push(format!("backtrace #{} 'lifelines", l.node_id));
            cmds.push(format!("dumpobj 0x{:X}", l.address));
        }

        actions.push(OptimizationAction {
            id: 0,
            priority: Priority::P0Critical,
            category: "Managed Leak / 托管壳泄漏".to_string(),
            title_zh: format!(
                "清理 {} 个已销毁但仍被 C# 引用的 Unity 对象壳（可释放 {}）",
                leaks.len(),
                format_bytes(total_leak_retained)
            ),
            title_en: format!(
                "Sever references to {} destroyed UnityEngine.Object shell(s) (reclaims {})",
                leaks.len(),
                format_bytes(total_leak_retained)
            ),
            estimated_savings_bytes: total_leak_retained,
            summary_zh: "C++ 侧对象已被 `Object.Destroy` 或场景卸载销毁（`m_CachedPtr == NULL`），但 C# 侧的静态单例、事件委托或集合仍持有该脚本引用，导致其挂载的数组/配置/子对象整棵子树无法被 GC 回收。".to_string(),
            summary_en: "Native C++ objects were destroyed (`m_CachedPtr == 0`), yet static fields, events, or collections still hold the C# wrapper, pinning its entire managed subgraph in the GC heap.".to_string(),
            evidence,
            fix_steps_zh: vec![
                "查看下方证据中的【引用链】（如 `BattleManager --[m_LeakedEnemy]-->`），定位持有该失效对象的字段或静态集合。".to_string(),
                "在目标组件的 `OnDestroy()` 中主动注销 C# `event`/`Action` 监听，并从全局管理器 `List`/`Dictionary` 中移除自身。".to_string(),
                "可在 REPL 中执行 `ignorebackref \"类名\" \"字段名\"` 模拟置空该字段，实时验证泄漏子树是否立即解除引用。".to_string(),
            ],
            fix_steps_en: vec![
                "Check the retaining reference chain in Evidence to identify the exact static field, manager, or event holding the dead shell.".to_string(),
                "Unsubscribe C# delegates/events in `OnDestroy()` and remove destroyed components from singleton lists/dictionaries.".to_string(),
                "Test your fix virtually in REPL via `ignorebackref \"ClassName\" \"FieldName\"` to confirm the subgraph becomes unreachable.".to_string(),
            ],
            drilldown_commands: cmds,
            primary_node_id,
        });
    }

    // Track instance IDs already covered by a higher-level rule (redundant duplicate copies and
    // bundle-only unreferenced assets) so import-setting rules never double-count the same bytes!
    let mut redundant_dup_ids: rustc_hash::FxHashSet<i64> = rustc_hash::FxHashSet::default();
    let bundle_only = snap.bundle_only_assets();
    for g in &bundle_only {
        for &iid in &g.instance_ids {
            redundant_dup_ids.insert(iid);
        }
    }

    // -------------------------------------------------------------------------
    // Rule 2: Duplicate Native Assets (Texture2D / Mesh / AudioClip / Font / TMP Multi-Atlas)
    // -------------------------------------------------------------------------
    let dups = snap.potential_duplicates();
    if !dups.is_empty() {
        let wasted: u64 = dups.iter().map(|d| d.wasted_bytes).sum();
        let mut evidence = Vec::new();
        let mut has_tmp_atlas_dups = false;
        for d in &dups {
            for &id in d.instance_ids.iter().skip(1) {
                redundant_dup_ids.insert(id);
            }
            if d.native_type == "Texture2D"
                && (d.object_name == "Atlas"
                    || d.object_name.starts_with("Atlas ")
                    || d.object_name.ends_with("SDF Atlas"))
            {
                has_tmp_atlas_dups = true;
            }
        }
        for d in dups.iter().take(6) {
            let id_preview: Vec<i64> = d.instance_ids.iter().copied().take(8).collect();
            let suffix = if d.instance_ids.len() > 8 {
                format!(" ... 共 {} 个", d.instance_ids.len())
            } else {
                String::new()
            };
            evidence.push(format!(
                "{} \"{}\" 存在 {} 份相同副本（单份 {}，白白浪费 {}，InstanceIDs: {:?}{}）",
                d.native_type,
                d.object_name,
                d.count,
                format_bytes(d.each_size),
                format_bytes(d.wasted_bytes),
                id_preview,
                suffix
            ));
        }

        let prio = if wasted >= 2 * 1024 * 1024 {
            Priority::P0Critical
        } else {
            Priority::P1High
        };
        let mut fix_steps_zh = vec![
            "使用 Unity Addressables `Analyze` 工具或 AssetBundle 依赖分析器，将被多个包引用的公共贴图/字体/材质抽离到共享 Bundle（避免 `Resources` + `AssetBundle` 双重打包）。".to_string(),
            "检查代码中是否误调用了 `renderer.material` 或 `meshFilter.mesh`（应改用 `.sharedMaterial` + `MaterialPropertyBlock`）。".to_string(),
            "检查旧 AssetBundle 是否在 `LoadAsset` 后遗漏卸载，或切场景后未执行 `Resources.UnloadUnusedAssets()`。".to_string(),
        ];
        let mut fix_steps_en = vec![
            "Extract shared Textures/Fonts/Materials into a dedicated shared AssetBundle so each asset is loaded only once (avoid mixing `Resources` + `AssetBundles`).".to_string(),
            "Replace runtime `.material` / `.mesh` property accesses with `.sharedMaterial` + `MaterialPropertyBlock` to avoid implicit cloning.".to_string(),
            "Ensure unloaded scenes release unreferenced assets via `AssetBundle.Unload` or `Resources.UnloadUnusedAssets()`.".to_string(),
        ];
        if has_tmp_atlas_dups {
            fix_steps_zh.insert(
                0,
                "检测到大量同名 `Atlas` / `Atlas 1..N` 字体图集副本：检查 `TMP_FontAsset`（如中文字体 SDF `.asset`）是否在 Editor Play Mode 下开启了 `Dynamic` + `Multi Atlas Textures` 且未勾选 `Clear Dynamic Data On Build`，导致历史生成的孤儿 `Atlas` 子贴图被大量序列化进同一个 `.asset` / AssetBundle！请在 Inspector 对该 `TMP_FontAsset` 执行 `Reset` / 清理多余子贴图并勾选 `Clear Dynamic Data On Build`。".to_string(),
            );
            fix_steps_en.insert(
                0,
                "Detected repeated `Atlas` / `Atlas 1..N` font atlas textures: check `TMP_FontAsset` (`.asset`) with `Dynamic` + `Multi Atlas Textures` where orphaned sub-asset `Atlas` textures accumulated in Editor Play Mode without `Clear Dynamic Data On Build` enabled—clean orphaned sub-assets and enable `Clear Dynamic Data On Build`.".to_string(),
            );
        }

        actions.push(OptimizationAction {
            id: 0,
            priority: prio,
            category: "Asset Duplication / 重复资产".to_string(),
            title_zh: format!(
                "去重 {} 组重复驻留内存的 Native 资产（直接节省 {}）",
                dups.len(),
                format_bytes(wasted)
            ),
            title_en: format!(
                "Deduplicate {} duplicated Native asset group(s) (saves {})",
                dups.len(),
                format_bytes(wasted)
            ),
            estimated_savings_bytes: wasted,
            summary_zh: "内存中同时存在多份同名、同类型、同字节大小的资产副本。常见原因包括：`TMP_FontAsset` 动态多页图集残留孤儿子资产、`Resources` 与 `AssetBundle` 双重加载同一字体/贴图，或跨 Bundle 冗余打包。".to_string(),
            summary_en: "Multiple identical copies of the same Texture/Font/Mesh/AudioClip exist in RAM simultaneously—typically caused by orphaned `TMP_FontAsset` multi-atlas sub-assets, mixing `Resources` + `AssetBundles`, or duplicated dependencies across AssetBundles.".to_string(),
            evidence,
            fix_steps_zh,
            fix_steps_en,
            drilldown_commands: vec!["duplicates".to_string(), "stats unity".to_string()],
            primary_node_id: None,
        });
    }

    // -------------------------------------------------------------------------
    // Rule 2b: Loaded-but-unreferenced assets held ONLY by their AssetBundle
    // -------------------------------------------------------------------------
    let bundle_only_bytes: u64 = bundle_only.iter().map(|g| g.total_bytes).sum();
    if bundle_only_bytes >= 1024 * 1024 {
        let bundle_only_count: usize = bundle_only.iter().map(|g| g.asset_count).sum();
        let readable_count: usize = bundle_only.iter().map(|g| g.readable_count).sum();
        let has_atlas_pages = bundle_only.iter().any(|g| {
            g.name_histogram
                .iter()
                .any(|(t, n, _, _)| t == "Texture2D" && (n == "Atlas" || n.starts_with("Atlas ")))
        });
        let mut evidence = Vec::new();
        for g in bundle_only.iter().take(4) {
            let top: Vec<String> = g
                .name_histogram
                .iter()
                .take(5)
                .map(|(t, n, c, _)| format!("{t} \"{n}\" ×{c}"))
                .collect();
            evidence.push(format!(
                "AssetBundle \"{}\" (#{}) 独占持有 {} 个无引用资产，共 {}：{}",
                g.bundle_name,
                g.bundle_node_id,
                g.asset_count,
                format_bytes(g.total_bytes),
                top.join("、")
            ));
        }
        let mut fix_steps_zh = vec![
            "在 OQL 中打开证据里的 AssetBundle 节点，确认这些资产确实没有被任何 Material / TMP_FontAsset / Sprite / 脚本 / 场景对象引用。".to_string(),
            "检查加载代码是否对该 Bundle 调用了 `LoadAllAssets` / `LoadAssetWithSubAssets`（会把未使用的子资产也加载进内存），改为按需 `LoadAsset<T>(name)`。".to_string(),
            "若整个 Bundle 已不再需要，在合适时机调用 `AssetBundle.Unload(true)` 释放其加载的全部对象，然后重新抓 .snap 复验。".to_string(),
        ];
        let mut fix_steps_en = vec![
            "Open the AssetBundle node from the evidence in OQL and confirm no Material / TMP_FontAsset / Sprite / script / scene object references these assets.".to_string(),
            "Check whether the loader calls `LoadAllAssets` / `LoadAssetWithSubAssets` on this bundle (which also loads unused sub-assets); load specific assets on demand instead.".to_string(),
            "If the whole bundle is no longer needed, call `AssetBundle.Unload(true)` at a safe point, then capture a new .snap to verify.".to_string(),
        ];
        if has_atlas_pages {
            fix_steps_zh.insert(
                0,
                "这些是名为 `Atlas 1..N` 的字体图集页，但当前没有任何 TMP_FontAsset 引用它们：通常是 TMP 动态字体（Multi Atlas）在编辑器中反复生成后遗留在 `.asset` 里的孤儿子贴图。请对该 TMP_FontAsset 执行清理（Clear Dynamic Data / 删除多余子资产），勾选 `Clear Dynamic Data On Build` 后重新打包。".to_string(),
            );
            fix_steps_en.insert(
                0,
                "These are font atlas pages named `Atlas 1..N` that no TMP_FontAsset references: typically orphaned sub-textures left inside a TMP dynamic (Multi Atlas) font `.asset` after repeated editor generation. Clean that TMP_FontAsset (Clear Dynamic Data / remove stale sub-assets), enable `Clear Dynamic Data On Build`, and rebuild the bundle.".to_string(),
            );
        }
        actions.push(OptimizationAction {
            id: 0,
            priority: if bundle_only_bytes >= 32 * 1024 * 1024 {
                Priority::P0Critical
            } else if bundle_only_bytes >= 4 * 1024 * 1024 {
                Priority::P1High
            } else {
                Priority::P2Medium
            },
            category: "Unused Bundle Assets / Bundle 闲置资产".to_string(),
            title_zh: format!(
                "释放仅被 AssetBundle 持有、无任何引用的 {} 个已加载资产（{}）",
                bundle_only_count,
                format_bytes(bundle_only_bytes)
            ),
            title_en: format!(
                "Release {} loaded asset(s) held only by their AssetBundle with no other references ({})",
                bundle_only_count,
                format_bytes(bundle_only_bytes)
            ),
            estimated_savings_bytes: bundle_only_bytes,
            summary_zh: format!(
                "这些资产已经加载进内存，但在抓快照时刻除了所属 AssetBundle 之外没有任何对象或脚本引用它们（其中 {readable_count} 个开启了 Read/Write，CPU 侧额外保留一份副本）。它们不是同一资源的重复加载，而是被加载却未被使用。"
            ),
            summary_en: format!(
                "These assets are loaded, but at capture time nothing except their AssetBundle references them ({readable_count} have Read/Write enabled, keeping an extra CPU copy). They are not duplicate loads of one asset; they are loaded but unused."
            ),
            evidence,
            fix_steps_zh,
            fix_steps_en,
            drilldown_commands: vec!["backtrace".to_string()],
            primary_node_id: bundle_only.first().map(|g| g.bundle_node_id),
        });
    }

    // -------------------------------------------------------------------------
    // Rule 3: CPU Read/Write Enabled on Unique Textures & Meshes (Double RAM penalty!)
    // -------------------------------------------------------------------------
    let mut rw_items: Vec<(String, String, u64, usize)> = Vec::new();
    for nobj in &snap.raw.native_objects {
        if redundant_dup_ids.contains(&nobj.instance_id) {
            continue;
        }
        let (is_rw, kind_desc) = match &nobj.metadata {
            Some(NativeObjectMeta::Texture2D {
                is_readable: true,
                width,
                height,
                ..
            }) => (true, format!("Texture2D {width}x{height}")),
            Some(NativeObjectMeta::Texture {
                is_readable: true,
                width,
                height,
                ..
            }) => (true, format!("Texture {width}x{height}")),
            Some(NativeObjectMeta::Mesh {
                is_readable: true,
                vertex_count,
                ..
            }) => (true, format!("Mesh verts={vertex_count}")),
            _ => (false, String::new()),
        };
        if is_rw && nobj.size > 0 {
            rw_items.push((
                nobj.name.clone(),
                kind_desc,
                nobj.size,
                snap.graph.native_to_node[nobj.index],
            ));
        }
    }
    rw_items.sort_by(|a, b| b.2.cmp(&a.2));
    if !rw_items.is_empty() {
        // When Read/Write is enabled, ~50% of the reported Native+GPU footprint is the redundant CPU system memory copy!
        let total_rw_footprint: u64 = rw_items.iter().map(|x| x.2).sum();
        let est_cpu_savings = total_rw_footprint / 2;
        let first_nid = rw_items[0].3;
        let evidence: Vec<String> = rw_items
            .iter()
            .take(6)
            .map(|(name, desc, sz, nid)| {
                format!(
                    "Node #{nid} \"{name}\" ({desc}) — 当前占用 {}（关闭 Read/Write 约省 {} CPU 内存）",
                    format_bytes(*sz),
                    format_bytes(*sz / 2)
                )
            })
            .collect();

        actions.push(OptimizationAction {
            id: 0,
            priority: Priority::P1High,
            category: "Import Settings / 资源导入设置".to_string(),
            title_zh: format!(
                "关闭 {} 个纹理/网格资产的 Read/Write Enabled（预计立省 {} CPU 内存）",
                rw_items.len(),
                format_bytes(est_cpu_savings)
            ),
            title_en: format!(
                "Disable Read/Write Enabled on {} Texture/Mesh asset(s) (saves ~{} CPU RAM)",
                rw_items.len(),
                format_bytes(est_cpu_savings)
            ),
            estimated_savings_bytes: est_cpu_savings,
            summary_zh: "开启 `Read/Write Enabled` 后，Unity 上传纹理/网格至 GPU 显存后不会释放 CPU 侧原始缓冲，导致同一份资源在内存里常驻两份（CPU + GPU 双倍开销）。除非运行期必须调用 `GetPixels()` 或 CPU 侧射线网格碰撞，否则应一律关闭。".to_string(),
            summary_en: "Assets with `Read/Write Enabled` keep an extra full copy in CPU RAM after uploading to GPU VRAM. Disable it unless CPU-side `Texture2D.GetPixels()` or `Mesh.vertices` readback is strictly required.".to_string(),
            evidence,
            fix_steps_zh: vec![
                "在 Unity Project 窗口选中上述贴图/模型，在 Inspector 中取消勾选 `Advanced -> Read/Write Enabled` 并点击 Apply。".to_string(),
                "通过 `AssetPostprocessor.OnPreprocessTexture` / `OnPreprocessModel` 编写导入合规检查脚本，默认强制 `isReadable = false`。".to_string(),
            ],
            fix_steps_en: vec![
                "Uncheck `Read/Write Enabled` in the Texture Importer / Model Importer Inspector for each listed asset.".to_string(),
                "Enforce `importer.isReadable = false` by default via an Editor `AssetPostprocessor` rule.".to_string(),
            ],
            drilldown_commands: vec![
                format!("dumpobj #{first_nid}"),
                format!("backtrace #{first_nid}"),
            ],
            primary_node_id: Some(first_nid),
        });
    }

    // -------------------------------------------------------------------------
    // Rule 4: Uncompressed Large Textures (RGBA32 / ARGB32 / RGB24 >= 512x512)
    // -------------------------------------------------------------------------
    let mut uncomp_textures: Vec<(String, i32, i32, u64, usize)> = Vec::new();
    for nobj in &snap.raw.native_objects {
        if let Some(NativeObjectMeta::Texture2D {
            texture_format,
            width,
            height,
            ..
        }) = &nobj.metadata
        {
            // UnityEngine.TextureFormat: 3=RGB24, 4=RGBA32, 5=ARGB32, 14=BGRA32
            if matches!(*texture_format, 3 | 4 | 5 | 14) && (*width >= 512 || *height >= 512) {
                uncomp_textures.push((
                    nobj.name.clone(),
                    *width,
                    *height,
                    nobj.size,
                    snap.graph.native_to_node[nobj.index],
                ));
            }
        }
    }
    uncomp_textures.sort_by(|a, b| b.3.cmp(&a.3));
    if !uncomp_textures.is_empty() {
        let raw_total: u64 = uncomp_textures.iter().map(|t| t.3).sum();
        // ASTC 6x6 / ETC2 / BC7 typically reduces RGBA32 (32 bpp) to 3.56–8 bpp (~75% reduction!)
        let est_vram_savings = (raw_total * 3) / 4;
        let first_nid = uncomp_textures[0].4;
        let evidence: Vec<String> = uncomp_textures
            .iter()
            .take(5)
            .map(|(name, w, h, sz, nid)| {
                format!(
                    "Node #{nid} Texture2D \"{name}\" ({w}x{h}, 未压缩 RGBA32/RGB24) — 占用 {}（改用 ASTC/BC7 约省 {}）",
                    format_bytes(*sz),
                    format_bytes((*sz * 3) / 4)
                )
            })
            .collect();

        actions.push(OptimizationAction {
            id: 0,
            priority: Priority::P1High,
            category: "Texture Compression / 贴图压缩".to_string(),
            title_zh: format!(
                "将 {} 张大尺寸未压缩贴图改为硬件压缩格式 ASTC/ETC2/BC7（预计节省 {}）",
                uncomp_textures.len(),
                format_bytes(est_vram_savings)
            ),
            title_en: format!(
                "Compress {} large RGBA32/RGB24 Texture2D(s) with ASTC/ETC2/BC7 (saves ~{})",
                uncomp_textures.len(),
                format_bytes(est_vram_savings)
            ),
            estimated_savings_bytes: est_vram_savings,
            summary_zh: "大尺寸贴图使用未压缩 `RGBA32`（每像素 32 bits）不仅占用 4~8 倍显存，还会严重拖慢移动端 GPU 纹理采样带宽。切换为 `ASTC 6x6`（高质量 UI 可用 `ASTC 4x4`，PC 用 `BC7`）通常可直降 75%~85% 体积且肉眼几乎无损。".to_string(),
            summary_en: "Large uncompressed `RGBA32` textures consume 32 bits/pixel and saturate mobile memory bandwidth. Switching to `ASTC 4x4`/`6x6` (mobile) or `BC7` (PC) cuts texture memory by 75%–85%.".to_string(),
            evidence,
            fix_steps_zh: vec![
                "在贴图 Inspector 底部平台页签（Android / iOS / Standalone）勾选 Override，将 Format 设为 `ASTC 6x6`（UI 图集用 `ASTC 4x4`）。".to_string(),
                "注意：若原图尺寸不是 4 的倍数或开了非必要 Alpha，可启用图集打包（SpriteAtlas）统一对齐压缩。".to_string(),
            ],
            fix_steps_en: vec![
                "Enable platform overrides on Android/iOS/PC in Texture Importer and choose `ASTC 6x6` (`ASTC 4x4` for crisp UI, `BC7` for PC).".to_string(),
                "Pack non-multiple-of-4 UI sprites into a `SpriteAtlas` so hardware block compression applies cleanly.".to_string(),
            ],
            drilldown_commands: vec![format!("dumpobj #{first_nid}"), "stats unity".to_string()],
            primary_node_id: Some(first_nid),
        });
    }

    // -------------------------------------------------------------------------
    // Rule 5: Heavy Static Roots (`Static<T>` holding large retained subgraphs)
    // -------------------------------------------------------------------------
    let mut heavy_statics: Vec<(usize, String, u64)> = Vec::new();
    for node in &snap.graph.nodes {
        if let NodeKind::StaticType { type_index } = node.kind {
            let ret = snap.dominator.retained_sizes[node.id];
            if ret >= 16 * 1024 {
                heavy_statics.push((
                    node.id,
                    snap.raw.managed_types[type_index].name.clone(),
                    ret,
                ));
            }
        }
    }
    heavy_statics.sort_by(|a, b| b.2.cmp(&a.2));
    if !heavy_statics.is_empty() {
        let top_nid = heavy_statics[0].0;
        let total_static_ret: u64 = heavy_statics.iter().map(|x| x.2).sum();
        let evidence: Vec<String> = heavy_statics
            .iter()
            .take(5)
            .map(|(nid, tname, ret)| {
                format!(
                    "Node #{nid} Static<{tname}> 独占支配内存 (Retained): {}",
                    format_bytes(*ret)
                )
            })
            .collect();

        actions.push(OptimizationAction {
            id: 0,
            priority: Priority::P2Medium,
            category: "Static Cache / 静态常驻缓存".to_string(),
            title_zh: format!(
                "审查 {} 个高占用静态类/单例根节点（共独占锁定 {} 托管内存）",
                heavy_statics.len(),
                format_bytes(total_static_ret)
            ),
            title_en: format!(
                "Audit {} heavy static class root(s) exclusively retaining {}",
                heavy_statics.len(),
                format_bytes(total_static_ret)
            ),
            estimated_savings_bytes: total_static_ret / 3,
            summary_zh: "`static` 静态字段的生命周期与整个 App 进程等长，GC 永远不会回收它们支配的对象树。全局配置表、战斗对象池或静态单例缓存如果在切出场景后不主动清空/按需懒加载，会导致内存水位只升不降。".to_string(),
            summary_en: "`static` fields live for the entire lifetime of the AppDomain. Static caches, config tables, and singletons that are not cleared or trimmed across scene transitions permanently raise baseline memory.".to_string(),
            evidence,
            fix_steps_zh: vec![
                "执行 `heapdom #<节点ID> 'depth 3` 查看该静态类旗下具体是哪个 `byte[]`、`Dictionary` 或实例占用了大头。".to_string(),
                "对非全局必需的战斗/关卡缓存绑定场景生命周期（在 `SceneManager.sceneUnloaded` 时调用 `Clear()` 并置 `null`），大型配置表改为按需读取或二进制偏移寻址。".to_string(),
            ],
            fix_steps_en: vec![
                "Run `heapdom #<node_id> 'depth 3` to inspect which field or collection inside the static class holds the bulk of the memory.".to_string(),
                "Scope level/battle caches to scene lifetime (clear on `sceneUnloaded`) and lazy-load large config tables.".to_string(),
            ],
            drilldown_commands: vec![
                format!("heapdom #{top_nid} 'depth 4"),
                format!("dumptype \"{}\" 'fields", heavy_statics[0].1),
            ],
            primary_node_id: Some(top_nid),
        });
    }

    // -------------------------------------------------------------------------
    // Rule 6: Managed GC Heap Fragmentation & Large Buffers (`used` vs `reserved`)
    // -------------------------------------------------------------------------
    if sum.managed_heap_reserved >= 8 * 1024 * 1024 && sum.managed_heap_used > 0 {
        let free_reserved = sum
            .managed_heap_reserved
            .saturating_sub(sum.managed_heap_used);
        let util = sum.managed_heap_used as f64 / sum.managed_heap_reserved as f64;
        if util < 0.78 && free_reserved >= 4 * 1024 * 1024 {
            let mut big_arrays: Vec<String> = Vec::new();
            let mut arr_objs: Vec<_> = snap
                .graph
                .managed_objects
                .iter()
                .filter(|m| m.array_length.is_some() && m.size >= 8 * 1024)
                .collect();
            arr_objs.sort_by(|a, b| b.size.cmp(&a.size));
            for a in arr_objs.iter().take(4) {
                let nid = snap.graph.managed_to_node[a.index];
                big_arrays.push(format!(
                    "Node #{nid} @ 0x{:X} {}[len={}] — {}",
                    a.address,
                    snap.raw.managed_types[a.type_index].name,
                    a.array_length.unwrap_or(0),
                    format_bytes(a.size)
                ));
            }
            big_arrays.insert(
                0,
                format!(
                    "GC 堆已用 {} / 预留 {}（利用率 {:.1}%，空闲碎片预留 {}）",
                    format_bytes(sum.managed_heap_used),
                    format_bytes(sum.managed_heap_reserved),
                    util * 100.0,
                    format_bytes(free_reserved)
                ),
            );

            actions.push(OptimizationAction {
                id: 0,
                priority: Priority::P2Medium,
                category: "GC Fragmentation / 托管堆碎片".to_string(),
                title_zh: format!(
                    "降低 Boehm GC 托管堆碎片化与峰值扩容（当前空闲预留 {}，利用率 {:.0}%）",
                    format_bytes(free_reserved),
                    util * 100.0
                ),
                title_en: format!(
                    "Reduce Managed GC Heap fragmentation ({} free reserved, {:.0}% utilization)",
                    format_bytes(free_reserved),
                    util * 100.0
                ),
                estimated_savings_bytes: free_reserved / 2,
                summary_zh: "Unity 使用的 Boehm 非压缩式 GC **不会搬移对象整理内存**——只要某次瞬时峰值分配（如大 JSON 反序列化、网络包 `new byte[]`、`List` 翻倍扩容）撑大了 GC 预留堆，后续哪怕只有几个小对象散落在内存页里，操作系统物理页也难以归还。".to_string(),
                summary_en: "Unity's non-compacting Boehm GC never moves live objects. Transient allocation spikes (`new byte[]`, large `List<T>` resizing, string/JSON bursts) expand the reserved GC heap permanently if small surviving objects pin heap segments.".to_string(),
                evidence: big_arrays,
                fix_steps_zh: vec![
                    "对频繁申请的大块临时 `byte[]`（网络收发、文件解压、序列化），统一改用 `System.Buffers.ArrayPool<byte>.Shared` 租借复用。".to_string(),
                    "初始化已知规模的 `List<T>(capacity)` / `Dictionary<K,V>(capacity)` 时直接传入预估容量，避免 `4 -> 8 -> 16 -> ...` 连续产生废弃旧数组。".to_string(),
                    "避免在同一帧既做大块临时内存峰值分配，又同时 `new` 需要长期常驻的对象（尽量先初始化常驻数据，再做临时缓冲操作）。".to_string(),
                ],
                fix_steps_en: vec![
                    "Pool temporary `byte[]` buffers for networking, decompression, and serialization via `ArrayPool<byte>.Shared`.".to_string(),
                    "Pre-allocate `List<T>(capacity)` and `Dictionary<K,V>(capacity)` to avoid repeated doubling allocations.".to_string(),
                    "Avoid allocating long-lived objects during temporary allocation spikes so temporary heap segments can become completely empty and return to the OS.".to_string(),
                ],
                drilldown_commands: vec![
                    "stats types 'limit 20".to_string(),
                    "listsegs".to_string(),
                ],
                primary_node_id: None,
            });
        }
    }

    // -------------------------------------------------------------------------
    // Rule 6b: Sparse Reference Arrays (`List<T>` / `Dictionary` excess capacity)
    // -------------------------------------------------------------------------
    let ptr_sz = snap.raw.vm_info.pointer_size as usize;
    let arr_hdr = snap.raw.vm_info.array_header_size as usize;
    let mut sparse_arrays: Vec<(usize, u64, String, usize, usize, u64)> = Vec::new();
    for m in &snap.graph.managed_objects {
        let Some(len) = m.array_length else { continue };
        if len < 32 {
            continue;
        }
        let ty = &snap.raw.managed_types[m.type_index];
        let Some(elem_idx) = ty.base_or_element_type_index else {
            continue;
        };
        if snap
            .raw
            .managed_types
            .get(elem_idx)
            .is_none_or(|et| et.is_value_type())
        {
            continue;
        }
        if let Some((_, slice)) = snap.raw.find_heap_slice(m.address) {
            let mut null_slots = 0usize;
            for i in 0..len {
                let pos = arr_hdr + i * ptr_sz;
                if pos + ptr_sz <= slice.len() && snap.raw.read_ptr(&slice[pos..]) == Some(0) {
                    null_slots += 1;
                }
            }
            if null_slots * 2 > len {
                let wasted = (null_slots * ptr_sz) as u64;
                if wasted >= 512 {
                    sparse_arrays.push((
                        snap.graph.managed_to_node[m.index],
                        m.address,
                        ty.name.clone(),
                        len,
                        null_slots,
                        wasted,
                    ));
                }
            }
        }
    }
    sparse_arrays.sort_by(|a, b| b.5.cmp(&a.5));
    if !sparse_arrays.is_empty() {
        let total_wasted: u64 = sparse_arrays.iter().map(|x| x.5).sum();
        let top_nid = sparse_arrays[0].0;
        let evidence: Vec<String> = sparse_arrays
            .iter()
            .take(5)
            .map(|(nid, addr, tname, len, nulls, wasted)| {
                format!(
                    "Node #{nid} @ 0x{addr:X} {tname}[len={len}] — 空槽位 {nulls}/{len} ({:.0}% NULL，闲置浪费 {})",
                    (*nulls as f64 / *len as f64) * 100.0,
                    format_bytes(*wasted)
                )
            })
            .collect();
        actions.push(OptimizationAction {
            id: 0,
            priority: Priority::P2Medium,
            category: "Collection Capacity / 容器空洞容量".to_string(),
            title_zh: format!(
                "收缩 {} 个高空置率引用数组（List/Dictionary 峰值扩容残留，浪费 {}）",
                sparse_arrays.len(),
                format_bytes(total_wasted)
            ),
            title_en: format!(
                "Trim {} sparse reference array(s) (>50% null slots, wastes {})",
                sparse_arrays.len(),
                format_bytes(total_wasted)
            ),
            estimated_savings_bytes: total_wasted,
            summary_zh: "`List<T>` 或对象池在经历瞬时高峰后虽然调用了 `Clear()`，但底层 `T[]` 容量仍保持在峰值长度，超过一半槽位为 `null` 空指针。".to_string(),
            summary_en: "`List<T>` or `HashSet<T>` cleared after a peak retains its maximum backing `T[]` capacity with >50% null slots.".to_string(),
            evidence,
            fix_steps_zh: vec![
                "对峰值后长期常驻的 `List<T>` / `HashSet<T>` / `Dictionary<K,V>` 调用 `.TrimExcess()` 释放多余底层数组容量。".to_string(),
                "用 `backtrace #<节点ID>` 查明该大容量空数组归属于哪个 Manager 字段。".to_string(),
            ],
            fix_steps_en: vec![
                "Call `.TrimExcess()` on long-lived `List<T>` / `Dictionary<K,V>` instances after peak waves subside.".to_string(),
                "Run `backtrace #<node_id>` to locate the owning Manager field.".to_string(),
            ],
            drilldown_commands: vec![format!("backtrace #{top_nid} 'lifelines")],
            primary_node_id: Some(top_nid),
        });
    }

    // -------------------------------------------------------------------------
    // Rule 7: Duplicate Managed Strings (`System.String`)
    // -------------------------------------------------------------------------
    let mut str_groups: FxHashMap<&str, (usize, u64, u64)> = FxHashMap::default();
    for m in &snap.graph.managed_objects {
        if let Some(s) = m.string_preview.as_deref() {
            if !s.is_empty() {
                let entry = str_groups.entry(s).or_insert((0, m.size, m.address));
                entry.0 += 1;
            }
        }
    }
    let mut dup_strings: Vec<(&str, usize, u64, u64)> = str_groups
        .into_iter()
        .filter_map(|(s, (cnt, each, addr))| {
            if cnt > 1 {
                Some((s, cnt, each * ((cnt - 1) as u64), addr))
            } else {
                None
            }
        })
        .collect();
    dup_strings.sort_by(|a, b| b.2.cmp(&a.2));
    let dup_str_wasted: u64 = dup_strings.iter().map(|x| x.2).sum();
    if dup_str_wasted >= 512 {
        let evidence: Vec<String> = dup_strings
            .iter()
            .take(5)
            .map(|(s, cnt, wasted, addr)| {
                format!(
                    "\"{s}\" 重复驻留 {cnt} 份（浪费 {}，示例地址 0x{addr:X}）",
                    format_bytes(*wasted)
                )
            })
            .collect();
        actions.push(OptimizationAction {
            id: 0,
            priority: Priority::P3Info,
            category: "String Interning / 重复字符串".to_string(),
            title_zh: format!(
                "合并托管堆中 {} 组重复字符串实例（可省 {}）",
                dup_strings.len(),
                format_bytes(dup_str_wasted)
            ),
            title_en: format!(
                "Intern or deduplicate {} duplicated System.String group(s) (saves {})",
                dup_strings.len(),
                format_bytes(dup_str_wasted)
            ),
            estimated_savings_bytes: dup_str_wasted,
            summary_zh: "配置表反序列化、资源路径拼接或协议解析常在堆上创建大量内容完全相同但地址不同的 `System.String` 对象。".to_string(),
            summary_en: "Repeated deserialization and path concatenation allocate distinct `System.String` instances with identical text.".to_string(),
            evidence,
            fix_steps_zh: vec![
                "对高频重复的配置字段（如技能名、路径前缀、标签）在加载期建立局部 `Dictionary<string, string>` 字符串驻留池（String Pool）去重。".to_string(),
                "避免在 `Update` / UI 刷新中高频拼接字符串，改用整型 ID / `enum` 映射或缓存格式化结果。".to_string(),
            ],
            fix_steps_en: vec![
                "Deduplicate repeated config/asset-path strings during loading using a local string pool dictionary.".to_string(),
                "Replace hot-path string keys/concatenations with integer IDs or cached strings.".to_string(),
            ],
            drilldown_commands: vec![format!("find \"{}\" 'utf16", dup_strings[0].0)],
            primary_node_id: None,
        });
    }

    // -------------------------------------------------------------------------
    // Rule 8: Dual-Snapshot Regression Growth (when `baseline` is provided!)
    // -------------------------------------------------------------------------
    if let Some(base) = baseline {
        let diff = compare_snapshots(base, snap);
        if diff.delta_committed > 0 {
            let mut evidence = Vec::new();
            for c in &diff.categories {
                if c.delta_bytes != 0 {
                    evidence.push(format!(
                        "分类 [{}]: {} -> {} ({})",
                        c.category,
                        format_bytes(c.bytes_a),
                        format_bytes(c.bytes_b),
                        format_signed_bytes(c.delta_bytes)
                    ));
                }
            }
            for t in diff.managed_types.iter().take(4) {
                if t.delta_retained > 0 {
                    evidence.push(format!(
                        "类型增长 [{}]: 数量 {:+}, 保留大小 (Retained) {}",
                        t.type_name,
                        t.delta_count,
                        format_signed_bytes(t.delta_retained)
                    ));
                }
            }
            for (inst_id, tname, name, sz) in diff.new_native_objects.iter().take(4) {
                evidence.push(format!(
                    "新增未释放 Native 对象: {tname} \"{name}\" (ID:{inst_id}, {})",
                    format_bytes(*sz)
                ));
            }

            actions.push(OptimizationAction {
                id: 0,
                priority: Priority::P1High,
                category: "Snapshot Regression / 前后对比净增长".to_string(),
                title_zh: format!(
                    "相比基准快照净增长 {}（重点排查新增驻留对象与膨胀集合）",
                    format_signed_bytes(diff.delta_committed)
                ),
                title_en: format!(
                    "Net memory growth of {} compared to baseline snapshot",
                    format_signed_bytes(diff.delta_committed)
                ),
                estimated_savings_bytes: diff.delta_committed.max(0) as u64,
                summary_zh: "对比基准快照与当前快照，总提交内存发生净增长。如果是“进战斗 -> 退回主城”或“反复打开关闭同一界面”的对比快照，所有净增对象均为潜在泄漏或未卸载缓存！".to_string(),
                summary_en: "Total committed memory increased relative to the baseline snapshot. If captured across a symmetrical loop (e.g. Lobby -> Battle -> Lobby), net-new objects indicate leaks or un-evicted caches.".to_string(),
                evidence,
                fix_steps_zh: vec![
                    "重点关注上方列出的【新增未释放 Native 对象】与【Retained Δ 最大的类型】，用 `backtrace` 查清是谁持有了它们。".to_string(),
                    "在 REPL 中使用 `heapdom 'relativeto 0` 直接定位哪棵支配子树发生了膨胀。".to_string(),
                ],
                fix_steps_en: vec![
                    "Trace the newly allocated NativeObjects and top growing types listed above using `backtrace`.".to_string(),
                    "Run `heapdom 'relativeto 0` in REPL to pinpoint which dominator subtree grew.".to_string(),
                ],
                drilldown_commands: vec![
                    "diff 0".to_string(),
                    "heapdom 'relativeto 0".to_string(),
                ],
                primary_node_id: None,
            });
        }
    }

    // Sort by (Priority DESC, Estimated Savings DESC) and assign 1-based IDs
    actions.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| b.estimated_savings_bytes.cmp(&a.estimated_savings_bytes))
    });
    for (idx, act) in actions.iter_mut().enumerate() {
        act.id = idx + 1;
    }

    // De-duplicated conservative total savings (avoid double-counting baseline diff against specific asset rules)
    let intrinsic_savings: u64 = actions
        .iter()
        .filter(|a| !a.category.starts_with("Snapshot Regression"))
        .map(|a| a.estimated_savings_bytes)
        .sum();
    let total_estimated_savings_bytes = intrinsic_savings.min(sum.total_committed);
    let savings_ratio_percent = if sum.total_committed > 0 {
        (total_estimated_savings_bytes as f64 / sum.total_committed as f64) * 100.0
    } else {
        0.0
    };

    // Compute intuitive Health Score (0..=100)
    let mut penalty: u32 = 0;
    for a in &actions {
        penalty += match a.priority {
            Priority::P0Critical => 18,
            Priority::P1High => 10,
            Priority::P2Medium => 5,
            Priority::P3Info => 2,
        };
    }
    let health_score = 100u32.saturating_sub(penalty.min(85)) as u8;
    let grade = match health_score {
        90..=100 => "A (优秀 / Healthy)",
        75..=89 => "B (良好，存在可优化项 / Fair)",
        60..=74 => "C (偏高，存在明显泄漏或冗余 / Needs Attention)",
        _ => "D (高危，急需治理内存泄漏与资产冗余 / Critical)",
    }
    .to_string();

    let executive_summary_zh = if actions.is_empty() {
        format!(
            "当前快照总提交内存 {}（物理驻留 {}），未发现明显的泄漏壳、重复资产或导入配置问题，整体内存状态非常健康。",
            format_bytes(sum.total_committed),
            format_bytes(sum.total_resident)
        )
    } else {
        format!(
            "当前快照总提交内存 {}（物理驻留 {}），共诊断出 {} 项可落地的优化机会，预计可释放/节省约 {}（占总提交内存 {:.1}%）。建议优先处理前 {} 项 P0/P1 高收益问题！",
            format_bytes(sum.total_committed),
            format_bytes(sum.total_resident),
            actions.len(),
            format_bytes(total_estimated_savings_bytes),
            savings_ratio_percent,
            actions
                .iter()
                .filter(|a| a.priority >= Priority::P1High)
                .count()
                .max(1)
        )
    };

    let executive_summary_en = if actions.is_empty() {
        format!(
            "Total committed memory is {} ({} resident). No leaked shells, duplicate assets, or import misconfigurations were detected.",
            format_bytes(sum.total_committed),
            format_bytes(sum.total_resident)
        )
    } else {
        format!(
            "Total committed memory is {} ({} resident). Identified {} actionable optimization(s) with ~{} in estimated recoverable/reducible memory ({:.1}% of total). Start with P0/P1 items first.",
            format_bytes(sum.total_committed),
            format_bytes(sum.total_resident),
            actions.len(),
            format_bytes(total_estimated_savings_bytes),
            savings_ratio_percent
        )
    };

    OptimizationReport {
        health_score,
        grade,
        total_committed_bytes: sum.total_committed,
        total_estimated_savings_bytes,
        savings_ratio_percent,
        executive_summary_zh,
        executive_summary_en,
        actions,
    }
}
