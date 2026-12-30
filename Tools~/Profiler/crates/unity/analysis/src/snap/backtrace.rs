use crate::crawler::{NodeKind, ObjectGraph};
use crate::dominator::{is_edge_ignored, DominatorTree, IgnoredBackref};
use crate::snapshot::RawSnapshotData;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PathStep {
    pub node_id: usize,
    pub node_name: String,
    pub type_name: String,
    pub edge_to_next: Option<String>,
    pub shallow_size: u64,
    pub retained_size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PredecessorTreeNode {
    pub node_id: usize,
    pub display: String,
    pub via_edge: String,
    pub is_root: bool,
    pub cycle_or_truncated: bool,
    pub predecessors: Vec<PredecessorTreeNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BacktraceReport {
    pub target_node_id: usize,
    pub target_name: String,
    pub shortest_path_from_root: Vec<PathStep>,
    /// Dominator chain from `<RootSet>` down to `target_node_id` (`'lifelines` — severing any link on this chain frees or isolates the target!).
    pub lifeline_dominators: Vec<PathStep>,
    pub predecessor_tree: PredecessorTreeNode,
}

impl BacktraceReport {
    pub fn compute(
        target_node_id: usize,
        max_depth: usize,
        group_statics: bool,
        graph: &ObjectGraph,
        dom: &DominatorTree,
        raw: &RawSnapshotData,
        ignored: &[IgnoredBackref],
    ) -> Option<Self> {
        if target_node_id >= graph.nodes.len() {
            return None;
        }
        let shortest_path_from_root =
            shortest_root_path(target_node_id, graph, dom, raw, ignored);
        let lifeline_dominators = build_lifeline_chain(target_node_id, graph, dom, raw);

        let mut path_seen = FxHashSet::default();
        path_seen.insert(target_node_id);
        let predecessor_tree = build_pred_tree(
            target_node_id,
            "<target>".to_string(),
            0,
            max_depth,
            group_statics,
            &mut path_seen,
            graph,
            raw,
            ignored,
        );

        Some(Self {
            target_node_id,
            target_name: graph.node_display_name(target_node_id, raw),
            shortest_path_from_root,
            lifeline_dominators,
            predecessor_tree,
        })
    }
}

pub fn shortest_root_path(
    target: usize,
    graph: &ObjectGraph,
    dom: &DominatorTree,
    raw: &RawSnapshotData,
    ignored: &[IgnoredBackref],
) -> Vec<PathStep> {
    let parents = root_parents(graph, raw, ignored, Some(target));
    path_from_parents(target, graph, dom, raw, &parents)
}

// Store edge indices so labels are allocated only for paths we actually display.
pub(crate) fn root_parents(
    graph: &ObjectGraph,
    raw: &RawSnapshotData,
    ignored: &[IgnoredBackref],
    stop: Option<usize>,
) -> Vec<Option<(usize, usize)>> {
    let root = graph.virtual_root_id;
    let mut prev = vec![None; graph.nodes.len()];
    let mut queue = VecDeque::from([root]);
    while let Some(u) = queue.pop_front() {
        if Some(u) == stop {
            break;
        }
        for (idx, edge) in graph.nodes[u].outgoing.iter().enumerate() {
            let v = edge.target;
            if v == root || prev[v].is_some() {
                continue;
            }
            if !ignored.is_empty() && is_edge_ignored(u, v, &edge.kind.display_label(), ignored, graph, raw) {
                continue;
            }
            prev[v] = Some((u, idx));
            queue.push_back(v);
        }
    }
    prev
}

pub(crate) fn path_from_parents(
    target: usize,
    graph: &ObjectGraph,
    dom: &DominatorTree,
    raw: &RawSnapshotData,
    prev: &[Option<(usize, usize)>],
) -> Vec<PathStep> {
    let root = graph.virtual_root_id;
    if target != root && prev[target].is_none() {
        return Vec::new();
    }

    let mut rev_chain: Vec<(usize, Option<String>)> = Vec::new();
    let mut cur = target;
    let mut next_edge: Option<String> = None;
    loop {
        rev_chain.push((cur, next_edge.take()));
        if cur == root {
            break;
        }
        let Some((p, idx)) = prev[cur] else {
            break;
        };
        next_edge = Some(graph.nodes[p].outgoing[idx].kind.display_label());
        cur = p;
    }
    rev_chain.reverse();

    rev_chain
        .into_iter()
        .map(|(nid, edge_to_next)| PathStep {
            node_id: nid,
            node_name: graph.node_display_name(nid, raw),
            type_name: graph.node_type_label(nid, raw),
            edge_to_next,
            shallow_size: graph.nodes[nid].shallow_size,
            retained_size: dom.retained_sizes[nid],
        })
        .collect()
}

fn build_lifeline_chain(
    target: usize,
    graph: &ObjectGraph,
    dom: &DominatorTree,
    raw: &RawSnapshotData,
) -> Vec<PathStep> {
    let mut chain = Vec::new();
    let mut cur = Some(target);
    let mut guard = FxHashSet::default();

    while let Some(nid) = cur {
        if !guard.insert(nid) {
            break;
        }
        let parent = dom.idom[nid];
        let edge_lbl = parent.and_then(|p| {
            graph.nodes[p]
                .outgoing
                .iter()
                .find(|e| e.target == nid)
                .map(|e| e.kind.display_label())
                .or_else(|| Some("dominates".to_string()))
        });
        chain.push((nid, edge_lbl));
        cur = parent;
    }
    chain.reverse();

    let mut steps = Vec::with_capacity(chain.len());
    for i in 0..chain.len() {
        let nid = chain[i].0;
        let edge_to_next = chain.get(i + 1).and_then(|(_, e)| e.clone());
        steps.push(PathStep {
            node_id: nid,
            node_name: graph.node_display_name(nid, raw),
            type_name: graph.node_type_label(nid, raw),
            edge_to_next,
            shallow_size: graph.nodes[nid].shallow_size,
            retained_size: dom.retained_sizes[nid],
        });
    }
    steps
}

#[allow(clippy::too_many_arguments)]
fn build_pred_tree(
    node_id: usize,
    via_edge: String,
    depth: usize,
    max_depth: usize,
    group_statics: bool,
    path_seen: &mut FxHashSet<usize>,
    graph: &ObjectGraph,
    raw: &RawSnapshotData,
    ignored: &[IgnoredBackref],
) -> PredecessorTreeNode {
    let is_root = matches!(
        graph.nodes[node_id].kind,
        NodeKind::VirtualRoot
            | NodeKind::GcHandle { .. }
            | NodeKind::StaticType { .. }
            | NodeKind::NativeRoot { .. }
    );
    let display = if group_statics && matches!(graph.nodes[node_id].kind, NodeKind::StaticType { .. })
    {
        "Static Vars (Grouped)".to_string()
    } else {
        graph.node_display_name(node_id, raw)
    };

    if is_root || depth >= max_depth {
        return PredecessorTreeNode {
            node_id,
            display,
            via_edge,
            is_root,
            cycle_or_truncated: !is_root && !graph.nodes[node_id].incoming.is_empty(),
            predecessors: Vec::new(),
        };
    }

    let mut predecessors = Vec::new();
    for rev in &graph.nodes[node_id].incoming {
        let lbl = rev.kind.display_label();
        if is_edge_ignored(rev.source, node_id, &lbl, ignored, graph, raw) {
            continue;
        }
        if rev.source == graph.virtual_root_id {
            continue;
        }
        if path_seen.contains(&rev.source) {
            predecessors.push(PredecessorTreeNode {
                node_id: rev.source,
                display: format!("{} (cycle)", graph.node_display_name(rev.source, raw)),
                via_edge: lbl,
                is_root: false,
                cycle_or_truncated: true,
                predecessors: Vec::new(),
            });
            continue;
        }
        path_seen.insert(rev.source);
        predecessors.push(build_pred_tree(
            rev.source,
            lbl,
            depth + 1,
            max_depth,
            group_statics,
            path_seen,
            graph,
            raw,
            ignored,
        ));
        path_seen.remove(&rev.source);
        if predecessors.len() >= 12 {
            break;
        }
    }

    PredecessorTreeNode {
        node_id,
        display,
        via_edge,
        is_root,
        cycle_or_truncated: false,
        predecessors,
    }
}
