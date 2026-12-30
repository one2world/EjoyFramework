//! Snapshot-only projection. Never alter the graph used for dominators or scoring.
use anyhow::{ensure, Result};
use serde::Serialize;
use std::collections::HashMap;
use unity_analysis::{
    crawler::{EdgeKind, NodeKind},
    AnalyzedSnapshot,
};
use unity_snap_format::ObjectFlags;

#[derive(Serialize)]
struct Shell {
    id: usize,
    bytes: u64,
}
#[derive(Serialize)]
struct Object {
    id: usize,
    bytes: u64,
    name: String,
    native: Option<u64>,
    shells: Vec<Shell>,
}

#[derive(Serialize, Default)]
pub(super) struct Row {
    parent: Option<usize>,
    kind: &'static str,
    label: String,
    objects: Vec<Object>,
    self_bytes: u64,
    total: u64,
    count: usize,
}

#[derive(Default)]
struct Tree {
    rows: Vec<Row>,
    keys: HashMap<(usize, &'static str, String), usize>,
}
impl Tree {
    fn row(&mut self, parent: usize, kind: &'static str, label: String) -> usize {
        *self
            .keys
            .entry((parent, kind, label.clone()))
            .or_insert_with(|| {
                let id = self.rows.len();
                self.rows.push(Row {
                    parent: (id != 0).then_some(parent),
                    label,
                    kind,
                    ..Default::default()
                });
                id
            })
    }
    fn finish(mut self) -> Result<Vec<Row>> {
        // Parents always precede children. No recursive traversal or path strings.
        for i in (0..self.rows.len()).rev() {
            let r = &mut self.rows[i];
            r.self_bytes = r
                .objects
                .iter()
                .try_fold(0u64, |sum, o| sum.checked_add(o.bytes))
                .ok_or_else(|| anyhow::anyhow!("snapshot size overflow"))?;
            r.total = r
                .total
                .checked_add(r.self_bytes)
                .ok_or_else(|| anyhow::anyhow!("snapshot size overflow"))?;
            r.count += r.objects.len();
            let (bytes, count) = (r.total, r.count);
            if let Some(p) = r.parent {
                let parent = &mut self.rows[p];
                parent.total = parent
                    .total
                    .checked_add(bytes)
                    .ok_or_else(|| anyhow::anyhow!("snapshot size overflow"))?;
                parent.count += count;
            }
        }
        Ok(self.rows)
    }
}

fn observed(k: &EdgeKind) -> bool {
    matches!(
        k,
        EdgeKind::Field(_)
            | EdgeKind::ArrayElement(_)
            | EdgeKind::StaticField(_)
            | EdgeKind::GcHandle
            | EdgeKind::NativeConnection
    )
}

/// Iterative Kosaraju (no stack overflow if a capture contains a deep graph).
fn components(outgoing: &[Vec<usize>], incoming: &[Vec<usize>]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let n = outgoing.len();
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    for root in 0..n {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        let mut stack = vec![(root, 0)];
        while let Some((v, edge)) = stack.last_mut() {
            if let Some(&w) = outgoing[*v].get(*edge) {
                *edge += 1;
                if !seen[w] {
                    seen[w] = true;
                    stack.push((w, 0));
                }
            } else {
                order.push(*v);
                stack.pop();
            }
        }
    }
    let mut index = vec![usize::MAX; n];
    let mut groups = Vec::new();
    for v in order.into_iter().rev() {
        if index[v] != usize::MAX {
            continue;
        }
        let id = groups.len();
        index[v] = id;
        let mut members = Vec::new();
        let mut stack = vec![v];
        while let Some(w) = stack.pop() {
            members.push(w);
            for &p in &incoming[w] {
                if index[p] == usize::MAX {
                    index[p] = id;
                    stack.push(p);
                }
            }
        }
        members.sort_unstable();
        groups.push(members);
    }
    (index, groups)
}

// Kosaraju emits components in topological order. As in OMEM, ties go to the
// predecessor with the smallest original node ID, independent of edge order.
fn paths(out: &[Vec<usize>]) -> (Vec<Vec<usize>>, Vec<Option<usize>>) {
    let mut incoming = vec![vec![]; out.len()];
    for (i, edges) in out.iter().enumerate() {
        for &to in edges {
            incoming[to].push(i);
        }
    }
    let (index, groups) = components(out, &incoming);
    let mut parent = vec![None::<usize>; groups.len()];
    let mut depth = vec![0usize; groups.len()];
    for (c, g) in groups.iter().enumerate() {
        for &id in g {
            for &to in &out[id] {
                let next = index[to];
                if c == next {
                    continue;
                }
                let d = depth[c] + 1;
                if d > depth[next]
                    || (d == depth[next] && parent[next].is_none_or(|p| g[0] < groups[p][0]))
                {
                    parent[next] = Some(c);
                    depth[next] = d;
                }
            }
        }
    }
    (groups, parent)
}

// Resolve each shell once from pointer/handle evidence. Reject conflicting
// claims, including duplicate addresses, rather than trusting the last link.
fn identities(s: &AnalyzedSnapshot) -> Vec<usize> {
    let g = &s.graph;
    let mut owner: Vec<usize> = (0..g.nodes.len()).collect();
    let mut addresses = HashMap::new();
    let mut handles = HashMap::new();
    for n in &s.raw.native_objects {
        let id = g.native_to_node[n.index];
        if n.address != 0 {
            addresses
                .entry(n.address)
                .and_modify(|v| *v = usize::MAX)
                .or_insert(id);
        }
        if let Some(&addr) = n.gc_handle_index.and_then(|i| s.raw.gc_handles.get(i)) {
            if addr != 0 {
                handles
                    .entry(addr)
                    .and_modify(|v| *v = usize::MAX)
                    .or_insert(id);
            }
        }
    }
    for m in &g.managed_objects {
        let Some(n) = m.native_object_index else {
            continue;
        };
        let native = g.native_to_node[n];
        let ptr = m
            .cached_ptr
            .filter(|&v| v != 0)
            .and_then(|v| addresses.get(&v));
        let handle = handles.get(&m.address);
        if (ptr.is_some() || handle.is_some())
            && ptr.into_iter().chain(handle).all(|&id| id == native)
        {
            owner[g.managed_to_node[m.index]] = native;
        }
    }
    owner
}

fn project(nodes: &[unity_analysis::crawler::GraphNode], owner: &[usize]) -> Vec<Vec<usize>> {
    let mut out = vec![vec![]; nodes.len()];
    for n in nodes {
        for e in &n.outgoing {
            let (from, to) = (owner[n.id], owner[e.target]);
            if observed(&e.kind) && (from != to || n.id == e.target) {
                out[from].push(to);
            }
        }
    }
    for v in &mut out {
        v.sort_unstable();
        v.dedup();
    }
    out
}

fn source(s: &AnalyzedSnapshot, g: &[usize], cycle: bool) -> &'static str {
    for &id in g {
        if let NodeKind::NativeObject { native_index } = s.graph.nodes[id].kind {
            if s.raw.native_objects[native_index].flags.intersects(
                ObjectFlags::IS_MANAGER
                    | ObjectFlags::IS_ROOT
                    | ObjectFlags::IS_DONT_DESTROY_ON_LOAD,
            ) {
                return "nativeRoots";
            }
        }
    }
    if cycle {
        return "unrooted";
    }
    match s.graph.nodes[g[0]].kind {
        NodeKind::GcHandle { handle_index } if handle_index < s.raw.gc_handles.len() => "handles",
        NodeKind::GcHandle { .. } => "managedRoots",
        NodeKind::StaticType { .. } => "statics",
        NodeKind::NativeObject { .. } => "noIncoming",
        _ => "unresolved",
    }
}

pub(super) fn build(s: &AnalyzedSnapshot) -> Result<Vec<Row>> {
    let graph = &s.graph;
    let owner = identities(s);
    let out = project(&graph.nodes, &owner);
    let mut shells: HashMap<usize, Vec<Shell>> = HashMap::new();
    let mut merged = 0;
    for (id, &body) in owner.iter().enumerate() {
        if id != body {
            shells.entry(body).or_default().push(Shell {
                id,
                bytes: graph.nodes[id].shallow_size,
            });
            merged += 1;
        }
    }
    let (groups, parents) = paths(&out);
    let mut anchors = vec![0; groups.len()];
    let mut tree = Tree::default();
    tree.row(0, "root", "Root".into());
    for (c, g) in groups.iter().enumerate() {
        let first = g[0];
        if owner[first] != first {
            continue;
        }
        let kind = graph.nodes[first].kind;
        // NativeRoot and VirtualRoot include fallback links added for reachability.
        // Do not infer an owner from these or the two opposite shell links.
        if matches!(kind, NodeKind::VirtualRoot | NodeKind::NativeRoot { .. }) {
            continue;
        }
        let cycle = g.len() > 1 || out[first].contains(&first);
        let mut p = if let Some(prev) = parents[c] {
            anchors[prev]
        } else {
            let group = source(s, g, cycle);
            tree.row(0, group, String::new())
        };
        if matches!(kind, NodeKind::GcHandle { .. }) {
            anchors[c] = p;
            continue;
        }
        if matches!(kind, NodeKind::StaticType { .. }) {
            anchors[c] = tree.row(p, "static", graph.node_type_label(first, &s.raw));
            continue;
        }
        if cycle {
            // A separate anchor per SCC prevents joining unrelated cycles.
            p = tree.row(p, "cycle", format!("#{} ({})", first, g.len()));
            anchors[c] = p;
        }
        for &id in g {
            let n = &graph.nodes[id];
            let native = matches!(n.kind, NodeKind::NativeObject { .. }).then_some(n.shallow_size);
            let parts = shells.remove(&id).unwrap_or_default();
            let bytes = parts
                .iter()
                .try_fold(n.shallow_size, |x, m| x.checked_add(m.bytes))
                .ok_or_else(|| anyhow::anyhow!("object size overflow"))?;
            let name = graph.node_display_name(id, &s.raw);
            let mut row = if let NodeKind::NativeObject { native_index } = n.kind {
                let label = if parts.is_empty() {
                    s.raw
                        .native_types
                        .get(s.raw.native_objects[native_index].native_type_index)
                        .map(|t| t.name.clone())
                        .unwrap_or_else(|| "UnknownNativeType".into())
                } else {
                    graph.unity_object_class_label(id, &s.raw).unwrap()
                };
                tree.row(p, "native", label)
            } else {
                tree.row(p, "managed", graph.node_type_label(id, &s.raw))
            };
            if tree.rows[p].kind == "noIncoming" {
                row = tree.row(row, "instance", format!("#{id} {name}"));
            }
            tree.rows[row].objects.push(Object {
                id,
                bytes,
                name,
                native,
                shells: parts,
            });
            if !cycle {
                anchors[c] = row;
            }
        }
    }
    let rows = tree.finish()?;
    ensure!(
        rows[0].count + merged == s.raw.native_objects.len() + graph.managed_objects.len(),
        "incomplete reference rollup"
    );
    let expected: u128 = graph
        .native_to_node
        .iter()
        .chain(&graph.managed_to_node)
        .map(|&id| graph.nodes[id].shallow_size as u128)
        .sum();
    ensure!(
        rows[0].total as u128 == expected,
        "snapshot shallow sum mismatch"
    );
    Ok(rows)
}

// Preserve the original immediate dominator edges. Aggregate disjoint siblings
// by type, retaining all real node IDs even beyond the treemap display depth.
pub(super) fn dominators(s: &AnalyzedSnapshot) -> Result<Vec<Row>> {
    let mut tree = Tree::default();
    let mut stack = vec![(s.graph.virtual_root_id, 0)];
    tree.row(0, "root", "Root".into());
    while let Some((id, parent)) = stack.pop() {
        for &child in &s.dominator.children[id] {
            let n = &s.graph.nodes[child];
            let kind = match n.kind {
                NodeKind::NativeObject { .. } => "native",
                NodeKind::ManagedObject { .. } => "managed",
                NodeKind::NativeRoot { .. } => "nativeRoot",
                NodeKind::StaticType { .. } => "static",
                NodeKind::GcHandle { .. } => "handles",
                NodeKind::VirtualRoot => continue,
            };
            let row = tree.row(parent, kind, s.graph.node_type_label(child, &s.raw));
            if matches!(kind, "native" | "managed") {
                tree.rows[row].objects.push(Object {
                    id: child,
                    name: s.graph.node_display_name(child, &s.raw),
                    bytes: n.shallow_size,
                    native: None,
                    shells: vec![],
                });
            }
            stack.push((child, row));
        }
    }
    let rows = tree.finish()?;
    ensure!(
        rows[0].total == s.dominator.retained_sizes[s.graph.virtual_root_id],
        "dominator total mismatch"
    );
    Ok(rows)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn condensation_and_ties() {
        let (g, p) = paths(&[
            vec![2, 1, 3],
            vec![3],
            vec![3],
            vec![4],
            vec![3, 5],
            vec![],
            vec![6],
        ]);
        let at = |id| g.iter().position(|v| v.contains(&id)).unwrap();
        assert_eq!(at(3), at(4));
        assert_eq!(p[at(3)], Some(at(1)));
        assert_eq!(p[at(5)], Some(at(3)));
        assert_eq!(p[at(6)], None);
        assert!(
            !observed(&EdgeKind::Root)
                && !observed(&EdgeKind::ManagedToNativeShell)
                && !observed(&EdgeKind::NativeToManagedShell)
        );
    }
    #[test]
    fn long_chain() {
        let mut out: Vec<_> = (1..50000).map(|i| vec![i]).collect();
        out.push(vec![]);
        let (g, p) = paths(&out);
        assert_eq!(g.len(), 50000);
        assert_eq!(p[49999], Some(49998));
    }

    #[test]
    fn pair_conserves_bytes_and_inherits_both_sides() {
        let s = AnalyzedSnapshot::from_bytes(
            "pair",
            unity_snap_format::build_synthetic_unity_snapshot(true),
        )
        .unwrap();
        let rows = build(&s).unwrap();
        assert_eq!(
            dominators(&s).unwrap()[0].total,
            s.dominator.retained_sizes[s.graph.virtual_root_id]
        );
        let objects: Vec<_> = rows.iter().flat_map(|n| &n.objects).collect();
        let pair = objects.iter().find(|o| !o.shells.is_empty()).unwrap();
        let body = pair.id;
        let shell = pair.shells[0].id;
        let nodes = &s.graph.nodes;
        assert_eq!(pair.native, Some(nodes[body].shallow_size));
        assert_eq!(
            pair.bytes,
            nodes[body].shallow_size + nodes[shell].shallow_size
        );
        assert!(!objects.iter().any(|o| o.id == shell));
        assert!(objects.iter().any(|o| o.native.is_none()));
        let mut edges = nodes.clone();
        for n in &mut edges {
            n.outgoing.clear();
        }
        let others: Vec<_> = objects
            .iter()
            .filter(|o| o.id != body)
            .map(|o| o.id)
            .take(4)
            .collect();
        for (a, b) in [
            (others[0], shell),
            (others[1], body),
            (body, others[2]),
            (shell, others[3]),
            (shell, body),
        ] {
            edges[a].outgoing.push(unity_analysis::crawler::GraphEdge {
                target: b,
                kind: EdgeKind::Field("test".into()),
            });
        }
        let out = project(&edges, &identities(&s));
        assert_eq!(out[others[0]], vec![body]);
        assert_eq!(out[others[1]], vec![body]);
        assert!(out[shell].is_empty());
        let mut expected = others[2..].to_vec();
        expected.sort_unstable();
        assert_eq!(out[body], expected);
        assert_eq!(
            rows[0].total,
            nodes.iter().map(|n| n.shallow_size).sum::<u64>()
        );
    }
}
