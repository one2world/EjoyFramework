use crate::i18n::Lang;
use anyhow::Result;
use std::io::Write;
use unity_analysis::cpu_analysis::{DeepCpuAnalysisReport, FlameTreeNode, SandwichReport};
use unity_analysis::multi_compare::{CpuCompareReport, SceneUnloadLeakReport};
use unity_analysis::snap_deep::{
    MemoryWasteReport, MergedBacktraceReport, MergedRootPathNode, ObjectMemoryDeepReport,
    SnapQueryReport, VirtualMemoryMapReport,
};
use unity_analysis::store::{render_sparkline, HistoricalTrendReport, SessionRecord};
use unity_analysis::unity_views::{format_bytes, format_signed_bytes};

fn trunc(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

pub fn print_deep_cpu_report(
    rep: &DeepCpuAnalysisReport,
    show_inverted: bool,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    let d = &rep.distribution;
    writeln!(
        out,
        "=== Unity Profile Analyzer {} [{} | #{}..#{}] ===",
        lang.pick("深度统计报告", "Deep Statistical Report"),
        rep.source_name,
        d.frame_start_index,
        d.frame_end_index
    )?;
    writeln!(
        out,
        "  Unity: {} | Platform: {} | Frames: {} ({:.1} ms)",
        rep.unity_version.as_deref().unwrap_or("Unknown"),
        rep.platform,
        d.frame_count,
        d.total_duration_ms
    )?;
    writeln!(
        out,
        "  FPS: Avg {:.1} | 1% Low {:.1} | 0.1% Low {:.1}  ||  PerfDog Jank: {} ({:.1}/10min) | BigJank: {} | Stutter: {:.1}%",
        d.avg_fps,
        d.low_1pct_fps,
        d.low_0_1pct_fps,
        d.jank_count,
        d.jank_per_10min,
        d.big_jank_count,
        d.stutter_time_pct
    )?;
    writeln!(
        out,
        "  Box-Plot (ms): Min {:.2} ──[ Q1 {:.2} | Median {:.2} (Mean {:.2}) | Q3 {:.2} ]── Max {:.2} (#{})  [IQR {:.2}, σ {:.2}, P95 {:.2}, P99 {:.2}]",
        d.min_ms,
        d.q1_ms,
        d.median_ms,
        d.mean_ms,
        d.q3_ms,
        d.max_ms,
        d.max_frame_index,
        d.iqr_ms,
        d.std_dev_ms,
        d.p95_ms,
        d.p99_ms
    )?;

    if !d.histogram.is_empty() {
        writeln!(
            out,
            "\n[{}]",
            lang.pick("帧耗时频次直方图 (Frame Time Histogram)", "Frame Time Histogram")
        )?;
        let max_pct = d
            .histogram
            .iter()
            .map(|b| b.percentage)
            .fold(1.0f64, f64::max);
        for b in &d.histogram {
            if b.count == 0 {
                continue;
            }
            let bar_w = ((b.percentage / max_pct) * 26.0).round() as usize;
            writeln!(
                out,
                "  {:>6.2} ~ {:>6.2} ms | {:<26} {:>4} frames ({:>5.1}%)",
                b.range_start_ms,
                b.range_end_ms,
                "█".repeat(bar_w.max(1)),
                b.count,
                b.percentage
            )?;
        }
    }

    writeln!(
        out,
        "\n[{}]",
        lang.pick(
            "Marker 多帧统计表 (按 Self 耗时排序)",
            "Marker Statistical Distribution (Sorted by Self Time)"
        )
    )?;
    writeln!(
        out,
        "  {:<38} {:<12} {:>9} {:>9} {:>9} {:>9} {:>10} {:>7} {:>9}",
        "Marker",
        "Category",
        "SelfMean",
        "TotMed",
        "TotMean",
        "IQR",
        "Max(#Frm)",
        "Calls/f",
        "GC.Alloc"
    )?;
    writeln!(out, "  {}", "-".repeat(118))?;
    for m in &rep.markers_by_self {
        writeln!(
            out,
            "  {:<38} {:<12} {:>8.3}m {:>8.3}m {:>8.3}m {:>8.3}m {:>6.2}m(#{:<3}) {:>7.1} {:>9}",
            trunc(&m.marker_name, 38),
            trunc(&m.category_name, 12),
            m.self_mean_ms,
            m.median_ms,
            m.mean_ms,
            m.iqr_ms,
            m.max_ms,
            m.max_frame_index,
            m.count_mean,
            if m.gc_alloc_bytes > 0 {
                format_bytes(m.gc_alloc_bytes)
            } else {
                "-".to_string()
            }
        )?;
    }

    if show_inverted && !rep.inverted_hierarchy.is_empty() {
        writeln!(
            out,
            "\n[{}]",
            lang.pick(
                "反向调用树 (Inverted Hierarchy: 叶子自耗时热点 -> 向上溯源调用方)",
                "Inverted Hierarchy (Bottom-Up: Hot Leaf -> Callers)"
            )
        )?;
        for root in rep.inverted_hierarchy.iter().take(12) {
            print_inverted_node(root, 0, 4, out)?;
        }
    }

    if !rep.counters.is_empty() {
        writeln!(
            out,
            "\n[{}] ({}):",
            lang.pick("Profiler Counters 数值曲线摘要", "Profiler Counters"),
            rep.counters.len()
        )?;
        for c in rep.counters.iter().take(12) {
            writeln!(
                out,
                "  {:<32} [{}]  Avg: {:>10.2} | Min: {:>10.2} | Max: {:>10.2}",
                trunc(&c.name, 32),
                c.category,
                c.avg_value,
                c.min_value,
                c.max_value
            )?;
        }
    }
    Ok(())
}

fn print_inverted_node(
    node: &FlameTreeNode,
    depth: usize,
    max_depth: usize,
    out: &mut dyn Write,
) -> Result<()> {
    let prefix = if depth == 0 {
        "● ".to_string()
    } else {
        format!("{}↖ ", "  ".repeat(depth))
    };
    writeln!(
        out,
        "  {}{:<44} {:>8.3} ms/f ({:>8.2} ms total, {} calls)",
        prefix,
        trunc(&node.name, 44),
        node.avg_frame_ms,
        node.total_ms,
        node.calls
    )?;
    if depth + 1 < max_depth {
        for ch in node.children.iter().take(4) {
            print_inverted_node(ch, depth + 1, max_depth, out)?;
        }
    }
    Ok(())
}

pub fn print_sandwich_report(rep: &SandwichReport, lang: Lang, out: &mut dyn Write) -> Result<()> {
    writeln!(
        out,
        "=== 🥪 Sandwich View: `{}` ({} frames) ===",
        rep.focus_query, rep.frame_count
    )?;
    writeln!(
        out,
        "  Matched: {:?} | Avg Total: {:.3} ms/f ({:.2} ms) | Avg Self: {:.3} ms/f ({:.2} ms) | Calls: {} | GC: {}",
        rep.matched_markers,
        rep.avg_total_ms_per_frame,
        rep.total_ms,
        rep.avg_self_ms_per_frame,
        rep.self_ms,
        rep.calls,
        format_bytes(rep.gc_alloc_bytes)
    )?;

    writeln!(
        out,
        "\n[▲ {}]",
        lang.pick("上游调用方 (Callers — 谁调用了它)", "Upstream Callers")
    )?;
    if rep.callers.is_empty() {
        writeln!(out, "  (Root entry / no parent callers)")?;
    } else {
        for c in &rep.callers {
            writeln!(
                out,
                "  {:<44} {:<12} {:>8.2} ms ({:>5.1}%) | {:>6} calls",
                trunc(&c.marker_name, 44),
                trunc(&c.category_name, 12),
                c.total_ms,
                c.share_pct,
                c.calls
            )?;
        }
    }

    writeln!(
        out,
        "\n[▼ {}]",
        lang.pick("下游子调用 (Callees — 它调用了谁)", "Downstream Callees")
    )?;
    if rep.callees.is_empty() {
        writeln!(out, "  (Leaf marker / 100% self time)")?;
    } else {
        for c in &rep.callees {
            writeln!(
                out,
                "  {:<44} {:<12} {:>8.2} ms ({:>5.1}%) | Self {:>7.2} ms | {:>6} calls",
                trunc(&c.marker_name, 44),
                trunc(&c.category_name, 12),
                c.total_ms,
                c.share_pct,
                c.self_ms,
                c.calls
            )?;
        }
    }
    Ok(())
}

pub fn print_snap_query_report(
    rep: &SnapQueryReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== OQL {}: `{}` ===",
        lang.pick("内存对象查询结果", "Snapshot Object Query"),
        rep.raw_query
    )?;
    writeln!(
        out,
        "  Matched: {} objects | Sum Shallow: {} | Sum Retained (may overlap): {}",
        rep.total_matched,
        format_bytes(rep.total_shallow_bytes),
        format_bytes(rep.total_retained_bytes)
    )?;
    writeln!(
        out,
        "\n  {:<8} {:<8} {:<30} {:<28} {:>11} {:>11} {:>6}  Flags",
        "Node", "Kind", "Name", "Type", "Shallow", "Retained", "InRef"
    )?;
    writeln!(out, "  {}", "-".repeat(114))?;
    for r in &rep.rows {
        writeln!(
            out,
            "  #{:<7} {:<8} {:<30} {:<28} {:>11} {:>11} {:>6}  {}",
            r.node_id,
            r.kind,
            trunc(&r.name, 30),
            trunc(&r.type_name, 28),
            format_bytes(r.shallow_bytes),
            format_bytes(r.retained_bytes),
            r.incoming_refs,
            r.badges.join(",")
        )?;
    }
    Ok(())
}

pub fn print_memory_waste_report(
    rep: &MemoryWasteReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== Unity {} | {}: {} ===",
        lang.pick("全量内存冗余与浪费专项审计", "Memory Waste Audit"),
        lang.pick("总计可治理冗余", "Total Audited Waste"),
        format_bytes(rep.total_wasted_bytes)
    )?;
    writeln!(
        out,
        "  • Duplicate Native Assets : {}\n  • Read/Write CPU Copies   : {}\n  • Leaked Managed Shells   : {}\n  • Duplicate C# Strings    : {}\n  • Sparse List/Dict Slack  : {}\n  • Redundant Empty T[0]    : {}",
        format_bytes(rep.duplicate_assets_wasted_bytes),
        format_bytes(rep.readable_assets_wasted_bytes),
        format_bytes(rep.leaked_shells_retained_bytes),
        format_bytes(rep.duplicate_strings_wasted_bytes),
        format_bytes(rep.sparse_collections_wasted_bytes),
        format_bytes(rep.empty_arrays_wasted_bytes),
    )?;

    if !rep.duplicate_strings.is_empty() {
        writeln!(
            out,
            "\n[1. {}]",
            lang.pick("重复 System.String 字面量 Top", "Top Duplicated Managed Strings")
        )?;
        for s in rep.duplicate_strings.iter().take(12) {
            writeln!(
                out,
                "  #{:<7} x{:<5} {:>10} wasted ({} each) | {:?}",
                s.sample_node_id,
                s.copies,
                format_bytes(s.wasted_bytes),
                format_bytes(s.each_bytes),
                trunc(&s.value_preview, 48)
            )?;
        }
    }

    if !rep.sparse_collections.is_empty() {
        writeln!(
            out,
            "\n[2. {}]",
            lang.pick(
                "低填充率集合容器 (List / Dictionary / HashSet < 25% 负载)",
                "Over-Allocated Sparse Collections (<25% Load Factor)"
            )
        )?;
        for c in rep.sparse_collections.iter().take(12) {
            writeln!(
                out,
                "  #{:<7} {:<44} count={}/{} ({:>4.1}%) | {:>10} wasted",
                c.node_id,
                trunc(&c.type_name, 44),
                c.count,
                c.capacity,
                c.load_factor_pct,
                format_bytes(c.wasted_bytes)
            )?;
        }
    }

    if !rep.empty_arrays.is_empty() {
        writeln!(
            out,
            "\n[3. {}]",
            lang.pick("重复分配的零长度空数组 (可改用 Array.Empty<T>())", "Redundant Zero-Length Arrays")
        )?;
        for e in rep.empty_arrays.iter().take(10) {
            writeln!(
                out,
                "  #{:<7} {:<44} x{:<6} | {:>10} wasted",
                e.sample_node_id,
                trunc(&e.array_type, 44),
                e.copies,
                format_bytes(e.wasted_bytes)
            )?;
        }
    }
    Ok(())
}

pub fn print_virtual_memory_map(
    rep: &VirtualMemoryMapReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== {} ===",
        lang.pick("虚拟地址空间与内存碎片化分析 (Virtual Memory Map)", "Virtual Memory Map & Fragmentation")
    )?;
    writeln!(
        out,
        "  Reserved: {} | Used: {} | Resident: {} | Unused/Fragmented: {} ({:.1}%)",
        format_bytes(rep.total_reserved_bytes),
        format_bytes(rep.total_used_bytes),
        format_bytes(rep.total_resident_bytes),
        format_bytes(rep.total_unused_reserved_bytes),
        rep.overall_fragmentation_pct
    )?;
    writeln!(
        out,
        "  Managed GC Heap: {} sections | Live Objects {} / Reserved {} (Frag {:.1}%)",
        rep.managed_heap_sections_count,
        format_bytes(rep.managed_heap_live_objects_bytes),
        format_bytes(rep.managed_heap_reserved_bytes),
        rep.managed_heap_fragmentation_pct
    )?;

    if !rep.allocators.is_empty() {
        writeln!(out, "\n[Native Allocators]")?;
        for a in rep.allocators.iter().take(15) {
            writeln!(
                out,
                "  {:<32} Used {:>11} / Reserved {:>11} | Free {:>11} ({:>5.1}% frag, {} allocs)",
                trunc(&a.name, 32),
                format_bytes(a.used_bytes),
                format_bytes(a.reserved_bytes),
                format_bytes(a.free_unused_bytes),
                a.fragmentation_pct,
                a.allocation_count
            )?;
        }
    }

    writeln!(out, "\n[Top Virtual Memory Segments ({} total)]", rep.blocks.len())?;
    let mut top_blocks = rep.blocks.clone();
    top_blocks.sort_by(|a, b| b.reserved_bytes.cmp(&a.reserved_bytes));
    for b in top_blocks.iter().take(15) {
        writeln!(
            out,
            "  0x{:012X}..0x{:012X} [{:<10}] {:<28} Resv {:>10} | Resid {:>10} | Frag {:>5.1}%",
            b.start_address,
            b.end_address,
            b.category,
            trunc(&b.name, 28),
            format_bytes(b.reserved_bytes),
            format_bytes(b.resident_bytes),
            b.fragmentation_pct
        )?;
    }
    Ok(())
}

pub fn print_merged_backtraces(
    rep: &MergedBacktraceReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== {} (`{}`) ===",
        lang.pick(
            "多实例合并最短根路径 (Merged Shortest Paths to Roots)",
            "Merged Shortest Paths to Roots"
        ),
        rep.target_filter
    )?;
    writeln!(
        out,
        "  Matched: {} instances ({}) | Reachable from Roots: {}",
        rep.matched_targets,
        format_bytes(rep.total_target_shallow_bytes),
        rep.reachable_targets
    )?;
    fn walk(n: &MergedRootPathNode, depth: usize, out: &mut dyn Write) -> Result<()> {
        let indent = "  ".repeat(depth);
        let edge = if n.via_edge.is_empty() || n.via_edge == "<root>" {
            String::new()
        } else {
            format!(" via [{}]", n.via_edge)
        };
        writeln!(
            out,
            "  {indent}└─ [{} objs | {}] #{:<6} {}{edge}",
            n.target_instance_count,
            format_bytes(n.target_shallow_bytes),
            n.node_id,
            trunc(&n.display, 54)
        )?;
        for ch in n.children.iter().take(6) {
            walk(ch, depth + 1, out)?;
        }
        Ok(())
    }
    for r in rep.roots.iter().take(12) {
        walk(r, 0, out)?;
    }
    Ok(())
}

pub fn print_omem_deep_extras(
    deep: &ObjectMemoryDeepReport,
    show_tree: bool,
    show_orphans: bool,
    show_bundles: bool,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    if show_tree {
        writeln!(
            out,
            "\n[{}]",
            lang.pick("Unity Detailed 五大官方根分类树", "Unity Detailed 5 Canonical Roots")
        )?;
        for r in &deep.canonical_roots {
            writeln!(
                out,
                "  ■ {:<20} {:>12} ({:>5} items) — {}",
                r.root_name,
                format_bytes(r.total_bytes),
                r.count,
                r.description_zh
            )?;
            for c in r.classes.iter().take(6) {
                writeln!(
                    out,
                    "      ▸ {:<24} {:>11} ({} objs)",
                    trunc(&c.class_name, 24),
                    format_bytes(c.total_bytes),
                    c.count
                )?;
            }
        }
    }
    if show_orphans {
        writeln!(
            out,
            "\n[{} — {} objs, {}]",
            lang.pick(
                "入度为 0 的可卸载孤儿资产 (Resources.UnloadUnusedAssets)",
                "In-Degree 0 Reclaimable Orphan Assets"
            ),
            deep.orphan_native_assets_count,
            format_bytes(deep.orphan_native_assets_bytes)
        )?;
        for o in deep.orphan_native_assets.iter().take(20) {
            writeln!(
                out,
                "  #{:<6} {:<18} {:<36} {:>11}",
                o.index,
                trunc(&o.class_name, 18),
                trunc(&o.name, 36),
                format_bytes(o.bytes)
            )?;
        }
    }
    if show_bundles {
        writeln!(
            out,
            "\n[SerializedFile / AssetBundle CAB Headers — {} files, {}]",
            deep.serialized_files_count,
            format_bytes(deep.serialized_files_bytes)
        )?;
        for s in deep.serialized_files.iter().take(25) {
            writeln!(
                out,
                "  #{:<6} {:<56} {:>11} (out_refs={})",
                s.entry_index,
                trunc(&s.bundle_name, 56),
                format_bytes(s.header_bytes),
                s.outgoing_refs_count
            )?;
        }
    }
    Ok(())
}

pub fn print_cpu_compare_report(
    rep: &CpuCompareReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== ⚡ Unity Profile Analyzer Compare ===\n  Left (A) : {}\n  Right (B): {}",
        rep.left_label, rep.right_label
    )?;
    writeln!(
        out,
        "  Median: {:.2} -> {:.2} ms ({:+.2} ms) | P95: {:.2} -> {:.2} ms ({:+.2} ms) | FPS: {:.1} -> {:.1} ({:+.1}) | GC/f Δ: {}",
        rep.left_distribution.median_ms,
        rep.right_distribution.median_ms,
        rep.delta_median_ms,
        rep.left_distribution.p95_ms,
        rep.right_distribution.p95_ms,
        rep.delta_p95_ms,
        rep.left_distribution.avg_fps,
        rep.right_distribution.avg_fps,
        rep.delta_fps,
        format_signed_bytes(rep.delta_gc_per_frame_bytes)
    )?;

    let max_diff = rep
        .marker_diffs
        .iter()
        .map(|m| m.diff_mean_ms.abs())
        .fold(0.01f64, f64::max);

    writeln!(
        out,
        "\n[{}]",
        lang.pick(
            "Marker 耗时差异排行 (◄ 优化缩短 | 恶化增长 ►)",
            "Marker Comparison (◄ Faster | Slower ►)"
        )
    )?;
    writeln!(
        out,
        "  {:<36} {:<9} {:>8} {:>8} {:>9} {:>9}  {}",
        "Marker", "Status", "Left(m)", "Right(m)", "Mean Δ", "Self Δ", "Impact"
    )?;
    writeln!(out, "  {}", "-".repeat(106))?;
    for m in rep.marker_diffs.iter().take(25) {
        let len = ((m.diff_mean_ms.abs() / max_diff) * 10.0).round() as usize;
        let bar = if m.diff_mean_ms > 0.005 {
            format!("{:>10}│{:<10}", "", format!("{}►", "━".repeat(len)))
        } else if m.diff_mean_ms < -0.005 {
            format!("{:>10}│{:<10}", format!("◄{}", "━".repeat(len)), "")
        } else {
            "          │          ".to_string()
        };
        writeln!(
            out,
            "  {:<36} {:<9} {:>8.3} {:>8.3} {:>+8.3}m {:>+8.3}m  {}",
            trunc(&m.marker_name, 36),
            m.status,
            m.left_mean_ms,
            m.right_mean_ms,
            m.diff_mean_ms,
            m.diff_self_mean_ms,
            bar
        )?;
    }
    Ok(())
}

pub fn print_scene_leak_report(
    rep: &SceneUnloadLeakReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== 🧪 A -> B -> A' {} ({}) ===",
        lang.pick("三点式切场景残留泄漏报告", "3-Point Scene Unload Leak Report"),
        rep.format_kind.to_uppercase()
    )?;
    writeln!(
        out,
        "  1. Enter  (A) : {} ({})\n  2. Peak   (B) : {} ({})\n  3. Return (A'): {} ({})  [Net A'-A: {}]",
        rep.enter_a_name,
        format_bytes(rep.bytes_enter_a),
        rep.peak_b_name,
        format_bytes(rep.bytes_peak_b),
        rep.return_a_prime_name,
        format_bytes(rep.bytes_return_a_prime),
        format_signed_bytes(rep.net_unreclaimed_bytes)
    )?;
    writeln!(
        out,
        "  ★ (B \\ A) ∩ (A' \\ A) {}: {} objects ({})",
        lang.pick("确认切场景未释放实例", "Confirmed Persistent Leaked Instances"),
        rep.persistent_leaked_objects_count,
        format_bytes(rep.persistent_leaked_objects_bytes)
    )?;

    if !rep.leaked_objects.is_empty() {
        writeln!(out, "\n[Persistent Leaked Objects & Root Retention Paths in A']")?;
        for o in rep.leaked_objects.iter().take(20) {
            writeln!(
                out,
                "  {:<18} {:<18} {:<26} {:>10} | {}",
                o.identifier,
                trunc(&o.class_name, 18),
                trunc(&o.name, 26),
                format_bytes(o.bytes),
                trunc(&o.retention_path, 65)
            )?;
        }
    }

    if !rep.residual_type_groups.is_empty() {
        writeln!(out, "\n[Residual Type Watermarks (B > A && A' > A)]")?;
        for g in rep.residual_type_groups.iter().take(15) {
            writeln!(
                out,
                "  {:<34} Count: {} -> {} -> {} (+{}) | Residual: +{}",
                trunc(&g.class_name, 34),
                g.count_enter_a,
                g.count_peak_b,
                g.count_return_a_prime,
                g.leaked_residual_count,
                format_bytes(g.leaked_residual_bytes)
            )?;
        }
    }
    Ok(())
}

pub fn print_sessions_table(
    sessions: &[SessionRecord],
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== {} ({}) ===",
        lang.pick("本地/服务端归档会话库", "Indexed Performance Sessions"),
        sessions.len()
    )?;
    for s in sessions {
        let pin = if s.pinned_baseline { " ★BASELINE" } else { "" };
        let arts: Vec<String> = s
            .artifacts
            .iter()
            .map(|a| {
                format!(
                    "{}:{}({}{})",
                    a.format,
                    a.original_filename,
                    format_bytes(a.raw_size_bytes),
                    if a.blob_path.is_none() { ",pruned" } else { "" }
                )
            })
            .collect();
        writeln!(
            out,
            "  {} | {} v{} ({}) | Scene: {}{pin}\n    Artifacts: {}",
            s.session_id,
            s.project,
            s.app_version,
            s.platform,
            s.scene,
            arts.join(" , ")
        )?;
    }
    Ok(())
}

pub fn print_trends_report(
    rep: &HistoricalTrendReport,
    lang: Lang,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "=== 📈 {} ({} chronological sessions) ===",
        lang.pick("跨版本历史性能趋势与退化归因", "Historical Performance Trends & Blame"),
        rep.points.len()
    )?;
    let mem_vals: Vec<f64> = rep
        .points
        .iter()
        .filter_map(|p| p.committed_or_tracked_bytes.map(|b| b as f64 / 1048576.0))
        .collect();
    let fps_vals: Vec<f64> = rep.points.iter().filter_map(|p| p.avg_fps).collect();
    let p95_vals: Vec<f64> = rep.points.iter().filter_map(|p| p.p95_frame_ms).collect();

    if !mem_vals.is_empty() {
        writeln!(
            out,
            "  Memory Trend : {}  ({:.1} MiB -> {:.1} MiB)",
            render_sparkline(&mem_vals),
            mem_vals.first().unwrap_or(&0.0),
            mem_vals.last().unwrap_or(&0.0)
        )?;
    }
    if !fps_vals.is_empty() {
        writeln!(
            out,
            "  Avg FPS Trend: {}  ({:.1} FPS -> {:.1} FPS)",
            render_sparkline(&fps_vals),
            fps_vals.first().unwrap_or(&0.0),
            fps_vals.last().unwrap_or(&0.0)
        )?;
    }
    if !p95_vals.is_empty() {
        writeln!(
            out,
            "  CPU P95 Trend: {}  ({:.2} ms -> {:.2} ms)",
            render_sparkline(&p95_vals),
            p95_vals.first().unwrap_or(&0.0),
            p95_vals.last().unwrap_or(&0.0)
        )?;
    }

    writeln!(out, "\n  {:<26} {:>12} {:>12} {:>16}  Blame / Status", "Session", "Committed", "Resident", "FPS / P95")?;
    writeln!(out, "  {}", "-".repeat(96))?;
    for p in &rep.points {
        let mem_s = p
            .committed_or_tracked_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "-".to_string());
        let res_s = p
            .resident_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "-".to_string());
        let cpu_s = match (p.avg_fps, p.p95_frame_ms) {
            (Some(f), Some(p95)) => format!("{f:.1} / {p95:.1}ms"),
            _ => "-".to_string(),
        };
        let blame = if p.regressions.is_empty() {
            "OK".to_string()
        } else {
            p.regressions
                .iter()
                .map(|r| format!("[{}: {} -> {}]", r.domain, r.summary, r.top_contributors.join(", ")))
                .collect::<Vec<_>>()
                .join(" ")
        };
        writeln!(
            out,
            "  {:<26} {:>12} {:>12} {:>16}  {}",
            trunc(&p.label, 26),
            mem_s,
            res_s,
            cpu_s,
            blame
        )?;
    }
    Ok(())
}
