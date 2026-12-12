use crate::backtrace::{BacktraceReport, PredecessorTreeNode};
use crate::unity_views::format_bytes;
use crate::AnalyzedSnapshot;
use serde::Serialize;
use std::fmt::Write as _;

#[derive(Serialize)]
pub struct TreemapNode {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<usize>,
    pub name: String,
    pub type_name: String,
    pub shallow_bytes: u64,
    pub retained_bytes: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<TreemapNode>,
}

/// Exports the Dominator Tree starting from `root_node_id` into GraphViz `.dot` format.
pub fn export_dominator_dot(
    snap: &AnalyzedSnapshot,
    root_node_id: usize,
    max_depth: usize,
    min_retained_bytes: u64,
) -> String {
    let mut dot = String::from(
        "digraph DominatorTree {\n  rankdir=TB;\n  node [shape=box, style=\"rounded,filled\", fillcolor=\"#f8fafc\", fontname=\"Helvetica\"];\n  edge [color=\"#64748b\"];\n",
    );

    fn emit_dom(
        snap: &AnalyzedSnapshot,
        nid: usize,
        depth: usize,
        max_depth: usize,
        min_bytes: u64,
        out: &mut String,
    ) {
        let retained = snap.dominator.retained_sizes[nid];
        let shallow = snap.graph.nodes[nid].shallow_size;
        let label = escape_dot(&snap.graph.node_display_name(nid, &snap.raw));
        let fill = if matches!(
            snap.graph.nodes[nid].kind,
            crate::crawler::NodeKind::ManagedObject { managed_index }
                if snap.graph.managed_objects[managed_index].is_leaked_shell
        ) {
            "#fee2e2"
        } else if nid == snap.graph.virtual_root_id {
            "#dbeafe"
        } else {
            "#f8fafc"
        };

        let _ = writeln!(
            out,
            "  n{nid} [label=\"{label}\\nRetained: {} | Shallow: {}\", fillcolor=\"{fill}\"];",
            format_bytes(retained),
            format_bytes(shallow)
        );

        if depth >= max_depth {
            return;
        }
        for &child in snap.dominator.children[nid].iter().take(25) {
            if snap.dominator.retained_sizes[child] < min_bytes {
                continue;
            }
            let _ = writeln!(out, "  n{nid} -> n{child};");
            emit_dom(snap, child, depth + 1, max_depth, min_bytes, out);
        }
    }

    if root_node_id < snap.graph.nodes.len() {
        emit_dom(snap, root_node_id, 0, max_depth, min_retained_bytes, &mut dot);
    }
    dot.push_str("}\n");
    dot
}

/// Exports a `BacktraceReport` predecessor reference graph into GraphViz `.dot` format.
pub fn export_backtrace_dot(report: &BacktraceReport) -> String {
    let mut dot = String::from(
        "digraph Backtrace {\n  rankdir=LR;\n  node [shape=box, style=\"rounded,filled\", fillcolor=\"#f8fafc\", fontname=\"Helvetica\"];\n  edge [fontname=\"Helvetica\", fontsize=10];\n",
    );
    let mut seen_edges = std::collections::HashSet::new();

    fn walk_pred(
        cur: &PredecessorTreeNode,
        out: &mut String,
        seen_edges: &mut std::collections::HashSet<(usize, usize, String)>,
    ) {
        let color = if cur.is_root {
            "#dcfce7"
        } else if cur.via_edge == "<target>" {
            "#fef3c7"
        } else {
            "#f8fafc"
        };
        let _ = writeln!(
            out,
            "  n{} [label=\"{}\", fillcolor=\"{color}\"];",
            cur.node_id,
            escape_dot(&cur.display)
        );
        for p in &cur.predecessors {
            let key = (p.node_id, cur.node_id, p.via_edge.clone());
            if seen_edges.insert(key) {
                let _ = writeln!(
                    out,
                    "  n{} -> n{} [label=\"{}\"];",
                    p.node_id,
                    cur.node_id,
                    escape_dot(&p.via_edge)
                );
            }
            walk_pred(p, out, seen_edges);
        }
    }

    walk_pred(&report.predecessor_tree, &mut dot, &mut seen_edges);
    dot.push_str("}\n");
    dot
}

pub fn build_treemap_data(
    snap: &AnalyzedSnapshot,
    max_depth: usize,
    max_children_per_node: usize,
) -> TreemapNode {
    fn build_node(
        snap: &AnalyzedSnapshot,
        nid: usize,
        depth: usize,
        max_depth: usize,
        max_children: usize,
    ) -> TreemapNode {
        let mut children = Vec::new();
        let dom_kids: Vec<usize> = snap.dominator.children[nid]
            .iter()
            .copied()
            .filter(|&ch| snap.dominator.retained_sizes[ch] > 0)
            .collect();

        if depth < max_depth && !dom_kids.is_empty() {
            // When a top-level root/container (such as `<RootSet>` or `NativeRoot(Objects)`) dominates
            // many flat siblings (> 16), group same-type siblings (>= 2 instances) into a drillable
            // Type bucket so 100% of retained memory is visible at a glance without 50 tiny 2MiB boxes!
            if depth <= 2 && dom_kids.len() > 16 {
                let mut by_type: rustc_hash::FxHashMap<String, Vec<usize>> =
                    rustc_hash::FxHashMap::default();
                for ch in dom_kids {
                    let tlabel = snap
                        .graph
                        .unity_object_class_label(ch, &snap.raw)
                        .map(|u| format!("Native::{u}"))
                        .unwrap_or_else(|| snap.graph.node_type_label(ch, &snap.raw));
                    by_type.entry(tlabel).or_default().push(ch);
                }
                let mut grouped: Vec<TreemapNode> = Vec::with_capacity(by_type.len());
                for (tlabel, mut members) in by_type {
                    if members.len() == 1 {
                        grouped.push(build_node(
                            snap,
                            members[0],
                            depth + 1,
                            max_depth,
                            max_children,
                        ));
                    } else {
                        members.sort_by(|&a, &b| {
                            snap.dominator.retained_sizes[b].cmp(&snap.dominator.retained_sizes[a])
                        });
                        let tot_ret: u64 = members
                            .iter()
                            .map(|&m| snap.dominator.retained_sizes[m])
                            .sum();
                        let tot_shallow: u64 = members
                            .iter()
                            .map(|&m| snap.graph.nodes[m].shallow_size)
                            .sum();
                        let total_cnt = members.len();
                        let sub_children: Vec<TreemapNode> = members
                            .into_iter()
                            .take(max_children.max(60))
                            .map(|m| {
                                build_node(
                                    snap,
                                    m,
                                    (depth + 1).min(max_depth),
                                    max_depth + 1,
                                    max_children,
                                )
                            })
                            .collect();
                        grouped.push(TreemapNode {
                            node_id: None,
                            name: format!("{tlabel} ({total_cnt} objs)"),
                            type_name: tlabel,
                            shallow_bytes: tot_shallow,
                            retained_bytes: tot_ret,
                            children: sub_children,
                        });
                    }
                }
                grouped.sort_by(|a, b| b.retained_bytes.cmp(&a.retained_bytes));
                grouped.truncate(max_children.max(40));
                children = grouped;
            } else {
                for ch in dom_kids.into_iter().take(max_children) {
                    children.push(build_node(snap, ch, depth + 1, max_depth, max_children));
                }
            }
        }
        TreemapNode {
            node_id: (nid != snap.graph.virtual_root_id).then_some(nid),
            name: snap.graph.node_display_name(nid, &snap.raw),
            type_name: snap.graph.node_type_label(nid, &snap.raw),
            shallow_bytes: snap.graph.nodes[nid].shallow_size,
            retained_bytes: snap.dominator.retained_sizes[nid],
            children,
        }
    }

    build_node(
        snap,
        snap.graph.virtual_root_id,
        0,
        max_depth,
        max_children_per_node,
    )
}

/// Generates a standalone, zero-external-dependency interactive HTML5 Treemap visualization!
pub fn export_treemap_html(snap: &AnalyzedSnapshot, max_depth: usize) -> String {
    let tree = build_treemap_data(snap, max_depth, 40);
    let json = serde_json::to_string(&tree)
        .unwrap_or_else(|_| "{}".to_string())
        .replace("</", "<\\/");
    let summary = snap.summary();

    format!(
        r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<title>Unity Memory Dominator Treemap — {product}</title>
<style>
  body {{ margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #e2e8f0; }}
  header {{ padding: 12px 20px; background: #1e293b; border-bottom: 1px solid #334155; display: flex; justify-content: space-between; align-items: center; }}
  .crumbs {{ font-size: 14px; color: #94a3b8; cursor: pointer; }}
  .crumbs span:hover {{ color: #38bdf8; text-decoration: underline; }}
  #canvas {{ position: relative; width: 100vw; height: calc(100vh - 58px); overflow: hidden; }}
  .cell {{ position: absolute; box-sizing: border-box; border: 1px solid #0f172a; padding: 6px; overflow: hidden; cursor: pointer; transition: opacity 0.12s; border-radius: 4px; }}
  .cell:hover {{ opacity: 0.9; outline: 2px solid #f8fafc; z-index: 5; }}
  .cell-title {{ font-size: 12px; font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }}
  .cell-size {{ font-size: 11px; color: rgba(255,255,255,0.8); margin-top: 2px; }}
</style>
</head>
<body>
<header>
  <div>
    <strong>{product}</strong> &middot; Unity {uversion} ({platform}) &middot; Committed: {committed}
    <div class="crumbs" id="crumbs"></div>
  </div>
  <div style="font-size:12px;color:#94a3b8">Click node to zoom in &middot; Click breadcrumb to zoom out</div>
</header>
<div id="canvas"></div>
<script>
const ROOT = {json};
let stack = [ROOT];
const COLORS = ["#0284c7","#0d9488","#7c3aed","#db2777","#d97706","#2563eb","#dc2626","#059669"];
function esc(s) {{ return String(s).replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;").replace(/"/g,"&quot;"); }}
function fmt(b) {{
  if (b >= 1073741824) return (b/1073741824).toFixed(2)+" GiB";
  if (b >= 1048576) return (b/1048576).toFixed(2)+" MiB";
  if (b >= 1024) return (b/1024).toFixed(2)+" KiB";
  return b+" B";
}}
function colorFor(s) {{
  let h = 0; for (let i=0;i<s.length;i++) h = (h*31 + s.charCodeAt(i))|0;
  return s.includes("LEAKED") ? "#dc2626" : COLORS[Math.abs(h)%COLORS.length];
}}
function layoutSliceDice(items, x, y, w, h, horizontal) {{
  const total = items.reduce((a,n)=>a+Math.max(n.retained_bytes,1), 0);
  if (total <= 0 || w <= 2 || h <= 2) return [];
  let pos = 0, rects = [];
  for (const it of items) {{
    const frac = Math.max(it.retained_bytes,1) / total;
    if (horizontal) {{
      const cw = w * frac;
      rects.push({{ node: it, x: x+pos, y, w: cw, h }});
      pos += cw;
    }} else {{
      const ch = h * frac;
      rects.push({{ node: it, x, y: y+pos, w, h: ch }});
      pos += ch;
    }}
  }}
  return rects;
}}
function render() {{
  const cur = stack[stack.length-1];
  const crumbs = document.getElementById("crumbs");
  crumbs.innerHTML = stack.map((n,i)=>`<span onclick="zoomTo(${{i}})">${{esc(n.name)}}</span>`).join(" / ");
  const el = document.getElementById("canvas");
  el.innerHTML = "";
  const items = (cur.children && cur.children.length) ? cur.children : [cur];
  const rects = layoutSliceDice(items, 4, 4, el.clientWidth-8, el.clientHeight-8, el.clientWidth >= el.clientHeight);
  for (const r of rects) {{
    if (r.w < 18 || r.h < 18) continue;
    const d = document.createElement("div");
    d.className = "cell";
    d.style.left = r.x+"px"; d.style.top = r.y+"px"; d.style.width = r.w+"px"; d.style.height = r.h+"px";
    d.style.background = colorFor(r.node.name);
    d.title = `${{r.node.name}}\nType: ${{r.node.type_name}}\nRetained: ${{fmt(r.node.retained_bytes)}}\nShallow: ${{fmt(r.node.shallow_bytes)}}`;
    d.innerHTML = `<div class="cell-title">${{esc(r.node.name)}}</div><div class="cell-size">${{fmt(r.node.retained_bytes)}}</div>`;
    d.onclick = () => {{ if (r.node.children && r.node.children.length) {{ stack.push(r.node); render(); }} }};
    el.appendChild(d);
  }}
}}
function zoomTo(idx) {{ stack = stack.slice(0, idx+1); render(); }}
window.addEventListener("resize", render);
render();
</script>
</body>
</html>
"##,
        product = escape_html(&summary.product_name),
        uversion = escape_html(&summary.unity_version),
        platform = escape_html(&summary.platform),
        committed = format_bytes(summary.total_committed),
        json = json,
    )
}

/// Exports aggregated Managed + Native types and Retained Sizes to CSV.
pub fn export_types_csv(snap: &AnalyzedSnapshot) -> String {
    let mut csv = String::from("kind,type_name,count,shallow_bytes,retained_bytes\n");
    for row in snap.dominator.summarize_by_type(&snap.graph, &snap.raw) {
        let escaped = row.type_name.replace('"', "\"\"");
        let _ = writeln!(
            csv,
            "UnifiedGraph,\"{escaped}\",{},{},{}",
            row.instance_count, row.shallow_size, row.retained_size
        );
    }
    for uo in snap.unity_objects() {
        let escaped = uo.type_name.replace('"', "\"\"");
        let _ = writeln!(
            csv,
            "UnityObjects,\"{escaped}\",{},{},{}",
            uo.count, uo.native_size, uo.total_size
        );
    }
    csv
}

fn escape_dot(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Generates an all-in-one, self-contained HTML5 **Memory Diagnosis & Optimization Guide Report**
/// (with Health Score KPIs, Bilingual ZH/EN toggle, Prioritized Optimization Cards, Category Breakdown,
/// and Interactive Dominator Treemap).
pub fn export_diagnosis_report_html(
    snap: &AnalyzedSnapshot,
    baseline: Option<&AnalyzedSnapshot>,
    max_depth: usize,
) -> String {
    let summary = snap.summary();
    let advisor = snap.advise(baseline);
    let treemap = build_treemap_data(snap, max_depth, 40);

    let report_json = serde_json::to_string(&serde_json::json!({
        "summary": summary,
        "advisor": advisor,
        "treemap": treemap,
    }))
    .unwrap_or_else(|_| "{}".to_string())
    .replace("</", "<\\/");

    format!(
        r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"/>
<title>Unity Memory Optimization Report — {product}</title>
<style>
  :root {{ --bg:#0f172a; --card:#1e293b; --border:#334155; --text:#f1f5f9; --muted:#94a3b8; --accent:#38bdf8; }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif; background:var(--bg); color:var(--text); line-height:1.5; }}
  header {{ position:sticky; top:0; z-index:20; padding:14px 28px; background:rgba(30,41,59,0.95); backdrop-filter:blur(8px); border-bottom:1px solid var(--border); display:flex; justify-content:space-between; align-items:center; }}
  .container {{ max-width:1280px; margin:0 auto; padding:24px 28px 60px; }}
  .btn {{ background:#334155; color:#f8fafc; border:1px solid #475569; padding:6px 14px; border-radius:6px; cursor:pointer; font-size:13px; font-weight:600; }}
  .btn:hover {{ background:#475569; }}
  .kpis {{ display:grid; grid-template-columns:repeat(auto-fit,minmax(220px,1fr)); gap:16px; margin-bottom:24px; }}
  .kpi {{ background:var(--card); border:1px solid var(--border); border-radius:10px; padding:18px; }}
  .kpi-label {{ font-size:12px; color:var(--muted); text-transform:uppercase; letter-spacing:0.5px; }}
  .kpi-val {{ font-size:28px; font-weight:700; margin-top:6px; }}
  .kpi-sub {{ font-size:12px; color:var(--muted); margin-top:4px; }}
  .exec-box {{ background:linear-gradient(135deg,#1e293b,#172554); border:1px solid #1d4ed8; border-radius:10px; padding:16px 20px; margin-bottom:28px; font-size:14px; }}
  h2 {{ font-size:18px; margin:28px 0 14px; display:flex; align-items:center; gap:10px; }}
  .action-card {{ background:var(--card); border:1px solid var(--border); border-radius:10px; padding:18px 22px; margin-bottom:16px; }}
  .action-hdr {{ display:flex; justify-content:space-between; align-items:flex-start; gap:12px; flex-wrap:wrap; }}
  .badge {{ display:inline-block; padding:2px 8px; border-radius:4px; font-size:12px; font-weight:700; margin-right:8px; }}
  .p0 {{ background:#dc2626; color:#fff; }}
  .p1 {{ background:#ea580c; color:#fff; }}
  .p2 {{ background:#ca8a04; color:#fff; }}
  .p3 {{ background:#0284c7; color:#fff; }}
  .savings {{ background:rgba(16,185,129,0.15); color:#34d399; border:1px solid rgba(16,185,129,0.4); padding:4px 10px; border-radius:6px; font-size:13px; font-weight:600; }}
  .sec-lbl {{ font-size:12px; font-weight:700; color:var(--accent); margin-top:12px; margin-bottom:4px; }}
  ul.clean {{ margin:4px 0 0 18px; padding:0; font-size:13px; color:#cbd5e1; }}
  ul.clean li {{ margin-bottom:4px; }}
  .cmd-row {{ display:flex; gap:8px; flex-wrap:wrap; margin-top:10px; }}
  code.cmd {{ background:#0f172a; border:1px solid #334155; padding:4px 10px; border-radius:5px; font-size:12px; color:#38bdf8; }}
  .bar-wrap {{ display:flex; height:26px; border-radius:6px; overflow:hidden; margin-bottom:12px; border:1px solid var(--border); }}
  #treemap {{ position:relative; width:100%; height:420px; background:#0b1120; border:1px solid var(--border); border-radius:10px; overflow:hidden; }}
  .cell {{ position:absolute; border:1px solid #0f172a; padding:6px; overflow:hidden; cursor:pointer; border-radius:4px; }}
  .cell:hover {{ outline:2px solid #fff; z-index:4; }}
  .crumbs span {{ cursor:pointer; color:var(--accent); }}
</style>
</head>
<body>
<header>
  <div>
    <strong style="font-size:16px">{product}</strong>
    <span style="color:var(--muted);font-size:13px;margin-left:10px">Unity {uversion} &middot; {platform} &middot; v{fver}</span>
  </div>
  <button class="btn" onclick="toggleLang()" id="langBtn">切换英文 / English</button>
</header>
<div class="container">
  <div class="kpis" id="kpis"></div>
  <div class="exec-box" id="execSummary"></div>

  <h2 id="hdrBreakdown"></h2>
  <div class="bar-wrap" id="catBar"></div>
  <div id="catLegend" style="display:flex;gap:18px;flex-wrap:wrap;font-size:13px;color:#cbd5e1;margin-bottom:24px"></div>

  <h2 id="hdrActions"></h2>
  <div id="actionsList"></div>

  <h2 id="hdrTreemap"></h2>
  <div class="crumbs" id="crumbs" style="font-size:13px;margin-bottom:8px;color:var(--muted)"></div>
  <div id="treemap"></div>
</div>
<script>
const DATA = {json};
let lang = "zh";
let treeStack = [DATA.treemap];
const CAT_COLORS = ["#2563eb","#7c3aed","#db2777","#0d9488","#64748b"];
const CELL_COLORS = ["#0284c7","#0d9488","#7c3aed","#d97706","#2563eb","#059669"];

function esc(s) {{ return String(s).replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/>/g,"&gt;").replace(/"/g,"&quot;"); }}
function fmt(b) {{
  if (b >= 1073741824) return (b/1073741824).toFixed(2)+" GiB";
  if (b >= 1048576) return (b/1048576).toFixed(2)+" MiB";
  if (b >= 1024) return (b/1024).toFixed(2)+" KiB";
  return b+" B";
}}
function prioInfo(p) {{
  if (p === "P0Critical") return ["p0", lang==="zh"?"P0 紧急":"P0 CRITICAL"];
  if (p === "P1High") return ["p1", lang==="zh"?"P1 高优":"P1 HIGH"];
  if (p === "P2Medium") return ["p2", lang==="zh"?"P2 中等":"P2 MEDIUM"];
  return ["p3", lang==="zh"?"P3 建议":"P3 INFO"];
}}
function toggleLang() {{
  lang = lang === "zh" ? "en" : "zh";
  document.getElementById("langBtn").textContent = lang === "zh" ? "切换英文 / English" : "切换中文 / 中文";
  renderAll();
}}
function renderAll() {{
  const s = DATA.summary, a = DATA.advisor;
  const scoreColor = a.health_score >= 85 ? "#34d399" : (a.health_score >= 65 ? "#fbbf24" : "#f87171");
  document.getElementById("kpis").innerHTML = `
    <div class="kpi"><div class="kpi-label">${{lang==="zh"?"内存健康评分":"Health Score"}}</div><div class="kpi-val" style="color:${{scoreColor}}">${{a.health_score}} / 100</div><div class="kpi-sub">${{a.grade}}</div></div>
    <div class="kpi"><div class="kpi-label">${{lang==="zh"?"预计可释放/节省内存":"Est. Potential Savings"}}</div><div class="kpi-val" style="color:#34d399">${{fmt(a.total_estimated_savings_bytes)}}</div><div class="kpi-sub">${{a.savings_ratio_percent.toFixed(1)}}% ${{lang==="zh"?"占总提交内存":"of committed RAM"}}</div></div>
    <div class="kpi"><div class="kpi-label">${{lang==="zh"?"总提交 / 物理驻留":"Committed / Resident"}}</div><div class="kpi-val">${{fmt(s.total_committed)}}</div><div class="kpi-sub">Resident: ${{fmt(s.total_resident)}}</div></div>
    <div class="kpi"><div class="kpi-label">${{lang==="zh"?"泄漏壳 / 重复资产组":"Leaked Shells / Duplicates"}}</div><div class="kpi-val" style="color:${{s.leaked_shells_count>0?"#f87171":"#f8fafc"}}">${{s.leaked_shells_count}} / ${{s.duplicate_groups_count}}</div><div class="kpi-sub">Managed: ${{s.managed_objects_count}} objs</div></div>
  `;
  document.getElementById("execSummary").textContent = lang === "zh" ? a.executive_summary_zh : a.executive_summary_en;
  document.getElementById("hdrBreakdown").textContent = lang === "zh" ? "1. 内存分类全景占比 (Memory Breakdown)" : "1. Memory Category Breakdown";
  document.getElementById("hdrActions").textContent = lang === "zh" ? `2. 按收益排序的优化行动清单 (${{a.actions.length}} 项)` : `2. Prioritized Optimization Action Plan (${{a.actions.length}})`;
  document.getElementById("hdrTreemap").textContent = lang === "zh" ? "3. 支配树保留内存交互式热力树图 (点击下钻查看谁锁住了内存)" : "3. Interactive Dominator Retained-Size Treemap (Click to zoom)";

  // Category bar
  const total = Math.max(s.total_committed, 1);
  document.getElementById("catBar").innerHTML = s.categories.map((c,i) => {{
    const pct = (c.committed_bytes / total * 100).toFixed(2);
    return `<div style="width:${{pct}}%;background:${{CAT_COLORS[i%CAT_COLORS.length]}}" title="${{c.category}}: ${{fmt(c.committed_bytes)}}"></div>`;
  }}).join("");
  document.getElementById("catLegend").innerHTML = s.categories.map((c,i) =>
    `<div><span style="display:inline-block;width:10px;height:10px;border-radius:2px;background:${{CAT_COLORS[i%CAT_COLORS.length]}};margin-right:6px"></span><strong>${{c.category}}</strong>: ${{fmt(c.committed_bytes)}}</div>`
  ).join("");

  // Actions
  document.getElementById("actionsList").innerHTML = a.actions.map(act => {{
    const [cls, lbl] = prioInfo(act.priority);
    const title = lang === "zh" ? act.title_zh : act.title_en;
    const desc = lang === "zh" ? act.summary_zh : act.summary_en;
    const steps = lang === "zh" ? act.fix_steps_zh : act.fix_steps_en;
    return `<div class="action-card">
      <div class="action-hdr">
        <div><span class="badge ${{cls}}">#${{act.id}} ${{esc(lbl)}}</span><strong>${{esc(title)}}</strong></div>
        <div class="savings">${{lang==="zh"?"预计收益":"Est. Save"}}: ${{fmt(act.estimated_savings_bytes)}}</div>
      </div>
      <div style="font-size:13px;color:#94a3b8;margin-top:8px">${{esc(desc)}}</div>
      <div class="sec-lbl">${{lang==="zh"?"定位证据与问题对象 (Evidence)":"Culprit Objects & Evidence"}}</div>
      <ul class="clean">${{act.evidence.map(e=>`<li>${{esc(e)}}</li>`).join("")}}</ul>
      <div class="sec-lbl">${{lang==="zh"?"Unity 具体修复方案 (How to Fix)":"Actionable Unity Fix Steps"}}</div>
      <ul class="clean">${{steps.map(st=>`<li>${{esc(st)}}</li>`).join("")}}</ul>
      <div class="cmd-row">${{act.drilldown_commands.map(c=>`<code class="cmd">unity-profiler repl &gt; ${{esc(c)}}</code>`).join("")}}</div>
    </div>`;
  }}).join("");

  renderTreemap();
}}
function layoutSlice(items, x, y, w, h, horiz) {{
  const sum = items.reduce((a,n)=>a+Math.max(n.retained_bytes,1), 0);
  if (sum <= 0 || w <= 2 || h <= 2) return [];
  let pos = 0, out = [];
  for (const it of items) {{
    const f = Math.max(it.retained_bytes,1) / sum;
    if (horiz) {{ out.push({{node:it, x:x+pos, y, w:w*f, h}}); pos += w*f; }}
    else {{ out.push({{node:it, x, y:y+pos, w, h:h*f}}); pos += h*f; }}
  }}
  return out;
}}
function renderTreemap() {{
  const cur = treeStack[treeStack.length-1];
  document.getElementById("crumbs").innerHTML = treeStack.map((n,i)=>`<span onclick="zoomTree(${{i}})">${{esc(n.name)}}</span>`).join(" / ");
  const box = document.getElementById("treemap");
  box.innerHTML = "";
  const items = (cur.children && cur.children.length) ? cur.children : [cur];
  const rects = layoutSlice(items, 4, 4, box.clientWidth-8, box.clientHeight-8, box.clientWidth >= box.clientHeight);
  rects.forEach((r, idx) => {{
    if (r.w < 22 || r.h < 20) return;
    const d = document.createElement("div");
    d.className = "cell";
    d.style.left = r.x+"px"; d.style.top = r.y+"px"; d.style.width = r.w+"px"; d.style.height = r.h+"px";
    d.style.background = r.node.name.includes("LEAKED") ? "#dc2626" : CELL_COLORS[idx % CELL_COLORS.length];
    d.title = `${{r.node.name}}\nRetained: ${{fmt(r.node.retained_bytes)}}\nShallow: ${{fmt(r.node.shallow_bytes)}}`;
    d.innerHTML = `<div style="font-size:12px;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${{esc(r.node.name)}}</div><div style="font-size:11px;opacity:0.85">${{fmt(r.node.retained_bytes)}}</div>`;
    d.onclick = () => {{ if (r.node.children && r.node.children.length) {{ treeStack.push(r.node); renderTreemap(); }} }};
    box.appendChild(d);
  }});
}}
function zoomTree(i) {{ treeStack = treeStack.slice(0, i+1); renderTreemap(); }}
window.addEventListener("resize", renderTreemap);
renderAll();
</script>
</body>
</html>
"##,
        product = escape_html(&summary.product_name),
        uversion = escape_html(&summary.unity_version),
        platform = escape_html(&summary.platform),
        fver = summary.format_version,
        json = report_json,
    )
}
