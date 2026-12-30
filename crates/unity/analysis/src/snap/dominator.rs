use crate::crawler::ObjectGraph;
use crate::snapshot::RawSnapshotData;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// Filter rule matching `MemorySnapshotAnalyzer`'s `ignorebackref` command:
/// allows severing specific `(from_node, to_node)` or `(type_pattern, field_name)` references
/// when computing dominators and backtraces to isolate multiple leaks!
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IgnoredBackref {
    NodePair { from_node: usize, to_node: usize },
    FieldPattern { type_contains: String, field_name: String },
}

impl IgnoredBackref {
    pub fn matches_edge(
        &self,
        from_node: usize,
        to_node: usize,
        edge_label: &str,
        graph: &ObjectGraph,
        raw: &RawSnapshotData,
    ) -> bool {
        match self {
            IgnoredBackref::NodePair {
                from_node: f,
                to_node: t,
            } => *f == from_node && *t == to_node,
            IgnoredBackref::FieldPattern {
                type_contains,
                field_name,
            } => {
                if edge_label != field_name && !edge_label.ends_with(&format!(".{field_name}")) {
                    return false;
                }
                let src_type = graph.node_type_label(from_node, raw);
                src_type.contains(type_contains)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DominatorNodeSummary {
    pub node_id: usize,
    pub name: String,
    pub type_name: String,
    pub shallow_size: u64,
    pub retained_size: u64,
    pub dominated_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TypeRetainedSummary {
    pub type_name: String,
    pub instance_count: usize,
    pub shallow_size: u64,
    pub retained_size: u64,
}

/// Cooper-Harvey-Kennedy iterative fast dominator tree over the unified object graph.
pub struct DominatorTree {
    /// Immediate dominator `idom[node_id]`, `None` if unreachable or `virtual_root_id`.
    pub idom: Vec<Option<usize>>,
    /// Children in the dominator tree, sorted descending by `retained_size`.
    pub children: Vec<Vec<usize>>,
    /// Inclusive retained size in bytes for each node.
    pub retained_sizes: Vec<u64>,
    /// Number of transitive nodes dominated by each node (including itself).
    pub dominated_counts: Vec<usize>,
}

impl DominatorTree {
    pub fn compute(
        graph: &ObjectGraph,
        raw: &RawSnapshotData,
        ignored: &[IgnoredBackref],
    ) -> Self {
        let n = graph.nodes.len();
        let root = graph.virtual_root_id;

        // 1. Compute Reverse Postorder (RPO) from `root` respecting `ignored` edges
        let mut visited = vec![false; n];
        let mut postorder: Vec<usize> = Vec::with_capacity(n);
        let mut stack: Vec<(usize, usize)> = vec![(root, 0)];
        visited[root] = true;

        while let Some((u, idx)) = stack.last_mut() {
            let cur = *u;
            if *idx < graph.nodes[cur].outgoing.len() {
                let edge = &graph.nodes[cur].outgoing[*idx];
                *idx += 1;
                if !ignored.is_empty() && is_edge_ignored(cur, edge.target, &edge.kind.display_label(), ignored, graph, raw)
                {
                    continue;
                }
                if !visited[edge.target] {
                    visited[edge.target] = true;
                    stack.push((edge.target, 0));
                }
            } else {
                postorder.push(cur);
                stack.pop();
            }
        }

        let rpo_len = postorder.len();
        let mut rpo: Vec<usize> = postorder;
        rpo.reverse(); // rpo[0] == root

        let mut node_to_rpo = vec![usize::MAX; n];
        for (rpo_idx, &nid) in rpo.iter().enumerate() {
            node_to_rpo[nid] = rpo_idx;
        }

        // Precompute filtered predecessors in RPO space
        let mut rpo_preds: Vec<Vec<usize>> = vec![Vec::new(); rpo_len];
        for (rpo_u, &u) in rpo.iter().enumerate() {
            for edge in &graph.nodes[u].outgoing {
                let v = edge.target;
                let rpo_v = node_to_rpo[v];
                if rpo_v == usize::MAX {
                    continue;
                }
                if !ignored.is_empty() && is_edge_ignored(u, v, &edge.kind.display_label(), ignored, graph, raw) {
                    continue;
                }
                rpo_preds[rpo_v].push(rpo_u);
            }
        }

        // 2. Cooper-Harvey-Kennedy iterative solver in RPO index space
        const UNDEF: usize = usize::MAX;
        let mut doms = vec![UNDEF; rpo_len];
        if rpo_len > 0 {
            doms[0] = 0;
        }

        let intersect = |mut b1: usize, mut b2: usize, doms: &[usize]| -> usize {
            while b1 != b2 {
                while b1 > b2 {
                    b1 = doms[b1];
                }
                while b2 > b1 {
                    b2 = doms[b2];
                }
            }
            b1
        };

        let mut changed = true;
        while changed {
            changed = false;
            for b in 1..rpo_len {
                let mut new_idom = UNDEF;
                for &p in &rpo_preds[b] {
                    if doms[p] != UNDEF {
                        if new_idom == UNDEF {
                            new_idom = p;
                        } else {
                            new_idom = intersect(p, new_idom, &doms);
                        }
                    }
                }
                if new_idom != UNDEF && doms[b] != new_idom {
                    doms[b] = new_idom;
                    changed = true;
                }
            }
        }

        // 3. Map back to node IDs & accumulate retained sizes bottom-up (reverse RPO = postorder!)
        let mut idom: Vec<Option<usize>> = vec![None; n];
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut retained_sizes: Vec<u64> = graph.nodes.iter().map(|nd| nd.shallow_size).collect();
        let mut dominated_counts: Vec<usize> = vec![1; n];

        for b in (1..rpo_len).rev() {
            let u = rpo[b];
            let p_rpo = doms[b];
            if p_rpo != UNDEF {
                let parent = rpo[p_rpo];
                idom[u] = Some(parent);
                children[parent].push(u);
                retained_sizes[parent] = retained_sizes[parent].saturating_add(retained_sizes[u]);
                dominated_counts[parent] += dominated_counts[u];
            }
        }

        // Sort children of every node descending by retained_size
        for ch in &mut children {
            ch.sort_by(|&a, &b| retained_sizes[b].cmp(&retained_sizes[a]));
        }

        Self {
            idom,
            children,
            retained_sizes,
            dominated_counts,
        }
    }

    pub fn top_dominators(
        &self,
        graph: &ObjectGraph,
        raw: &RawSnapshotData,
        limit: usize,
    ) -> Vec<DominatorNodeSummary> {
        let mut items: Vec<DominatorNodeSummary> = Vec::new();
        for (nid, node) in graph.nodes.iter().enumerate() {
            if nid == graph.virtual_root_id || self.idom[nid].is_none() {
                continue;
            }
            items.push(DominatorNodeSummary {
                node_id: nid,
                name: graph.node_display_name(nid, raw),
                type_name: graph.node_type_label(nid, raw),
                shallow_size: node.shallow_size,
                retained_size: self.retained_sizes[nid],
                dominated_count: self.dominated_counts[nid],
            });
        }
        items.sort_by(|a, b| b.retained_size.cmp(&a.retained_size));
        items.truncate(limit);
        items
    }

    /// Aggregates shallow and non-overlapping retained sizes per type (only adding a node's retained size
    /// to its type if none of its dominator ancestors already have the exact same type!).
    pub fn summarize_by_type(
        &self,
        graph: &ObjectGraph,
        raw: &RawSnapshotData,
    ) -> Vec<TypeRetainedSummary> {
        let mut map: FxHashMap<String, TypeRetainedSummary> = FxHashMap::default();

        for (nid, node) in graph.nodes.iter().enumerate() {
            if nid == graph.virtual_root_id || self.idom[nid].is_none() {
                continue;
            }
            if node.shallow_size == 0 && self.retained_sizes[nid] == 0 {
                continue;
            }
            let tname = graph.node_type_label(nid, raw);
            let mut same_type_ancestor = false;
            let mut cur = self.idom[nid];
            let mut seen_guard = FxHashSet::default();
            while let Some(anc) = cur {
                if !seen_guard.insert(anc) {
                    break;
                }
                if graph.node_type_label(anc, raw) == tname {
                    same_type_ancestor = true;
                    break;
                }
                cur = self.idom[anc];
            }

            let entry = map.entry(tname.clone()).or_insert(TypeRetainedSummary {
                type_name: tname,
                instance_count: 0,
                shallow_size: 0,
                retained_size: 0,
            });
            entry.instance_count += 1;
            entry.shallow_size = entry.shallow_size.saturating_add(node.shallow_size);
            if !same_type_ancestor {
                entry.retained_size = entry.retained_size.saturating_add(self.retained_sizes[nid]);
            }
        }

        let mut list: Vec<TypeRetainedSummary> = map.into_values().collect();
        list.sort_by(|a, b| b.retained_size.cmp(&a.retained_size));
        list
    }
}

pub fn is_edge_ignored(
    from_node: usize,
    to_node: usize,
    edge_label: &str,
    ignored: &[IgnoredBackref],
    graph: &ObjectGraph,
    raw: &RawSnapshotData,
) -> bool {
    ignored
        .iter()
        .any(|rule| rule.matches_edge(from_node, to_node, edge_label, graph, raw))
}
