use crate::crawler::NodeKind;
use crate::object_memory::{
    LoadedObjectReason, ObjectEntryKind, ObjectMemorySnapshot, ObjectSummaryItem,
};
use crate::AnalyzedSnapshot;
use anyhow::Result;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use unity_snap_format::{HideFlags, NativeObjectMeta, ObjectFlags, SystemMemoryType};

// ============================================================================
// 1. `.snap` Structured OQL-Style Query Engine (`ump query`)
// ============================================================================

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumericOp {
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
}

impl NumericOp {
    pub fn matches(self, lhs: u64, rhs: u64) -> bool {
        match self {
            Self::Gt => lhs > rhs,
            Self::Gte => lhs >= rhs,
            Self::Lt => lhs < rhs,
            Self::Lte => lhs <= rhs,
            Self::Eq => lhs == rhs,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SnapQuery {
    /// `"native"`, `"managed"`, `"root"`, or `None` (all)
    pub kind: Option<String>,
    pub type_substr: Option<String>,
    pub type_exact: Option<String>,
    pub name_substr: Option<String>,
    pub instance_id_eq: Option<i64>,
    pub node_id_eq: Option<usize>,
    pub free_tokens: Vec<String>,
    pub shallow_cmp: Option<(NumericOp, u64)>,
    pub retained_cmp: Option<(NumericOp, u64)>,
    pub readable_only: Option<bool>,
    pub leaked_shell_only: Option<bool>,
    pub dont_save_only: Option<bool>,
    /// `"retained"` (default), `"shallow"`, `"name"`, `"type"`
    pub sort_by: String,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapQueryRow {
    pub node_id: usize,
    pub kind: String,
    pub name: String,
    pub type_name: String,
    pub address: u64,
    pub address_hex: String,
    pub instance_id: Option<i64>,
    pub shallow_bytes: u64,
    pub retained_bytes: u64,
    pub incoming_refs: usize,
    pub outgoing_refs: usize,
    pub badges: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapQueryReport {
    pub raw_query: String,
    pub total_matched: usize,
    pub offset: usize,
    pub limit: usize,
    pub total_shallow_bytes: u64,
    pub total_retained_bytes: u64,
    pub rows: Vec<SnapQueryRow>,
}

fn parse_byte_quantity(s: &str) -> Option<u64> {
    let st = s.trim().to_lowercase();
    let (num_part, mult) = if let Some(n) = st.strip_suffix("gib").or_else(|| st.strip_suffix("gb")) {
        (n, 1024.0 * 1024.0 * 1024.0)
    } else if let Some(n) = st.strip_suffix("mib").or_else(|| st.strip_suffix("mb")) {
        (n, 1024.0 * 1024.0)
    } else if let Some(n) = st.strip_suffix("kib").or_else(|| st.strip_suffix("kb")) {
        (n, 1024.0)
    } else if let Some(n) = st.strip_suffix('b') {
        (n, 1.0)
    } else {
        (st.as_str(), 1.0)
    };
    let val: f64 = num_part.trim().parse().ok()?;
    if val < 0.0 || !val.is_finite() {
        return None;
    }
    Some((val * mult).round() as u64)
}

fn parse_cmp_expr(expr: &str) -> Option<(NumericOp, u64)> {
    let e = expr.trim();
    if let Some(rest) = e.strip_prefix(">=") {
        Some((NumericOp::Gte, parse_byte_quantity(rest)?))
    } else if let Some(rest) = e.strip_prefix("<=") {
        Some((NumericOp::Lte, parse_byte_quantity(rest)?))
    } else if let Some(rest) = e.strip_prefix('>') {
        Some((NumericOp::Gt, parse_byte_quantity(rest)?))
    } else if let Some(rest) = e.strip_prefix('<') {
        Some((NumericOp::Lt, parse_byte_quantity(rest)?))
    } else if let Some(rest) = e.strip_prefix('=') {
        Some((NumericOp::Eq, parse_byte_quantity(rest)?))
    } else {
        Some((NumericOp::Gte, parse_byte_quantity(e)?))
    }
}

impl SnapQuery {
    /// Parses expressions like:
    /// `type:Texture2D size:>1MB retained:>2MB name:Atlas readable:true leaked:false kind:native sort:retained limit:50`
    pub fn parse(query_str: &str) -> Self {
        let mut q = Self {
            sort_by: "retained".to_string(),
            limit: 100,
            ..Default::default()
        };

        // Tokenize respecting double quotes
        let mut tokens = Vec::new();
        let mut cur = String::new();
        let mut in_quote = false;
        for ch in query_str.chars() {
            if ch == '"' {
                in_quote = !in_quote;
            } else if ch.is_whitespace() && !in_quote {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            } else {
                cur.push(ch);
            }
        }
        if !cur.is_empty() {
            tokens.push(cur);
        }

        for tok in tokens {
            if tok.eq_ignore_ascii_case("&&") || tok.eq_ignore_ascii_case("and") {
                continue;
            }
            if let Some(nid_s) = tok.strip_prefix('#') {
                if let Ok(nid) = nid_s.trim().parse::<usize>() {
                    q.node_id_eq = Some(nid);
                    continue;
                }
            }
            if let Some((k, v)) = tok.split_once(':') {
                let key = k.trim().to_lowercase();
                let val = v.trim();
                match key.as_str() {
                    "kind" => q.kind = Some(val.to_lowercase()),
                    "type" | "class" => {
                        if let Some(ex) = val.strip_prefix('=') {
                            q.type_exact = Some(ex.trim().to_lowercase());
                        } else {
                            q.type_substr = Some(val.to_lowercase());
                        }
                    }
                    "name" => q.name_substr = Some(val.to_lowercase()),
                    "id" | "instance" => {
                        if let Ok(iid) = val.parse::<i64>() {
                            q.instance_id_eq = Some(iid);
                        }
                    }
                    "node" => {
                        if let Ok(nid) = val.trim_start_matches('#').parse::<usize>() {
                            q.node_id_eq = Some(nid);
                        }
                    }
                    "size" | "shallow" => q.shallow_cmp = parse_cmp_expr(val),
                    "retained" | "ret" => q.retained_cmp = parse_cmp_expr(val),
                    "readable" | "rw" => {
                        q.readable_only = Some(matches!(val.to_lowercase().as_str(), "1" | "true" | "yes"))
                    }
                    "leaked" | "leakshell" => {
                        q.leaked_shell_only =
                            Some(matches!(val.to_lowercase().as_str(), "1" | "true" | "yes"))
                    }
                    "dontsave" => {
                        q.dont_save_only =
                            Some(matches!(val.to_lowercase().as_str(), "1" | "true" | "yes"))
                    }
                    "sort" => q.sort_by = val.to_lowercase(),
                    "offset" | "skip" => {
                        if let Ok(n) = val.parse::<usize>() {
                            q.offset = n;
                        }
                    }
                    "limit" | "top" => {
                        if let Ok(n) = val.parse::<usize>() {
                            q.limit = n.clamp(1, 5000);
                        }
                    }
                    _ => q.free_tokens.push(tok.to_lowercase()),
                }
            } else {
                q.free_tokens.push(tok.to_lowercase());
            }
        }
        q
    }
}

pub fn execute_snap_query(snap: &AnalyzedSnapshot, query_str: &str) -> SnapQueryReport {
    let (q, matched, total_shallow_bytes, total_retained_bytes) =
        execute_snap_query_all_rows(snap, query_str);
    let total_matched = matched.len();
    let page_rows: Vec<SnapQueryRow> = matched
        .into_iter()
        .skip(q.offset)
        .take(q.limit)
        .collect();

    SnapQueryReport {
        raw_query: query_str.to_string(),
        total_matched,
        offset: q.offset,
        limit: q.limit,
        total_shallow_bytes,
        total_retained_bytes,
        rows: page_rows,
    }
}

fn execute_snap_query_all_rows(
    snap: &AnalyzedSnapshot,
    query_str: &str,
) -> (SnapQuery, Vec<SnapQueryRow>, u64, u64) {
    let q = SnapQuery::parse(query_str);
    let mut matched = Vec::new();
    let mut total_shallow_bytes = 0u64;
    let mut total_retained_bytes = 0u64;

    for node in &snap.graph.nodes {
        if node.id == snap.graph.virtual_root_id {
            continue;
        }
        if let Some(want_nid) = q.node_id_eq {
            if node.id != want_nid {
                continue;
            }
        }
        let shallow = node.shallow_size;
        let retained = snap.dominator.retained_sizes[node.id];

        if let Some((op, rhs)) = q.shallow_cmp {
            if !op.matches(shallow, rhs) {
                continue;
            }
        }
        if let Some((op, rhs)) = q.retained_cmp {
            if !op.matches(retained, rhs) {
                continue;
            }
        }

        let (kind_str, address, instance_id, is_rw, is_leaked, is_dont_save, mut badges) =
            match node.kind {
                NodeKind::NativeObject { native_index } => {
                    let n = &snap.raw.native_objects[native_index];
                    let rw = matches!(
                        &n.metadata,
                        Some(NativeObjectMeta::Texture2D { is_readable: true, .. })
                            | Some(NativeObjectMeta::Texture { is_readable: true, .. })
                            | Some(NativeObjectMeta::Mesh { is_readable: true, .. })
                    );
                    let ds = n.hide_flags.contains(HideFlags::DONT_SAVE_IN_BUILD)
                        || n.hide_flags.contains(HideFlags::DONT_SAVE_IN_EDITOR)
                        || n.hide_flags.contains(HideFlags::DONT_UNLOAD_UNUSED_ASSET)
                        || n.flags.contains(ObjectFlags::IS_DONT_DESTROY_ON_LOAD);
                    let mut b = Vec::new();
                    if rw {
                        b.push("Read/Write".to_string());
                    }
                    if ds {
                        b.push("DontSave".to_string());
                    }
                    if n.flags.contains(ObjectFlags::IS_PERSISTENT) {
                        b.push("Persistent".to_string());
                    }
                    (
                        "Native",
                        n.address,
                        Some(n.instance_id),
                        rw,
                        false,
                        ds,
                        b,
                    )
                }
                NodeKind::ManagedObject { managed_index } => {
                    let m = &snap.graph.managed_objects[managed_index];
                    let mut b = Vec::new();
                    if m.is_leaked_shell {
                        b.push("LeakedShell".to_string());
                    }
                    if let Some(alen) = m.array_length {
                        b.push(format!("len={alen}"));
                    }
                    (
                        "Managed",
                        m.address,
                        None,
                        false,
                        m.is_leaked_shell,
                        false,
                        b,
                    )
                }
                NodeKind::StaticType { .. } | NodeKind::GcHandle { .. } | NodeKind::NativeRoot { .. } => {
                    ("Root", 0, None, false, false, false, vec!["Root".to_string()])
                }
                NodeKind::VirtualRoot => continue,
            };

        if let Some(want_iid) = q.instance_id_eq {
            if instance_id != Some(want_iid) {
                continue;
            }
        }
        if let Some(ref k) = q.kind {
            if !kind_str.to_lowercase().starts_with(k) {
                continue;
            }
        }
        if let Some(want_rw) = q.readable_only {
            if is_rw != want_rw {
                continue;
            }
        }
        if let Some(want_leak) = q.leaked_shell_only {
            if is_leaked != want_leak {
                continue;
            }
        }
        if let Some(want_ds) = q.dont_save_only {
            if is_dont_save != want_ds {
                continue;
            }
        }

        let type_name = snap.graph.node_type_label(node.id, &snap.raw);
        let disp_name = snap.graph.node_display_name(node.id, &snap.raw);
        let type_low = type_name.to_lowercase();
        let name_low = disp_name.to_lowercase();

        if let Some(ref te) = q.type_exact {
            let ucls_low = snap
                .graph
                .unity_object_class_label(node.id, &snap.raw)
                .map(|s| s.to_lowercase());
            let exact_ok = type_low == *te
                || ucls_low.as_deref() == Some(te.as_str())
                || ucls_low
                    .as_deref()
                    .map(|u| format!("native::{u}") == *te)
                    .unwrap_or(false);
            if !exact_ok {
                continue;
            }
        }
        if let Some(ref ts) = q.type_substr {
            if !type_low.contains(ts) {
                continue;
            }
        }
        if let Some(ref ns) = q.name_substr {
            if !name_low.contains(ns) {
                continue;
            }
        }
        if !q
            .free_tokens
            .iter()
            .all(|ft| name_low.contains(ft) || type_low.contains(ft))
        {
            continue;
        }

        if node.incoming.is_empty() && kind_str != "Root" {
            badges.push("Unreferenced".to_string());
        }

        total_shallow_bytes = total_shallow_bytes.saturating_add(shallow);
        total_retained_bytes = total_retained_bytes.saturating_add(retained);

        matched.push(SnapQueryRow {
            node_id: node.id,
            kind: kind_str.to_string(),
            name: disp_name,
            type_name,
            address,
            address_hex: format!("0x{address:X}"),
            instance_id,
            shallow_bytes: shallow,
            retained_bytes: retained,
            incoming_refs: node.incoming.len(),
            outgoing_refs: node.outgoing.len(),
            badges,
        });
    }

    match q.sort_by.as_str() {
        "shallow" | "size" => matched.sort_by(|a, b| b.shallow_bytes.cmp(&a.shallow_bytes)),
        "name" => matched.sort_by(|a, b| a.name.cmp(&b.name)),
        "type" => matched.sort_by(|a, b| a.type_name.cmp(&b.type_name)),
        _ => matched.sort_by(|a, b| {
            b.retained_bytes
                .cmp(&a.retained_bytes)
                .then_with(|| b.shallow_bytes.cmp(&a.shallow_bytes))
        }),
    }

    (q, matched, total_shallow_bytes, total_retained_bytes)
}

// ============================================================================
// 2. Merged Shortest Paths to Roots (`Eclipse MAT` Merged GC Root Paths)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergedRootPathNode {
    pub node_id: usize,
    pub display: String,
    pub type_name: String,
    pub via_edge: String,
    pub target_instance_count: usize,
    pub target_shallow_bytes: u64,
    pub node_retained_bytes: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<MergedRootPathNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergedBacktraceReport {
    pub target_filter: String,
    pub matched_targets: usize,
    pub reachable_targets: usize,
    pub total_target_shallow_bytes: u64,
    pub roots: Vec<MergedRootPathNode>,
}

struct RawMergedNode {
    node_id: usize,
    via_edge: String,
    target_count: usize,
    target_shallow: u64,
    children: FxHashMap<(usize, String), RawMergedNode>,
}

fn convert_merged_node(
    snap: &AnalyzedSnapshot,
    raw_node: RawMergedNode,
    max_children: usize,
) -> MergedRootPathNode {
    let mut children: Vec<MergedRootPathNode> = raw_node
        .children
        .into_values()
        .map(|ch| convert_merged_node(snap, ch, max_children))
        .collect();
    children.sort_by(|a, b| {
        b.target_shallow_bytes
            .cmp(&a.target_shallow_bytes)
            .then_with(|| b.target_instance_count.cmp(&a.target_instance_count))
    });
    children.truncate(max_children);

    MergedRootPathNode {
        node_id: raw_node.node_id,
        display: snap.graph.node_display_name(raw_node.node_id, &snap.raw),
        type_name: snap.graph.node_type_label(raw_node.node_id, &snap.raw),
        via_edge: raw_node.via_edge,
        target_instance_count: raw_node.target_count,
        target_shallow_bytes: raw_node.target_shallow,
        node_retained_bytes: snap.dominator.retained_sizes[raw_node.node_id],
        children,
    }
}

/// Computes Eclipse MAT-style **Merged Shortest Paths to Roots** across all nodes matching `target_filter`
/// (supports `"leaked"` for all Leaked Managed Shells, `#nid`, or case-insensitive type/name substring such as `"Texture2D"` or `"Atlas"`).
pub fn compute_merged_backtraces(
    snap: &AnalyzedSnapshot,
    target_filter: &str,
    max_depth: usize,
) -> MergedBacktraceReport {
    let tf_trim = target_filter.trim();
    let tf_low = tf_trim.to_lowercase();
    let mut targets: Vec<usize> = Vec::new();

    let is_oql_expr = [
        "kind:",
        "type:",
        "class:",
        "name:",
        "size:",
        "shallow:",
        "retained:",
        "ret:",
        "readable:",
        "rw:",
        "leaked:",
        "leakshell:",
        "dontsave:",
        "node:",
    ]
    .iter()
    .any(|p| tf_low.contains(p));

    if is_oql_expr {
        let (_, rows, _, _) = execute_snap_query_all_rows(snap, tf_trim);
        targets.extend(rows.into_iter().map(|r| r.node_id));
    } else if tf_low == "leaked" || tf_low == "leakshells" {
        for m in &snap.graph.managed_objects {
            if m.is_leaked_shell {
                targets.push(snap.graph.managed_to_node[m.index]);
            }
        }
    } else if let Some(nid_s) = tf_trim.strip_prefix('#') {
        if let Ok(nid) = nid_s.trim().parse::<usize>() {
            if nid < snap.graph.nodes.len() && nid != snap.graph.virtual_root_id {
                targets.push(nid);
            }
        }
    } else if let Some(iid_s) = tf_low.strip_prefix("id:") {
        if let Ok(want_iid) = iid_s.trim().parse::<i64>() {
            for n in &snap.raw.native_objects {
                if n.instance_id == want_iid {
                    targets.push(snap.graph.native_to_node[n.index]);
                }
            }
        }
    } else if tf_low == "readable" || tf_low == "rw" || tf_low == "readable>64kb" {
        let min_sz = if tf_low == "readable>64kb" { 64 * 1024 } else { 0 };
        for n in &snap.raw.native_objects {
            let rw = matches!(
                &n.metadata,
                Some(NativeObjectMeta::Texture2D { is_readable: true, .. })
                    | Some(NativeObjectMeta::Texture { is_readable: true, .. })
                    | Some(NativeObjectMeta::Mesh { is_readable: true, .. })
            );
            if rw && n.size > min_sz {
                targets.push(snap.graph.native_to_node[n.index]);
            }
        }
    } else if tf_low == "managed>64kb" {
        for m in &snap.graph.managed_objects {
            let nid = snap.graph.managed_to_node[m.index];
            if snap.dominator.retained_sizes[nid] > 64 * 1024 {
                targets.push(nid);
            }
        }
    } else if let Some(ex) = tf_low.strip_prefix('=') {
        let ex = ex.trim();
        for node in &snap.graph.nodes {
            if node.id == snap.graph.virtual_root_id {
                continue;
            }
            let tlabel = snap.graph.node_type_label(node.id, &snap.raw).to_lowercase();
            let ucls = snap
                .graph
                .unity_object_class_label(node.id, &snap.raw)
                .map(|s| s.to_lowercase());
            if tlabel == ex
                || ucls.as_deref() == Some(ex)
                || ucls
                    .as_deref()
                    .map(|u| format!("native::{u}") == ex)
                    .unwrap_or(false)
            {
                targets.push(node.id);
            }
        }
    } else {
        for node in &snap.graph.nodes {
            if node.id == snap.graph.virtual_root_id {
                continue;
            }
            let tlabel = snap.graph.node_type_label(node.id, &snap.raw).to_lowercase();
            let dlabel = snap.graph.node_display_name(node.id, &snap.raw).to_lowercase();
            if tlabel == tf_low || tlabel.contains(&tf_low) || dlabel.contains(&tf_low) {
                targets.push(node.id);
            }
        }
    }

    let matched_targets = targets.len();
    let total_target_shallow_bytes: u64 = targets
        .iter()
        .map(|&nid| snap.graph.nodes[nid].shallow_size)
        .sum();
    if targets.is_empty() {
        return MergedBacktraceReport {
            target_filter: target_filter.to_string(),
            matched_targets: 0,
            reachable_targets: 0,
            total_target_shallow_bytes: 0,
            roots: Vec::new(),
        };
    }

    // Single BFS from VirtualRoot to establish shortest root paths for the entire graph in O(V + E)
    let n_nodes = snap.graph.nodes.len();
    let vroot = snap.graph.virtual_root_id;
    let mut parent: Vec<Option<(usize, String)>> = vec![None; n_nodes];
    let mut visited = vec![false; n_nodes];
    let mut queue = VecDeque::new();
    visited[vroot] = true;
    queue.push_back(vroot);

    while let Some(u) = queue.pop_front() {
        for edge in &snap.graph.nodes[u].outgoing {
            let v = edge.target;
            if visited[v] {
                continue;
            }
            let edge_lbl = edge.kind.display_label();
            // Respect user's `ignored_backrefs`
            if !snap.ignored_backrefs.is_empty() {
                let ignored = snap
                    .ignored_backrefs
                    .iter()
                    .any(|rule| rule.matches_edge(u, v, &edge_lbl, &snap.graph, &snap.raw));
                if ignored {
                    continue;
                }
            }
            visited[v] = true;
            parent[v] = Some((u, edge_lbl));
            queue.push_back(v);
        }
    }

    let mut root_map: FxHashMap<(usize, String), RawMergedNode> = FxHashMap::default();
    let mut reachable_targets = 0usize;

    for &t in &targets {
        if !visited[t] {
            continue;
        }
        // Reconstruct path from immediate child of `vroot` down to `t`
        let mut chain: Vec<(usize, String)> = Vec::with_capacity(16);
        let mut cur = t;
        while let Some((p, ref elbl)) = parent[cur] {
            if p == vroot {
                chain.push((cur, elbl.clone()));
                break;
            }
            // Collapse raw ArrayElement `[123]` indices to `[*]` so container holders merge cleanly!
            let merged_edge = if elbl.starts_with('[') && elbl.ends_with(']') {
                "[*]".to_string()
            } else {
                elbl.clone()
            };
            chain.push((cur, merged_edge));
            cur = p;
            if chain.len() > 64 {
                break;
            }
        }
        if chain.is_empty() {
            continue;
        }
        chain.reverse();
        reachable_targets += 1;
        let t_shallow = snap.graph.nodes[t].shallow_size;

        let mut map_ref = &mut root_map;
        for (nid, elbl) in chain.into_iter().take(max_depth.max(2)) {
            let entry = map_ref
                .entry((nid, elbl.clone()))
                .or_insert_with(|| RawMergedNode {
                    node_id: nid,
                    via_edge: elbl,
                    target_count: 0,
                    target_shallow: 0,
                    children: FxHashMap::default(),
                });
            entry.target_count += 1;
            entry.target_shallow = entry.target_shallow.saturating_add(t_shallow);
            map_ref = &mut entry.children;
        }
    }

    let mut roots: Vec<MergedRootPathNode> = root_map
        .into_values()
        .map(|r| convert_merged_node(snap, r, 20))
        .collect();
    roots.sort_by(|a, b| {
        b.target_shallow_bytes
            .cmp(&a.target_shallow_bytes)
            .then_with(|| b.target_instance_count.cmp(&a.target_instance_count))
    });
    roots.truncate(25);

    MergedBacktraceReport {
        target_filter: target_filter.to_string(),
        matched_targets,
        reachable_targets,
        total_target_shallow_bytes,
        roots,
    }
}

// ============================================================================
// 3. Managed Heap & Asset Waste Audit (`ump waste`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DuplicateStringGroup {
    pub value_preview: String,
    pub char_length: usize,
    pub copies: usize,
    pub each_bytes: u64,
    pub wasted_bytes: u64,
    pub sample_node_id: usize,
    pub sample_address: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SparseCollectionEntry {
    pub node_id: usize,
    pub address: u64,
    pub type_name: String,
    pub count: usize,
    pub capacity: usize,
    pub load_factor_pct: f64,
    pub backing_bytes: u64,
    pub wasted_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EmptyArrayGroup {
    pub array_type: String,
    pub copies: usize,
    pub wasted_bytes: u64,
    pub sample_node_id: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadableAssetWasteItem {
    pub node_id: usize,
    pub instance_id: i64,
    pub name: String,
    pub kind_desc: String,
    pub total_bytes: u64,
    pub estimated_cpu_copy_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DuplicateAssetWasteItem {
    pub sample_node_id: usize,
    pub sample_instance_id: i64,
    pub native_type: String,
    pub object_name: String,
    pub copies: usize,
    pub each_bytes: u64,
    pub wasted_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryWasteReport {
    pub total_wasted_bytes: u64,
    pub duplicate_strings_wasted_bytes: u64,
    pub sparse_collections_wasted_bytes: u64,
    pub empty_arrays_wasted_bytes: u64,
    pub readable_assets_wasted_bytes: u64,
    pub duplicate_assets_wasted_bytes: u64,
    pub leaked_shells_retained_bytes: u64,
    pub total_duplicate_groups_count: usize,
    pub total_readable_nondup_count: usize,
    pub total_readable_all_count: usize,
    pub duplicate_assets: Vec<DuplicateAssetWasteItem>,
    pub duplicate_strings: Vec<DuplicateStringGroup>,
    pub sparse_collections: Vec<SparseCollectionEntry>,
    pub empty_arrays: Vec<EmptyArrayGroup>,
    pub readable_assets: Vec<ReadableAssetWasteItem>,
    /// Loaded assets referenced only by their AssetBundle (loaded but unused at capture time)
    #[serde(default)]
    pub bundle_only_assets_bytes: u64,
    #[serde(default)]
    pub bundle_only_assets_count: usize,
    #[serde(default)]
    pub bundle_only_groups: Vec<crate::unity_views::BundleOnlyAssetGroup>,
    /// Same-name groups NOT counted as duplicates (same single bundle siblings / per-owner names)
    #[serde(default)]
    pub excluded_same_name_groups_count: usize,
    #[serde(default)]
    pub excluded_same_name_objects_count: usize,
}

fn read_i32_field_at(slice: &[u8], off: usize) -> Option<i32> {
    if off + 4 > slice.len() {
        return None;
    }
    Some(i32::from_le_bytes(slice[off..off + 4].try_into().ok()?))
}

fn read_ptr_field_at(slice: &[u8], off: usize, ptr_size: usize) -> Option<u64> {
    if off + ptr_size > slice.len() {
        return None;
    }
    if ptr_size == 8 {
        Some(u64::from_le_bytes(slice[off..off + 8].try_into().ok()?))
    } else {
        Some(u32::from_le_bytes(slice[off..off + 4].try_into().ok()?) as u64)
    }
}

pub fn audit_memory_waste(snap: &AnalyzedSnapshot, top_n: usize) -> MemoryWasteReport {
    let ptr_sz = snap.raw.vm_info.pointer_size.max(4) as usize;

    // 1. Duplicate System.String literals & Empty T[] arrays & Sparse List/Dictionary/HashSet
    let mut str_groups: FxHashMap<String, (usize, usize, u64, usize, u64)> = FxHashMap::default();
    let mut empty_arr_groups: FxHashMap<String, (usize, u64, usize)> = FxHashMap::default();
    let mut sparse_collections: Vec<SparseCollectionEntry> = Vec::new();

    for m in &snap.graph.managed_objects {
        let Some(ty) = snap.raw.managed_types.get(m.type_index) else {
            continue;
        };
        let nid = snap.graph.managed_to_node[m.index];

        // Duplicate strings
        if let Some(ref s_val) = m.string_preview {
            if !s_val.is_empty() && m.size >= 24 {
                let entry = str_groups.entry(s_val.clone()).or_insert((
                    s_val.chars().count(),
                    0,
                    m.size,
                    nid,
                    m.address,
                ));
                entry.1 += 1;
            }
            continue;
        }

        // Empty arrays (`new T[0]` instead of `Array.Empty<T>()`)
        if ty.is_array() {
            if m.array_length == Some(0) && m.size > 0 {
                let ea = empty_arr_groups
                    .entry(ty.name.clone())
                    .or_insert((0, 0, nid));
                ea.0 += 1;
                ea.1 += m.size;
            }
            continue;
        }

        // Sparse List<T> / Dictionary<K,V> / HashSet<T>
        let is_list = ty.name.starts_with("System.Collections.Generic.List<");
        let is_dict = ty.name.starts_with("System.Collections.Generic.Dictionary<");
        let is_set = ty.name.starts_with("System.Collections.Generic.HashSet<");
        if !(is_list || is_dict || is_set) {
            continue;
        }

        let Some((_, slice)) = snap.raw.find_heap_slice(m.address) else {
            continue;
        };

        let mut backing_addr: Option<u64> = None;
        let mut count_opt: Option<i32> = None;
        let mut free_count = 0i32;

        for &fid in &ty.instance_field_indices {
            let f = &snap.raw.managed_fields[fid];
            let off = f.offset.max(0) as usize;
            match f.name.as_str() {
                "_items" | "_entries" | "_slots" => {
                    backing_addr = read_ptr_field_at(slice, off, ptr_sz);
                }
                "_size" | "_count" => {
                    count_opt = read_i32_field_at(slice, off);
                }
                "_freeCount" => {
                    free_count = read_i32_field_at(slice, off).unwrap_or(0).max(0);
                }
                _ => {}
            }
        }

        if let (Some(baddr), Some(raw_cnt)) = (backing_addr, count_opt) {
            if baddr == 0 || raw_cnt < 0 {
                continue;
            }
            let live_count = (raw_cnt - free_count).max(0) as usize;
            if let Some(&arr_m_idx) = snap.graph.address_to_managed.get(&baddr) {
                let arr_m = &snap.graph.managed_objects[arr_m_idx];
                let cap = arr_m.array_length.unwrap_or(0);
                if cap >= 16 && live_count <= cap {
                    let load_pct = (live_count as f64 / cap as f64) * 100.0;
                    if load_pct < 25.0 && arr_m.size >= 256 {
                        let wasted_ratio = 1.0 - (live_count as f64 / cap as f64);
                        let wasted = ((arr_m.size as f64) * wasted_ratio).round() as u64;
                        if wasted >= 128 {
                            sparse_collections.push(SparseCollectionEntry {
                                node_id: nid,
                                address: m.address,
                                type_name: ty.name.clone(),
                                count: live_count,
                                capacity: cap,
                                load_factor_pct: load_pct,
                                backing_bytes: arr_m.size,
                                wasted_bytes: wasted,
                            });
                        }
                    }
                }
            }
        }
    }

    let mut duplicate_strings: Vec<DuplicateStringGroup> = str_groups
        .into_iter()
        .filter_map(|(val, (char_len, copies, each_sz, nid, addr))| {
            if copies < 2 {
                return None;
            }
            let wasted = (copies as u64 - 1) * each_sz;
            if wasted < 128 {
                return None;
            }
            let preview = if val.chars().count() > 80 {
                format!("{}...", val.chars().take(80).collect::<String>())
            } else {
                val
            };
            Some(DuplicateStringGroup {
                value_preview: preview,
                char_length: char_len,
                copies,
                each_bytes: each_sz,
                wasted_bytes: wasted,
                sample_node_id: nid,
                sample_address: addr,
            })
        })
        .collect();
    duplicate_strings.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    let duplicate_strings_wasted_bytes: u64 =
        duplicate_strings.iter().map(|d| d.wasted_bytes).sum();
    duplicate_strings.truncate(top_n.max(20));

    sparse_collections.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    let sparse_collections_wasted_bytes: u64 =
        sparse_collections.iter().map(|c| c.wasted_bytes).sum();
    sparse_collections.truncate(top_n.max(20));

    let mut empty_arrays: Vec<EmptyArrayGroup> = empty_arr_groups
        .into_iter()
        .filter_map(|(atype, (copies, tot_sz, nid))| {
            if copies < 3 {
                return None;
            }
            // Keeping 1 shared `Array.Empty<T>()` saves `(copies - 1)` instances
            let each = tot_sz / copies as u64;
            let wasted = tot_sz.saturating_sub(each);
            (wasted >= 64).then_some(EmptyArrayGroup {
                array_type: atype,
                copies,
                wasted_bytes: wasted,
                sample_node_id: nid,
            })
        })
        .collect();
    empty_arrays.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));
    let empty_arrays_wasted_bytes: u64 = empty_arrays.iter().map(|e| e.wasted_bytes).sum();
    empty_arrays.truncate(top_n.max(15));

    // Read/Write Enabled Native Assets (excluding redundant duplicate copies to prevent double-counting)
    let dups = snap.potential_duplicates();
    let total_duplicate_groups_count = dups.len();
    let duplicate_assets_wasted_bytes: u64 = dups.iter().map(|d| d.wasted_bytes).sum();
    let mut iid_to_node: FxHashMap<i64, usize> = FxHashMap::default();
    for nobj in &snap.raw.native_objects {
        iid_to_node.insert(nobj.instance_id, snap.graph.native_to_node[nobj.index]);
    }
    let mut duplicate_assets: Vec<DuplicateAssetWasteItem> = dups
        .iter()
        .take(top_n.max(25))
        .map(|d| {
            let sid = d.instance_ids.first().copied().unwrap_or(0);
            let snid = iid_to_node.get(&sid).copied().unwrap_or(0);
            DuplicateAssetWasteItem {
                sample_node_id: snid,
                sample_instance_id: sid,
                native_type: d.native_type.clone(),
                object_name: d.object_name.clone(),
                copies: d.count,
                each_bytes: d.each_size,
                wasted_bytes: d.wasted_bytes,
            }
        })
        .collect();
    duplicate_assets.sort_by(|a, b| b.wasted_bytes.cmp(&a.wasted_bytes));

    let mut dup_redundant_ids = FxHashSet::default();
    for d in &dups {
        for &iid in d.instance_ids.iter().skip(1) {
            dup_redundant_ids.insert(iid);
        }
    }
    let bundle_only_groups = snap.bundle_only_assets();
    let bundle_only_assets_bytes: u64 = bundle_only_groups.iter().map(|g| g.total_bytes).sum();
    let bundle_only_assets_count: usize = bundle_only_groups.iter().map(|g| g.asset_count).sum();
    for g in &bundle_only_groups {
        for &iid in &g.instance_ids {
            dup_redundant_ids.insert(iid);
        }
    }
    let excluded_groups = snap.excluded_same_name_groups();
    let excluded_same_name_groups_count = excluded_groups.len();
    let excluded_same_name_objects_count: usize = excluded_groups.iter().map(|g| g.count).sum();

    let mut readable_assets = Vec::new();
    let mut total_readable_all_count = 0usize;
    for nobj in &snap.raw.native_objects {
        let is_rw_any = matches!(
            &nobj.metadata,
            Some(NativeObjectMeta::Texture2D { is_readable: true, .. })
                | Some(NativeObjectMeta::Texture { is_readable: true, .. })
                | Some(NativeObjectMeta::Mesh { is_readable: true, .. })
        );
        if is_rw_any {
            total_readable_all_count += 1;
        }
        if dup_redundant_ids.contains(&nobj.instance_id) || nobj.size == 0 {
            continue;
        }
        let kind_opt = match &nobj.metadata {
            Some(NativeObjectMeta::Texture2D {
                is_readable: true,
                width,
                height,
                ..
            }) => Some(format!("Texture2D {width}x{height}")),
            Some(NativeObjectMeta::Texture {
                is_readable: true,
                width,
                height,
                ..
            }) => Some(format!("Texture {width}x{height}")),
            Some(NativeObjectMeta::Mesh {
                is_readable: true,
                vertex_count,
                ..
            }) => Some(format!("Mesh ({vertex_count} verts)")),
            _ => None,
        };
        if let Some(kind_desc) = kind_opt {
            readable_assets.push(ReadableAssetWasteItem {
                node_id: snap.graph.native_to_node[nobj.index],
                instance_id: nobj.instance_id,
                name: nobj.name.clone(),
                kind_desc,
                total_bytes: nobj.size,
                estimated_cpu_copy_bytes: nobj.size / 2,
            });
        }
    }
    readable_assets.sort_by(|a, b| {
        b.estimated_cpu_copy_bytes
            .cmp(&a.estimated_cpu_copy_bytes)
    });
    let total_readable_nondup_count = readable_assets.len();
    let readable_assets_wasted_bytes: u64 = readable_assets
        .iter()
        .map(|r| r.estimated_cpu_copy_bytes)
        .sum();
    readable_assets.truncate(top_n.max(20));

    let leaked_shells_retained_bytes: u64 = snap
        .leaked_shells()
        .iter()
        .map(|l| l.retained_size)
        .sum();

    let total_wasted_bytes = duplicate_strings_wasted_bytes
        .saturating_add(sparse_collections_wasted_bytes)
        .saturating_add(empty_arrays_wasted_bytes)
        .saturating_add(readable_assets_wasted_bytes)
        .saturating_add(duplicate_assets_wasted_bytes)
        .saturating_add(bundle_only_assets_bytes)
        .saturating_add(leaked_shells_retained_bytes);

    MemoryWasteReport {
        total_wasted_bytes,
        duplicate_strings_wasted_bytes,
        sparse_collections_wasted_bytes,
        empty_arrays_wasted_bytes,
        readable_assets_wasted_bytes,
        duplicate_assets_wasted_bytes,
        leaked_shells_retained_bytes,
        total_duplicate_groups_count,
        total_readable_nondup_count,
        total_readable_all_count,
        duplicate_assets,
        duplicate_strings,
        sparse_collections,
        empty_arrays,
        readable_assets,
        bundle_only_assets_bytes,
        bundle_only_assets_count,
        bundle_only_groups: bundle_only_groups
            .into_iter()
            .map(|mut g| {
                g.instance_ids.clear();
                g
            })
            .collect(),
        excluded_same_name_groups_count,
        excluded_same_name_objects_count,
    }
}

// ============================================================================
// 4. Virtual Memory Map & Fragmentation Analysis (`ump memmap`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AllocatorFragmentationRow {
    pub name: String,
    pub used_bytes: u64,
    pub reserved_bytes: u64,
    pub free_unused_bytes: u64,
    pub overhead_bytes: u64,
    pub fragmentation_pct: f64,
    pub allocation_count: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VirtualMemoryBlock {
    pub start_address: u64,
    pub end_address: u64,
    pub start_address_hex: String,
    pub end_address_hex: String,
    pub reserved_bytes: u64,
    pub used_bytes: u64,
    pub resident_bytes: u64,
    pub category: String,
    pub name: String,
    pub fragmentation_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VirtualMemoryMapReport {
    pub total_reserved_bytes: u64,
    pub total_used_bytes: u64,
    pub total_resident_bytes: u64,
    pub total_unused_reserved_bytes: u64,
    pub overall_fragmentation_pct: f64,
    pub managed_heap_sections_count: usize,
    pub managed_heap_reserved_bytes: u64,
    pub managed_heap_live_objects_bytes: u64,
    pub managed_heap_fragmentation_pct: f64,
    pub allocators: Vec<AllocatorFragmentationRow>,
    pub blocks: Vec<VirtualMemoryBlock>,
}

pub fn build_virtual_memory_map(snap: &AnalyzedSnapshot) -> VirtualMemoryMapReport {
    // 1. Native Allocator fragmentation
    let mut allocators: Vec<AllocatorFragmentationRow> = snap
        .raw
        .native_allocators
        .iter()
        .filter(|a| a.reserved_size > 0 || a.used_size > 0)
        .map(|a| {
            let res = a.reserved_size.max(a.used_size);
            let free = res.saturating_sub(a.used_size);
            let frag = if res > 0 {
                (free as f64 / res as f64) * 100.0
            } else {
                0.0
            };
            AllocatorFragmentationRow {
                name: a.name.clone(),
                used_bytes: a.used_size,
                reserved_bytes: res,
                free_unused_bytes: free,
                overhead_bytes: a.overhead_size,
                fragmentation_pct: frag,
                allocation_count: a.allocation_count,
            }
        })
        .collect();
    allocators.sort_by(|a, b| b.free_unused_bytes.cmp(&a.free_unused_bytes));

    // 2. Managed Heap fragmentation (`heap_sections` reserved bytes vs live crawled managed objects)
    let managed_heap_sections_count = snap.raw.heap_sections.len();
    let managed_heap_reserved_bytes: u64 = snap.raw.heap_sections.iter().map(|s| s.size()).sum();
    let managed_heap_live_objects_bytes: u64 =
        snap.graph.managed_objects.iter().map(|m| m.size).sum();
    let managed_heap_fragmentation_pct = if managed_heap_reserved_bytes > 0 {
        (managed_heap_reserved_bytes.saturating_sub(managed_heap_live_objects_bytes) as f64
            / managed_heap_reserved_bytes as f64)
            * 100.0
    } else {
        0.0
    };

    // Map live object bytes per heap_section so each GC section block knows its exact fill rate!
    let mut section_live_bytes = vec![0u64; snap.raw.heap_sections.len()];
    if !snap.raw.heap_sections.is_empty() {
        for m in &snap.graph.managed_objects {
            if let Ok(pos) = snap
                .raw
                .heap_sections
                .binary_search_by(|sec| {
                    if m.address < sec.start_address {
                        std::cmp::Ordering::Greater
                    } else if m.address >= sec.end_address() {
                        std::cmp::Ordering::Less
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
            {
                section_live_bytes[pos] = section_live_bytes[pos].saturating_add(m.size);
            }
        }
    }

    // 3. Build unified Virtual Address Space blocks
    let mut blocks: Vec<VirtualMemoryBlock> = Vec::new();

    if !snap.raw.system_regions.is_empty() {
        for (idx, sr) in snap.raw.system_regions.iter().enumerate() {
            if sr.size == 0 {
                continue;
            }
            let resident = snap
                .raw
                .resident_pages
                .as_ref()
                .and_then(|rp| rp.region_resident_bytes(idx, sr.size))
                .unwrap_or(sr.resident)
                .min(sr.size);
            let sr_end = sr.address.saturating_add(sr.size);
            let overlaps_gc_heap = snap
                .raw
                .heap_sections
                .iter()
                .any(|hs| hs.start_address < sr_end && sr.address < hs.end_address());
            let category = if overlaps_gc_heap {
                "Managed"
            } else {
                match sr.memory_type {
                    SystemMemoryType::Mapped => "Executable",
                    SystemMemoryType::Device => "Graphics",
                    SystemMemoryType::Private | SystemMemoryType::Shared | SystemMemoryType::Unknown => {
                        if sr.name.contains("il2cpp")
                            || sr.name.contains("mono")
                            || sr.name.contains("[anon:dalvik-")
                            || sr.name.contains("GC")
                        {
                            "Managed"
                        } else if sr.name.contains("Metal")
                            || sr.name.contains("IOAccelerator")
                            || sr.name.contains("vulkan")
                            || sr.name.contains("kgsl")
                            || sr.name.starts_with("/dev/")
                        {
                            "Graphics"
                        } else if sr.name.ends_with(".dylib")
                            || sr.name.ends_with(".so")
                            || sr.name.contains("__TEXT")
                        {
                            "Executable"
                        } else if sr.name.contains("ALLOC_") || sr.name.contains("MALLOC") || sr.name.contains("Heap") {
                            "Native"
                        } else {
                            "Untracked"
                        }
                    }
                }
            };
            let frag = if sr.size > 0 {
                (sr.size.saturating_sub(resident) as f64 / sr.size as f64) * 100.0
            } else {
                0.0
            };
            let end_addr = sr.address.saturating_add(sr.size);
            blocks.push(VirtualMemoryBlock {
                start_address: sr.address,
                end_address: end_addr,
                start_address_hex: format!("0x{:X}", sr.address),
                end_address_hex: format!("0x{:X}", end_addr),
                reserved_bytes: sr.size,
                used_bytes: resident,
                resident_bytes: resident,
                category: category.to_string(),
                name: if sr.name.is_empty() {
                    format!("VMRegion@0x{:X}", sr.address)
                } else {
                    sr.name.clone()
                },
                fragmentation_pct: frag,
            });
        }
        // If OS regions did not expose GC heap addresses directly, append crawled ManagedHeapSections so Managed VM view is never empty
        if !blocks.iter().any(|b| b.category == "Managed") {
            for (i, hs) in snap.raw.heap_sections.iter().enumerate() {
                let sz = hs.size();
                if sz == 0 {
                    continue;
                }
                let used = section_live_bytes[i].min(sz);
                let frag = ((sz.saturating_sub(used)) as f64 / sz as f64) * 100.0;
                blocks.push(VirtualMemoryBlock {
                    start_address: hs.start_address,
                    end_address: hs.end_address(),
                    start_address_hex: format!("0x{:X}", hs.start_address),
                    end_address_hex: format!("0x{:X}", hs.end_address()),
                    reserved_bytes: sz,
                    used_bytes: used,
                    resident_bytes: used,
                    category: "Managed".to_string(),
                    name: format!("ManagedHeapSection#{i}"),
                    fragmentation_pct: frag,
                });
            }
        }
    } else {
        // Fallback when OS `system_regions` weren't captured: synthesize from `native_regions` + `heap_sections`
        for nr in &snap.raw.native_regions {
            if nr.address_size == 0 || nr.parent_index.is_some() {
                continue;
            }
            let mut used = 0u64;
            if nr.first_allocation_index >= 0 && nr.num_allocations > 0 {
                let start = nr.first_allocation_index as usize;
                let end = (start + nr.num_allocations as usize).min(snap.raw.native_allocations.len());
                for a in &snap.raw.native_allocations[start..end] {
                    used = used.saturating_add(a.full_size());
                }
            }
            let used = used.min(nr.address_size);
            let frag = ((nr.address_size.saturating_sub(used)) as f64 / nr.address_size as f64) * 100.0;
            let end_addr = nr.address_base.saturating_add(nr.address_size);
            blocks.push(VirtualMemoryBlock {
                start_address: nr.address_base,
                end_address: end_addr,
                start_address_hex: format!("0x{:X}", nr.address_base),
                end_address_hex: format!("0x{:X}", end_addr),
                reserved_bytes: nr.address_size,
                used_bytes: used,
                resident_bytes: used,
                category: "Native".to_string(),
                name: nr.name.clone(),
                fragmentation_pct: frag,
            });
        }

        for (i, hs) in snap.raw.heap_sections.iter().enumerate() {
            let sz = hs.size();
            if sz == 0 {
                continue;
            }
            let used = section_live_bytes[i].min(sz);
            let frag = ((sz.saturating_sub(used)) as f64 / sz as f64) * 100.0;
            blocks.push(VirtualMemoryBlock {
                start_address: hs.start_address,
                end_address: hs.end_address(),
                start_address_hex: format!("0x{:X}", hs.start_address),
                end_address_hex: format!("0x{:X}", hs.end_address()),
                reserved_bytes: sz,
                used_bytes: used,
                resident_bytes: used,
                category: "Managed".to_string(),
                name: format!("ManagedHeapSection#{i}"),
                fragmentation_pct: frag,
            });
        }
    }

    blocks.sort_by_key(|b| b.start_address);

    let total_reserved_bytes: u64 = blocks.iter().map(|b| b.reserved_bytes).sum();
    let total_resident_bytes: u64 = blocks.iter().map(|b| b.resident_bytes).sum();
    let alloc_res: u64 = allocators.iter().map(|a| a.reserved_bytes).sum();
    let alloc_used: u64 = allocators.iter().map(|a| a.used_bytes).sum();

    let (eff_res, eff_used) = if alloc_res + managed_heap_reserved_bytes > 0 {
        (
            alloc_res + managed_heap_reserved_bytes,
            alloc_used + managed_heap_live_objects_bytes.min(managed_heap_reserved_bytes),
        )
    } else {
        let u: u64 = blocks.iter().map(|b| b.used_bytes).sum();
        (total_reserved_bytes, u)
    };
    let total_unused_reserved_bytes = eff_res.saturating_sub(eff_used);
    let overall_fragmentation_pct = if eff_res > 0 {
        (total_unused_reserved_bytes as f64 / eff_res as f64) * 100.0
    } else {
        0.0
    };

    // Cap serialized blocks to the top 600 largest / most fragmented segments if thousands exist, keeping UI crisp
    if blocks.len() > 600 {
        blocks.sort_by(|a, b| b.reserved_bytes.cmp(&a.reserved_bytes));
        blocks.truncate(600);
        blocks.sort_by_key(|b| b.start_address);
    }

    VirtualMemoryMapReport {
        total_reserved_bytes: total_reserved_bytes.max(eff_res),
        total_used_bytes: eff_used,
        total_resident_bytes,
        total_unused_reserved_bytes,
        overall_fragmentation_pct,
        managed_heap_sections_count,
        managed_heap_reserved_bytes,
        managed_heap_live_objects_bytes,
        managed_heap_fragmentation_pct,
        allocators,
        blocks,
    }
}

// ============================================================================
// 5. `.omem` Canonical 5-Root Tree, Orphan Assets, Bundle Audit & Inspector
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OmemTreeCategoryGroup {
    pub class_name: String,
    pub count: usize,
    pub total_bytes: u64,
    pub items: Vec<ObjectSummaryItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OmemCanonicalRoot {
    /// `"Assets"`, `"Scene Memory"`, `"Not Saved"`, `"Builtin Resources"`, `"Other"`
    pub root_name: String,
    pub description_zh: String,
    pub count: usize,
    pub total_bytes: u64,
    pub classes: Vec<OmemTreeCategoryGroup>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SerializedFileBundleRow {
    pub entry_index: usize,
    pub bundle_name: String,
    pub header_bytes: u64,
    pub outgoing_refs_count: usize,
    pub incoming_refs_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryDeepReport {
    pub canonical_roots: Vec<OmemCanonicalRoot>,
    pub orphan_native_assets_count: usize,
    pub orphan_native_assets_bytes: u64,
    pub orphan_native_assets: Vec<ObjectSummaryItem>,
    pub serialized_files_count: usize,
    pub serialized_files_bytes: u64,
    pub serialized_files: Vec<SerializedFileBundleRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryRefNode {
    pub index: usize,
    pub instance_id: i64,
    pub name: String,
    pub class_name: String,
    pub kind: String,
    pub reason: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectMemoryEntryInspection {
    pub node: ObjectMemoryRefNode,
    pub referenced_by: Vec<ObjectMemoryRefNode>,
    pub references_to: Vec<ObjectMemoryRefNode>,
    pub root_retention_chains: Vec<Vec<ObjectMemoryRefNode>>,
}

pub fn build_object_memory_deep_report(
    snap: &ObjectMemorySnapshot,
    max_items_per_class: usize,
) -> ObjectMemoryDeepReport {
    let root_defs = [
        ("Assets", "外部加载的纹理/网格/字体/AssetBundle 资产"),
        ("Scene Memory", "当前活动场景中的 GameObject / Component 及场景内嵌资产"),
        ("Not Saved", "标记为 HideFlags.DontSave 的运行时常驻对象（切场景不自动释放）"),
        ("Builtin Resources", "Unity 引擎内置默认资源（Default-Material / 内置 Shader 等）"),
        ("Other", "Native C++ 子系统分配、SerializedFile 包头、托管堆与可执行镜像"),
    ];

    let mut buckets: Vec<FxHashMap<String, Vec<usize>>> =
        (0..5).map(|_| FxHashMap::default()).collect();
    let mut orphan_indices = Vec::new();
    let mut orphan_native_assets_bytes = 0u64;
    let mut serialized_files = Vec::new();
    let mut serialized_files_bytes = 0u64;

    for e in &snap.entries {
        let sz = e.byte_size();
        let root_idx = match e.kind {
            ObjectEntryKind::UnityObject => match e.reason {
                LoadedObjectReason::AssetReferenced
                | LoadedObjectReason::AssetReferencedByNativeCodeOnly => 0,
                LoadedObjectReason::SceneObject
                | LoadedObjectReason::SceneAssetReferenced
                | LoadedObjectReason::SceneAssetReferencedByNativeCodeOnly => 1,
                LoadedObjectReason::MarkedDontSave => 2,
                LoadedObjectReason::BuiltinResources => 3,
                LoadedObjectReason::AssetDirtyInEditor => 0,
                LoadedObjectReason::NotApplicable | LoadedObjectReason::Unknown(_) => 4,
            },
            ObjectEntryKind::GcRootReference => {
                if sz == 0 {
                    continue;
                }
                4
            }
            ObjectEntryKind::NativeSubsystemAllocation | ObjectEntryKind::RuntimeSummary => 4,
        };

        let cname = if !e.class_name.is_empty() {
            e.class_name.clone()
        } else if e.kind == ObjectEntryKind::RuntimeSummary {
            "RuntimeSummary".to_string()
        } else {
            "Object".to_string()
        };
        buckets[root_idx].entry(cname).or_default().push(e.index);

        // Orphan native-only asset check (in-degree == 0)
        if e.kind == ObjectEntryKind::UnityObject
            && e.reason == LoadedObjectReason::AssetReferencedByNativeCodeOnly
            && snap.incoming_refs[e.index].is_empty()
            && sz > 0
        {
            orphan_native_assets_bytes = orphan_native_assets_bytes.saturating_add(sz);
            orphan_indices.push(e.index);
        }

        // AssetBundle UnityEngine.Object wrapper OR SerializedFile / archive:/ CAB-* container check
        if e.class_name == "AssetBundle" || e.class_name == "SerializedFile" || e.name.starts_with("archive:/") {
            serialized_files_bytes = serialized_files_bytes.saturating_add(sz);
            let label = if e.class_name == "AssetBundle" {
                format!("[AssetBundle] {}", if e.name.is_empty() { "<unnamed>" } else { &e.name })
            } else {
                e.name.clone()
            };
            serialized_files.push(SerializedFileBundleRow {
                entry_index: e.index,
                bundle_name: label,
                header_bytes: sz,
                outgoing_refs_count: snap.outgoing_refs[e.index].len(),
                incoming_refs_count: snap.incoming_refs[e.index].len(),
            });
        }
    }

    let to_summary_item = |idx: usize| -> ObjectSummaryItem {
        let e = &snap.entries[idx];
        ObjectSummaryItem {
            index: e.index,
            instance_id: e.instance_id,
            name: e.name.clone(),
            class_name: e.class_name.clone(),
            bytes: e.byte_size(),
            reason: e.reason.label().to_string(),
            referenced_by_count: snap.incoming_refs[idx].len(),
            sample_retainer: snap
                .incoming_refs[idx]
                .first()
                .map(|&p| snap.format_entry_short(p)),
        }
    };

    let mut canonical_roots = Vec::with_capacity(5);
    for (ri, (rname, rdesc)) in root_defs.iter().enumerate() {
        let mut classes: Vec<OmemTreeCategoryGroup> = buckets[ri]
            .drain()
            .map(|(class_name, mut idxs)| {
                idxs.sort_by(|&a, &b| snap.entries[b].memory_size.cmp(&snap.entries[a].memory_size));
                let count = idxs.len();
                let total_bytes: u64 = idxs.iter().map(|&i| snap.entries[i].byte_size()).sum();
                let items: Vec<ObjectSummaryItem> = idxs
                    .into_iter()
                    .take(max_items_per_class.max(10))
                    .map(to_summary_item)
                    .collect();
                OmemTreeCategoryGroup {
                    class_name,
                    count,
                    total_bytes,
                    items,
                }
            })
            .collect();
        classes.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));
        let count: usize = classes.iter().map(|c| c.count).sum();
        let total_bytes: u64 = classes.iter().map(|c| c.total_bytes).sum();
        canonical_roots.push(OmemCanonicalRoot {
            root_name: (*rname).to_string(),
            description_zh: (*rdesc).to_string(),
            count,
            total_bytes,
            classes,
        });
    }

    orphan_indices.sort_by(|&a, &b| snap.entries[b].memory_size.cmp(&snap.entries[a].memory_size));
    let orphan_native_assets_count = orphan_indices.len();
    let orphan_native_assets: Vec<ObjectSummaryItem> = orphan_indices
        .into_iter()
        .take(150)
        .map(to_summary_item)
        .collect();

    serialized_files.sort_by(|a, b| {
        (b.incoming_refs_count > 0)
            .cmp(&(a.incoming_refs_count > 0))
            .then_with(|| b.bundle_name.starts_with("[AssetBundle]").cmp(&a.bundle_name.starts_with("[AssetBundle]")))
            .then_with(|| b.header_bytes.cmp(&a.header_bytes))
    });
    let serialized_files_count = serialized_files.len();

    ObjectMemoryDeepReport {
        canonical_roots,
        orphan_native_assets_count,
        orphan_native_assets_bytes,
        orphan_native_assets,
        serialized_files_count,
        serialized_files_bytes,
        serialized_files,
    }
}

pub fn inspect_object_memory_entry(
    snap: &ObjectMemorySnapshot,
    query_or_idx: &str,
) -> Result<ObjectMemoryEntryInspection> {
    let idx = snap
        .find_entry(query_or_idx)
        .ok_or_else(|| anyhow::anyhow!("No ObjectMemory entry matched '{query_or_idx}'"))?;

    let make_ref = |i: usize| -> ObjectMemoryRefNode {
        let e = &snap.entries[i];
        ObjectMemoryRefNode {
            index: e.index,
            instance_id: e.instance_id,
            name: e.name.clone(),
            class_name: e.class_name.clone(),
            kind: format!("{:?}", e.kind),
            reason: e.reason.label().to_string(),
            bytes: e.byte_size(),
        }
    };

    let mut referenced_by: Vec<ObjectMemoryRefNode> = snap.incoming_refs[idx]
        .iter()
        .copied()
        .map(make_ref)
        .collect();
    referenced_by.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    referenced_by.truncate(100);

    let mut references_to: Vec<ObjectMemoryRefNode> = snap.outgoing_refs[idx]
        .iter()
        .copied()
        .map(make_ref)
        .collect();
    references_to.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    references_to.truncate(100);

    let root_retention_chains: Vec<Vec<ObjectMemoryRefNode>> = snap
        .find_retention_paths(idx, 7, 8)
        .into_iter()
        .map(|chain| chain.into_iter().map(make_ref).collect())
        .collect();

    Ok(ObjectMemoryEntryInspection {
        node: make_ref(idx),
        referenced_by,
        references_to,
        root_retention_chains,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OmemSearchReport {
    pub total_matched: usize,
    pub total_matched_bytes: u64,
    pub offset: usize,
    pub limit: usize,
    pub items: Vec<ObjectSummaryItem>,
}

pub fn omem_entry_canonical_root_name(e: &crate::object_memory::ObjectMemoryEntry) -> &'static str {
    match e.kind {
        ObjectEntryKind::UnityObject => match e.reason {
            LoadedObjectReason::AssetReferenced
            | LoadedObjectReason::AssetReferencedByNativeCodeOnly
            | LoadedObjectReason::AssetDirtyInEditor => "Assets",
            LoadedObjectReason::SceneObject
            | LoadedObjectReason::SceneAssetReferenced
            | LoadedObjectReason::SceneAssetReferencedByNativeCodeOnly => "Scene Memory",
            LoadedObjectReason::MarkedDontSave => "Not Saved",
            LoadedObjectReason::BuiltinResources => "Builtin Resources",
            LoadedObjectReason::NotApplicable | LoadedObjectReason::Unknown(_) => "Other",
        },
        _ => "Other",
    }
}

/// Full-dataset paginated search across 100% of `.omem` entries (zero silent truncation!).
pub fn search_object_memory_entries(
    snap: &ObjectMemorySnapshot,
    query: Option<&str>,
    class_exact: Option<&str>,
    orphans_only: bool,
    offset: usize,
    limit: usize,
) -> OmemSearchReport {
    search_object_memory_entries_scoped(snap, query, class_exact, None, orphans_only, offset, limit)
}

pub fn search_object_memory_entries_scoped(
    snap: &ObjectMemorySnapshot,
    query: Option<&str>,
    class_exact: Option<&str>,
    root_filter: Option<&str>,
    orphans_only: bool,
    offset: usize,
    limit: usize,
) -> OmemSearchReport {
    let q_low = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let cls_low = class_exact
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let root_low = root_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let mut matched_indices = Vec::new();
    let mut total_matched_bytes = 0u64;

    for e in &snap.entries {
        if e.kind == ObjectEntryKind::GcRootReference && e.byte_size() == 0 {
            continue;
        }
        if let Some(ref rl) = root_low {
            if omem_entry_canonical_root_name(e).to_lowercase() != *rl {
                continue;
            }
        }
        if orphans_only {
            let is_orphan = e.kind == ObjectEntryKind::UnityObject
                && e.reason == LoadedObjectReason::AssetReferencedByNativeCodeOnly
                && snap.incoming_refs[e.index].is_empty()
                && e.byte_size() > 0;
            if !is_orphan {
                continue;
            }
        }
        if let Some(ref cl) = cls_low {
            if e.class_name.to_lowercase() != *cl {
                continue;
            }
        }
        if let Some(ref ql) = q_low {
            if !e.name.to_lowercase().contains(ql)
                && !e.class_name.to_lowercase().contains(ql)
                && !format!("{}", e.instance_id).contains(ql)
            {
                continue;
            }
        }
        total_matched_bytes = total_matched_bytes.saturating_add(e.byte_size());
        matched_indices.push(e.index);
    }

    matched_indices.sort_by(|&a, &b| snap.entries[b].memory_size.cmp(&snap.entries[a].memory_size));
    let total_matched = matched_indices.len();
    let lim = limit.clamp(1, 2000);
    let items: Vec<ObjectSummaryItem> = matched_indices
        .into_iter()
        .skip(offset)
        .take(lim)
        .map(|idx| {
            let e = &snap.entries[idx];
            ObjectSummaryItem {
                index: e.index,
                instance_id: e.instance_id,
                name: e.name.clone(),
                class_name: e.class_name.clone(),
                bytes: e.byte_size(),
                reason: e.reason.label().to_string(),
                referenced_by_count: snap.incoming_refs[idx].len(),
                sample_retainer: snap.incoming_refs[idx]
                    .first()
                    .map(|&p| snap.format_entry_short(p)),
            }
        })
        .collect();

    OmemSearchReport {
        total_matched,
        total_matched_bytes,
        offset,
        limit: lim,
        items,
    }
}
