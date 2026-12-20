//! Complete .omem views. A reference branch is a representative, not ownership.
use super::object_memory::{LoadedObjectReason, ObjectEntryKind, ObjectMemoryEntry, ObjectMemorySnapshot};
use crate::snap_deep::omem_entry_canonical_root_name;
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::collections::{BinaryHeap, HashMap};
use std::cmp::Reverse;

const ROOTS: [&str; 5] = ["Assets", "Scene Memory", "Not Saved", "Builtin Resources", "Other"];
#[derive(Clone, Copy)]
pub enum TreeKind { Category, References }

#[derive(Clone, Debug, Serialize)]
pub struct ObjectRow {
    pub index: usize,
    // Never convert a signed 64-bit identifier through a JS Number.
    pub instance_id: Option<String>,
    pub name: String,
    pub class_name: String,
    pub bytes: u64,
    pub referenced_by_count: usize,
    pub reason: String,
    pub kind: &'static str,
    pub orphan_candidate: bool,
}

fn entry_kind(e: &ObjectMemoryEntry) -> &'static str {
    match e.kind {
        ObjectEntryKind::UnityObject => "unity_object",
        ObjectEntryKind::GcRootReference => "gc_root_reference",
        ObjectEntryKind::NativeSubsystemAllocation => "native_subsystem_allocation",
        ObjectEntryKind::RuntimeSummary => "runtime_summary",
    }
}
fn included(e: &ObjectMemoryEntry) -> bool {
    e.kind != ObjectEntryKind::GcRootReference || e.byte_size() != 0
}
fn class(e: &ObjectMemoryEntry) -> &str {
    if !e.class_name.is_empty() { &e.class_name } else if e.kind == ObjectEntryKind::RuntimeSummary { "RuntimeSummary" } else { "Object" }
}
fn object_label(e: &ObjectMemoryEntry) -> String {
    if e.name.is_empty() { class(e).to_owned() } else { e.name.clone() }
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct NodeData {
    pub count: usize,
    pub self_bytes: u64,
    pub child_bytes: u64,
    pub total_bytes: u64,
    pub self_objects: Vec<usize>,
}
#[derive(Debug, Serialize)]
pub struct TreeNode {
    pub id: usize,
    pub parent_id: Option<usize>,
    pub label: String,
    pub kind: &'static str,
    #[serde(flatten)]
    pub data: NodeData,
    #[serde(skip)]
    key: String,
}
#[derive(Debug, Serialize)]
pub struct Tree {
    pub nodes: Vec<TreeNode>,
    pub objects: Vec<ObjectRow>,
    pub accounting: &'static str,
}

fn add(a: u64, b: u64) -> Result<u64> { a.checked_add(b).ok_or_else(|| anyhow!("Object Memory byte total overflow")) }

struct TreeBuilder {
    nodes: Vec<TreeNode>,
    lookup: HashMap<(usize, String), usize>,
}
impl TreeBuilder {
    fn new() -> Self {
        Self { nodes: vec![TreeNode { id: 0, parent_id: None, label: "Root".into(), kind: "root", data: NodeData::default(), key: String::new() }], lookup: HashMap::new() }
    }
    fn node(&mut self, parent: usize, key: String, label: String, kind: &'static str) -> usize {
        *self.lookup.entry((parent, key.clone())).or_insert_with(|| {
            let id = self.nodes.len();
            self.nodes.push(TreeNode { id, parent_id: Some(parent), label, kind, data: NodeData::default(), key });
            id
        })
    }
    fn own(&mut self, id: usize, e: &ObjectMemoryEntry) -> Result<()> {
        if included(e) {
            let d = &mut self.nodes[id].data;
            d.self_bytes = add(d.self_bytes, e.byte_size())?;
            d.self_objects.push(e.index);
            d.count += 1;
        }
        Ok(())
    }
    fn finish(mut self) -> Result<Vec<TreeNode>> {
        // Parent IDs always precede their children, including when two paths merge.
        for i in (0..self.nodes.len()).rev() {
            let d = &mut self.nodes[i].data;
            d.total_bytes = add(d.self_bytes, d.child_bytes)?;
            let (count, bytes) = (d.count, d.total_bytes);
            if let Some(p) = self.nodes[i].parent_id {
                let pd = &mut self.nodes[p].data;
                pd.child_bytes = add(pd.child_bytes, bytes)?;
                pd.count += count;
            }
        }
        Ok(self.nodes)
    }
}

fn category_tree(snap: &ObjectMemorySnapshot, out: &mut TreeBuilder) -> Result<()> {
    let roots: HashMap<_, _> = ROOTS.into_iter().map(|r| (r, out.node(0, format!("cat:{r}"), r.into(), "category"))).collect();
    for e in snap.entries.iter().filter(|e| included(e)) {
        let rid = roots[omem_entry_canonical_root_name(e)];
        let cid = out.node(rid, format!("class:{}", class(e)), class(e).into(), "class");
        let node = out.node(cid, format!("idx:{}", e.index), object_label(e), "object");
        out.own(node, e)?;
    }
    Ok(())
}

fn ordered_key(e: &ObjectMemoryEntry) -> String {
    // Compare entire tuples (unambiguous with names containing separators).
    serde_json::to_string(&(entry_kind(e), class(e), &e.name)).expect("metadata tuple")
}

/// Iterative Kosaraju (no stack overflow if a capture contains a deep graph).
fn components(snap: &ObjectMemorySnapshot) -> (Vec<usize>, Vec<Vec<usize>>) {
    let n = snap.entries.len();
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    for root in 0..n {
        if seen[root] { continue; }
        seen[root] = true;
        let mut stack = vec![(root, 0)];
        while let Some((v, edge)) = stack.last_mut() {
            if let Some(&w) = snap.outgoing_refs[*v].get(*edge) {
                *edge += 1;
                if !seen[w] { seen[w] = true; stack.push((w, 0)); }
            } else {
                order.push(*v);
                stack.pop();
            }
        }
    }
    let mut index = vec![usize::MAX; n];
    let mut groups = Vec::new();
    for v in order.into_iter().rev() {
        if index[v] != usize::MAX { continue; }
        let id = groups.len();
        index[v] = id;
        let mut members = Vec::new();
        let mut stack = vec![v];
        while let Some(w) = stack.pop() {
            members.push(w);
            for &p in &snap.incoming_refs[w] {
                if index[p] == usize::MAX { index[p] = id; stack.push(p); }
            }
        }
        members.sort_unstable();
        groups.push(members);
    }
    (index, groups)
}

fn reference_tree(snap: &ObjectMemorySnapshot, out: &mut TreeBuilder) -> Result<()> {
    let (component, groups) = components(snap);
    let mut arcs = vec![Vec::<usize>::new(); groups.len()];
    let mut indegree = vec![0; groups.len()];
    for (c, members) in groups.iter().enumerate() {
        for &idx in members {
            arcs[c].extend(snap.outgoing_refs[idx].iter().map(|i| component[*i]).filter(|&p| p != c));
        }
        arcs[c].sort_unstable();
        arcs[c].dedup();
        for &to in &arcs[c] { indegree[to] += 1; }
    }
    let mut ready = BinaryHeap::new();
    let mut distances = vec![0usize; groups.len()];
    let mut parent_component = vec![None::<usize>; groups.len()];
    let mut aggregate_id = vec![0usize; groups.len()];
    for (i, g) in groups.iter().enumerate() {
        if indegree[i] == 0 { ready.push(Reverse((g[0], i))); }
    }
    while let Some(Reverse((_, c))) = ready.pop() {
        let members = &groups[c];
        let first = &snap.entries[members[0]];
        let cycle = members.len() > 1 || snap.outgoing_refs[first.index].contains(&first.index);
        let parent = if let Some(p) = parent_component[c] { aggregate_id[p] }
        else if cycle {
            out.node(0, "group:unrooted-cycles".into(), "Cycles without an observed root".into(), "group")
        } else if first.kind != ObjectEntryKind::GcRootReference {
            let no_refs = out.node(0, "group:no-incoming".into(), "No incoming references".into(), "group");
            out.node(no_refs, format!("class:{}", class(first)), class(first).into(), "class")
        } else { 0 };
        let anchor = if cycle {
            let mut keys: Vec<_> = members.iter().map(|&idx| ordered_key(&snap.entries[idx])).collect();
            keys.sort_unstable();
            let key = serde_json::to_string(&keys).expect("cycle signature");
            let anchor = out.node(parent, format!("scc:{key}"), format!("Reference cycle ({})", members.len()), "cycle");
            for &idx in members {
                let e = &snap.entries[idx];
                let node = out.node(anchor, format!("ref:{}", ordered_key(e)), object_label(e), "reference");
                if e.kind == ObjectEntryKind::UnityObject { out.own(node, e)?; }
            }
            anchor
        } else {
            let anchor = out.node(parent, format!("ref:{}", ordered_key(first)), object_label(first), "reference");
            if first.kind == ObjectEntryKind::UnityObject { out.own(anchor, first)?; }
            anchor
        };
        aggregate_id[c] = anchor;
        for &to in &arcs[c] {
            let distance = distances[c] + 1;
            let first_on_tie = parent_component[to].is_none_or(|prev| groups[c][0] < groups[prev][0]);
            if distance > distances[to] || (distance == distances[to] && first_on_tie) {
                distances[to] = distance;
                parent_component[to] = Some(c);
            }
            indegree[to] -= 1;
            if indegree[to] == 0 { ready.push(Reverse((groups[to][0], to))); }
        }
    }
    Ok(())
}

pub fn tree(snap: &ObjectMemorySnapshot, kind: TreeKind) -> Result<Tree> {
    let mut builder = TreeBuilder::new();
    match kind {
        TreeKind::Category => category_tree(snap, &mut builder)?,
        TreeKind::References => reference_tree(snap, &mut builder)?,
    }
    let keep_object = |e: &ObjectMemoryEntry| match kind {
        TreeKind::Category => included(e),
        TreeKind::References => e.kind == ObjectEntryKind::UnityObject,
    };
    let objects: Vec<_> = snap.entries.iter().filter(|e| keep_object(e)).map(|e| ObjectRow {
        index: e.index,
        instance_id: (e.instance_id != 0).then(|| e.instance_id.to_string()),
        name: e.name.clone(),
        class_name: class(e).into(),
        bytes: e.byte_size(),
        referenced_by_count: snap.incoming_refs[e.index].len(),
        reason: e.reason.label().into(),
        kind: entry_kind(e),
        orphan_candidate: e.kind == ObjectEntryKind::UnityObject && e.reason == LoadedObjectReason::AssetReferencedByNativeCodeOnly
            && snap.incoming_refs[e.index].is_empty() && e.byte_size() > 0,
    }).collect();
    let mut nodes = builder.finish()?;
    if matches!(kind, TreeKind::References) {
        // Typed non-object entries may still lead to an object; preserve them
        // as path anchors, but omit branches that contribute no objects.
        let mut remap = vec![0; nodes.len()];
        let mut write = 0;
        nodes.retain_mut(|node| {
            if node.data.count == 0 && node.parent_id.is_some() { return false; }
            remap[node.id] = write;
            node.id = write;
            node.parent_id = node.parent_id.map(|p| remap[p]);
            write += 1;
            true
        });
    }
    Ok(Tree { nodes, objects, accounting: match kind { TreeKind::Category => "classified capture entries", TreeKind::References => "Unity objects only; one longest observed component path per object; SCCs collapsed; not exclusive retention" } })
}

#[derive(Debug, Serialize)]
pub struct DiffNode {
    id: usize,
    parent_id: Option<usize>,
    label: String,
    kind: &'static str,
    a: Option<NodeData>,
    b: Option<NodeData>,
    delta_bytes: i128,
    delta_count: i128,
    delta_self_bytes: i128,
    delta_child_bytes: i128,
}
#[derive(Debug, Serialize)]
pub struct TreeDiff {
    nodes: Vec<DiffNode>,
    objects_a: Vec<ObjectRow>,
    objects_b: Vec<ObjectRow>,
    accounting: &'static str,
}
pub fn tree_diff(a: Tree, b: Tree, same_capture: bool) -> TreeDiff {
    let mut out: Vec<DiffNode> = vec![DiffNode { id:0, parent_id: None, label: "Root".into(), kind:"root", a:None,b:None,delta_bytes:0,delta_count:0,delta_self_bytes:0,delta_child_bytes:0 }];
    let mut keyed = HashMap::new();
    for (side, nodes) in [("a", a.nodes), ("b", b.nodes)] {
        let mut remap = vec![0; nodes.len()];
        for node in nodes {
            let id = if let Some(parent) = node.parent_id {
                let key = if node.kind == "object" && !same_capture { format!("{side}:{}", node.key) } else { node.key };
                let pid = remap[parent];
                *keyed.entry((pid, key)).or_insert_with(|| {
                    let id = out.len();
                    out.push(DiffNode { id,parent_id:Some(pid),label:node.label,kind:node.kind,a:None,b:None,delta_bytes:0,delta_count:0,delta_self_bytes:0,delta_child_bytes:0 });
                    id
                })
            } else { 0 };
            remap[node.id] = id;
            if side == "a" { out[id].a = Some(node.data); } else { out[id].b = Some(node.data); }
        }
    }
    for n in &mut out {
        let empty = NodeData::default();
        let a = n.a.as_ref().unwrap_or(&empty);
        let b = n.b.as_ref().unwrap_or(&empty);
        n.delta_bytes = i128::from(b.total_bytes) - i128::from(a.total_bytes);
        n.delta_count = b.count as i128 - a.count as i128;
        n.delta_self_bytes = i128::from(b.self_bytes) - i128::from(a.self_bytes);
        n.delta_child_bytes = i128::from(b.child_bytes) - i128::from(a.child_bytes);
    }
    TreeDiff { nodes: out, objects_a: a.objects, objects_b: b.objects, accounting: a.accounting }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(sizes: &[i64], edges: &[(usize,usize)]) -> ObjectMemorySnapshot {
        let mut entries:Vec<_>=sizes.iter().enumerate().map(|(i,&memory_size)| ObjectMemoryEntry {
            index:i,instance_id: i as i64+1,memory_size,ref_count:0,ref_start:0,
            reason:LoadedObjectReason::AssetReferenced,class_name:"Texture2D".into(),
            name: format!("n{i}"),kind:ObjectEntryKind::UnityObject,
        }).collect();
        // Both objects should be grouped inside the same reference node if their prefices match.
        if entries.len()>10 { entries[10].name="n3".into(); }
        let mut out_refs=vec![vec![];sizes.len()];
        let mut in_refs=vec![vec![];sizes.len()];
        for &(from,to) in edges { out_refs[from].push(to); in_refs[to].push(from); }
        ObjectMemorySnapshot { source_name:"test".into(),is_little_endian:true,version:3,referenced_indices:vec![],
            entries,outgoing_refs:out_refs,incoming_refs:in_refs }
    }
    #[test]
    fn longest_observed_reference_path_zero_incoming_cycles_and_self_reconcile() {
        let sizes=[1,2,3,4,5,6,7,8,9,10,12];
        let edges=[(0,3),(0,1),(1,2),(2,3),(2,10),(4,5),(5,4),(5,6),(7,8),(8,7),(0,7),(3,9)];
        let s=snapshot(&sizes,&edges);
        let t=tree(&s,TreeKind::References).unwrap();
        assert_eq!(t.nodes[0].data.count, sizes.len());
        assert_eq!(t.nodes[0].data.total_bytes, sizes.iter().sum::<i64>() as u64);
        let ids:Vec<_>= t.nodes.iter().flat_map(|n| n.data.self_objects.iter().copied()).collect();
        assert_eq!(ids.len(),sizes.len());
        let all:std::collections::BTreeSet<_>=ids.into_iter().collect();
        assert_eq!(all.len(),sizes.len());
        let n=t.nodes.iter().find(|n|n.data.self_objects.contains(&3)).unwrap();
        assert_eq!(t.nodes[n.parent_id.unwrap()].label,"n2");
        assert_eq!(n.data.self_bytes,16);
        assert_eq!(n.data.child_bytes,10);
        let n0=t.nodes.iter().find(|n|n.data.self_objects.contains(&0)).unwrap();
        let class=&t.nodes[n0.parent_id.unwrap()];
        assert_eq!(class.label,"Texture2D");
        assert_eq!(t.nodes[class.parent_id.unwrap()].label,"No incoming references");
        assert!(t.nodes.iter().any(|n|n.label=="Cycles without an observed root"));
    }
    #[test]
    fn reference_rollup_excludes_non_object_bytes_but_keeps_real_path() {
        let mut s=snapshot(&[100, 20, 300],&[(0,1)]);
        s.entries[0].kind=ObjectEntryKind::NativeSubsystemAllocation;
        s.entries[2].kind=ObjectEntryKind::RuntimeSummary;
        let refs=tree(&s,TreeKind::References).unwrap();
        assert_eq!((refs.nodes[0].data.count,refs.nodes[0].data.total_bytes),(1,20));
        let leaf=refs.nodes.iter().find(|n| n.data.self_objects==[1]).unwrap();
        let anchor=&refs.nodes[leaf.parent_id.unwrap()];
        assert_eq!((anchor.data.self_bytes,anchor.data.child_bytes),(0,20));
        assert!(!refs.nodes.iter().any(|n|n.label=="n2"));
        assert_eq!(refs.objects.iter().map(|o|o.index).collect::<Vec<_>>(),[1]);
        assert_eq!(tree(&s,TreeKind::Category).unwrap().nodes[0].data.total_bytes,420);
    }
    #[test]
    fn category_object_rows_complete_and_not_paired_by_equal_instance_id() {
        let a=snapshot(&vec![1;143],&[]);
        let b=snapshot(&[3],&[]);
        let l=tree(&a,TreeKind::Category).unwrap();
        assert_eq!(l.nodes.iter().filter(|n|n.kind=="object").count(),143);
        assert_eq!(l.objects.last().unwrap().index,142);
        let d=tree_diff(l,tree(&b,TreeKind::Category).unwrap(),false);
        assert_eq!(d.nodes[0].delta_bytes,-140);
        assert_eq!(d.nodes[0].delta_count,-142);
        let leaves:Vec<_>=d.nodes.iter().filter(|n|n.kind=="object").collect();
        assert!(leaves.iter().all(|n| n.a.is_some()!=n.b.is_some()));
        let d=tree_diff(tree(&b,TreeKind::References).unwrap(),tree(&a,TreeKind::References).unwrap(),false);
        assert_eq!(d.nodes[0].delta_bytes,140);
    }
}
