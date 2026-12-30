use crate::snapshot::{ManagedField, ManagedType, RawSnapshotData};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use unity_snap_format::ObjectFlags;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CrawledManagedObject {
    pub index: usize,
    pub address: u64,
    pub type_index: usize,
    pub size: u64,
    pub native_object_index: Option<usize>,
    pub cached_ptr: Option<u64>,
    pub is_leaked_shell: bool,
    pub string_preview: Option<String>,
    pub array_length: Option<usize>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NodeKind {
    VirtualRoot,
    GcHandle { handle_index: usize },
    StaticType { type_index: usize },
    NativeRoot { root_index: usize },
    ManagedObject { managed_index: usize },
    NativeObject { native_index: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeKind {
    Root,
    GcHandle,
    StaticField(String),
    Field(String),
    ArrayElement(usize),
    ManagedToNativeShell,
    NativeToManagedShell,
    NativeConnection,
}

impl EdgeKind {
    pub fn display_label(&self) -> String {
        match self {
            EdgeKind::Root => "<root>".to_string(),
            EdgeKind::GcHandle => "GCHandle".to_string(),
            EdgeKind::StaticField(f) => format!("static.{f}"),
            EdgeKind::Field(f) => f.clone(),
            EdgeKind::ArrayElement(i) => format!("[{i}]"),
            EdgeKind::ManagedToNativeShell => "m_CachedPtr".to_string(),
            EdgeKind::NativeToManagedShell => "ManagedShell".to_string(),
            EdgeKind::NativeConnection => "NativeRef".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphEdge {
    pub target: usize,
    pub kind: EdgeKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReverseEdge {
    pub source: usize,
    pub kind: EdgeKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: usize,
    pub kind: NodeKind,
    pub shallow_size: u64,
    pub postorder_index: Option<usize>,
    pub outgoing: Vec<GraphEdge>,
    pub incoming: Vec<ReverseEdge>,
}

/// Flattened reference slot inside an object payload (relative to payload start, after ObjectHeaderSize)
/// or inside `StaticFieldBytes` (relative to 0).
#[derive(Clone, Debug)]
struct RefSlot {
    offset: usize,
    label: String,
}

pub struct ObjectGraph {
    pub managed_objects: Vec<CrawledManagedObject>,
    pub address_to_managed: FxHashMap<u64, usize>,
    pub nodes: Vec<GraphNode>,
    pub virtual_root_id: usize,
    pub managed_to_node: Vec<usize>,
    pub native_to_node: Vec<usize>,
    pub postorder_to_node: Vec<usize>,
}

impl ObjectGraph {
    pub fn crawl(raw: &mut RawSnapshotData) -> Self {
        let header_size = raw.vm_info.object_header_size as usize;
        let ptr_size = raw.vm_info.pointer_size as usize;

        // Build lookup tables for NativeObjects by address and by InstanceId
        let mut native_addr_map: FxHashMap<u64, usize> = FxHashMap::default();
        let mut native_id_map: FxHashMap<i64, usize> = FxHashMap::default();
        for nobj in &raw.native_objects {
            if nobj.address != 0 {
                native_addr_map.insert(nobj.address, nobj.index);
            }
            native_id_map.insert(nobj.instance_id, nobj.index);
        }

        // Precompute flattened reference layouts for all types
        let instance_layouts: Vec<Vec<RefSlot>> = (0..raw.managed_types.len())
            .map(|t| build_ref_slots(t, false, &raw.managed_types, &raw.managed_fields, header_size))
            .collect();
        let static_layouts: Vec<Vec<RefSlot>> = (0..raw.managed_types.len())
            .map(|t| build_ref_slots(t, true, &raw.managed_types, &raw.managed_fields, header_size))
            .collect();

        let mut managed_objects: Vec<CrawledManagedObject> = Vec::new();
        let mut address_to_managed: FxHashMap<u64, usize> = FxHashMap::default();
        let mut crawl_stack: Vec<usize> = Vec::new();

        // Helper closure to discover or fetch a managed heap object at `addr`
        let try_discover = |addr: u64,
                            raw: &RawSnapshotData,
                            managed_objects: &mut Vec<CrawledManagedObject>,
                            address_to_managed: &mut FxHashMap<u64, usize>,
                            crawl_stack: &mut Vec<usize>|
         -> Option<usize> {
            if addr == 0 {
                return None;
            }
            if let Some(&existing) = address_to_managed.get(&addr) {
                return Some(existing);
            }
            let obj = parse_managed_object(addr, managed_objects.len(), raw, &native_addr_map)?;
            let idx = obj.index;
            managed_objects.push(obj);
            address_to_managed.insert(addr, idx);
            crawl_stack.push(idx);
            Some(idx)
        };

        // 1. Seed from Static Fields
        let mut static_root_edges: Vec<(usize, String, usize)> = Vec::new();
        for t_idx in 0..raw.managed_types.len() {
            let sbytes_len = raw.managed_types[t_idx].static_field_bytes.len();
            if sbytes_len == 0 {
                continue;
            }
            for slot in &static_layouts[t_idx] {
                if slot.offset + ptr_size <= sbytes_len {
                    let target_addr = {
                        let slice = &raw.managed_types[t_idx].static_field_bytes[slot.offset..];
                        raw.read_ptr(slice).unwrap_or(0)
                    };
                    if let Some(m_idx) = try_discover(
                        target_addr,
                        raw,
                        &mut managed_objects,
                        &mut address_to_managed,
                        &mut crawl_stack,
                    ) {
                        static_root_edges.push((t_idx, slot.label.clone(), m_idx));
                    }
                }
            }
        }

        // 2. Seed from GC Handles
        let mut gchandle_targets: Vec<(usize, usize)> = Vec::new();
        for (h_idx, &target_addr) in raw.gc_handles.iter().enumerate() {
            if let Some(m_idx) = try_discover(
                target_addr,
                raw,
                &mut managed_objects,
                &mut address_to_managed,
                &mut crawl_stack,
            ) {
                gchandle_targets.push((h_idx, m_idx));
            }
        }

        // 2b. Seed from Unity 6 (`v19`) ManagedRoots (e.g. thread stack / VM roots not in `GCHandles`)
        let mut seeded_v19_roots = false;
        if !raw.heap_sections.is_empty() && !raw.v19_managed_roots.is_empty() {
            seeded_v19_roots = true;
            for (r_i, &(obj_v19, _rtype, _raddr)) in raw.v19_managed_roots.iter().enumerate() {
                if let Some(&(addr, _)) = raw.v19_managed_objects.get(obj_v19) {
                    if let Some(m_idx) = try_discover(
                        addr,
                        raw,
                        &mut managed_objects,
                        &mut address_to_managed,
                        &mut crawl_stack,
                    ) {
                        gchandle_targets.push((raw.gc_handles.len() + r_i, m_idx));
                    }
                }
            }
        }

        // 3. Drain Managed Heap Crawl Stack (LIFO)
        let mut managed_edges: Vec<(usize, usize, EdgeKind)> = Vec::new();
        while let Some(m_idx) = crawl_stack.pop() {
            let obj_addr = managed_objects[m_idx].address;
            let t_idx = managed_objects[m_idx].type_index;
            let array_len = managed_objects[m_idx].array_length;
            let Some((_, obj_slice)) = raw.find_heap_slice(obj_addr) else {
                continue;
            };

            let ty = &raw.managed_types[t_idx];
            if ty.is_array() {
                let len = array_len.unwrap_or(0);
                let arr_hdr = raw.vm_info.array_header_size as usize;
                if let Some(elem_t_idx) = ty.base_or_element_type_index {
                    if let Some(elem_ty) = raw.managed_types.get(elem_t_idx) {
                        if elem_ty.is_value_type() {
                            let stride = elem_ty.size.max(0) as usize;
                            let elem_slots = &instance_layouts[elem_t_idx];
                            if !elem_slots.is_empty() && stride > 0 {
                                for i in 0..len {
                                    let elem_base = arr_hdr + i * stride;
                                    for slot in elem_slots {
                                        let pos = elem_base + slot.offset;
                                        if pos + ptr_size <= obj_slice.len() {
                                            let ptr = raw.read_ptr(&obj_slice[pos..]).unwrap_or(0);
                                            if let Some(child_idx) = try_discover(
                                                ptr,
                                                raw,
                                                &mut managed_objects,
                                                &mut address_to_managed,
                                                &mut crawl_stack,
                                            ) {
                                                managed_edges.push((
                                                    m_idx,
                                                    child_idx,
                                                    EdgeKind::Field(format!(
                                                        "[{i}].{}",
                                                        slot.label
                                                    )),
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            // Reference array
                            for i in 0..len {
                                let pos = arr_hdr + i * ptr_size;
                                if pos + ptr_size <= obj_slice.len() {
                                    let ptr = raw.read_ptr(&obj_slice[pos..]).unwrap_or(0);
                                    if let Some(child_idx) = try_discover(
                                        ptr,
                                        raw,
                                        &mut managed_objects,
                                        &mut address_to_managed,
                                        &mut crawl_stack,
                                    ) {
                                        managed_edges.push((
                                            m_idx,
                                            child_idx,
                                            EdgeKind::ArrayElement(i),
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            } else if Some(t_idx) != raw.string_type_index {
                for slot in &instance_layouts[t_idx] {
                    let pos = header_size + slot.offset;
                    if pos + ptr_size <= obj_slice.len() {
                        let ptr = raw.read_ptr(&obj_slice[pos..]).unwrap_or(0);
                        if let Some(child_idx) = try_discover(
                            ptr,
                            raw,
                            &mut managed_objects,
                            &mut address_to_managed,
                            &mut crawl_stack,
                        ) {
                            managed_edges.push((
                                m_idx,
                                child_idx,
                                EdgeKind::Field(slot.label.clone()),
                            ));
                        }
                    }
                }
            }
        }

        // 3b. Unity 6 (`v19`) pre-crawled ManagedObjects / ManagedReferences / ManagedRoots fallback & supplement
        if !raw.v19_managed_objects.is_empty() {
            let had_heap_crawl = !managed_objects.is_empty();
            let mut v19_to_managed: Vec<Option<usize>> =
                Vec::with_capacity(raw.v19_managed_objects.len());
            for &(addr, opt_t_idx) in &raw.v19_managed_objects {
                if addr != 0 {
                    if let Some(&existing) = address_to_managed.get(&addr) {
                        v19_to_managed.push(Some(existing));
                        continue;
                    }
                }
                let Some(t_idx) = opt_t_idx else {
                    v19_to_managed.push(None);
                    continue;
                };
                let Some(ty) = raw.managed_types.get(t_idx) else {
                    v19_to_managed.push(None);
                    continue;
                };
                let idx = managed_objects.len();
                let (size, native_object_index, cached_ptr, is_leaked_shell, string_preview, array_length) =
                    if let Some(parsed) = parse_managed_object(addr, idx, raw, &native_addr_map) {
                        (
                            parsed.size,
                            parsed.native_object_index,
                            parsed.cached_ptr,
                            parsed.is_leaked_shell,
                            parsed.string_preview,
                            parsed.array_length,
                        )
                    } else {
                        let approx = (ty.size.max(0) as u64).max(header_size as u64);
                        (approx, None, None, false, None, None)
                    };
                managed_objects.push(CrawledManagedObject {
                    index: idx,
                    address: addr,
                    type_index: t_idx,
                    size,
                    native_object_index,
                    cached_ptr,
                    is_leaked_shell,
                    string_preview,
                    array_length,
                });
                if addr != 0 {
                    address_to_managed.insert(addr, idx);
                }
                v19_to_managed.push(Some(idx));
            }
            if !had_heap_crawl {
                for &(from_v19, to_v19) in &raw.v19_managed_references {
                    if let (Some(Some(src)), Some(Some(dst))) =
                        (v19_to_managed.get(from_v19), v19_to_managed.get(to_v19))
                    {
                        managed_edges.push((*src, *dst, EdgeKind::Field("ref".to_string())));
                    }
                }
            }
            if !seeded_v19_roots {
                for (r_i, &(obj_v19, _rtype, _raddr)) in raw.v19_managed_roots.iter().enumerate() {
                    if let Some(Some(m_idx)) = v19_to_managed.get(obj_v19) {
                        gchandle_targets.push((raw.gc_handles.len() + r_i, *m_idx));
                    }
                }
            }
        }

        // Cross-link NativeObjects <-> ManagedObjects via GCHandleIndex as well
        for n_idx in 0..raw.native_objects.len() {
            if let Some(gch_idx) = raw.native_objects[n_idx].gc_handle_index {
                if let Some(&target_addr) = raw.gc_handles.get(gch_idx) {
                    if let Some(&m_idx) = address_to_managed.get(&target_addr) {
                        raw.native_objects[n_idx].managed_object_index = Some(m_idx);
                        managed_objects[m_idx].native_object_index = Some(n_idx);
                        managed_objects[m_idx].is_leaked_shell = false;
                    }
                }
            }
        }
        for mobj in &managed_objects {
            if let Some(n_idx) = mobj.native_object_index {
                if raw.native_objects[n_idx].managed_object_index.is_none() {
                    raw.native_objects[n_idx].managed_object_index = Some(mobj.index);
                }
            }
        }

        // Build Unified Graph Nodes
        let mut nodes: Vec<GraphNode> = Vec::new();
        let virtual_root_id = push_node(&mut nodes, NodeKind::VirtualRoot, 0);

        // Index `raw.native_roots` by `root.id`, and lazily create deduplicated `NativeRoot` graph nodes
        // keyed by `(area_name, object_name)` so unnamed per-object `("Objects", "")` allocator tags
        // never spawn thousands of redundant 1-object root wrappers or short-circuit real retention chains!
        let mut raw_root_by_id: FxHashMap<i64, usize> = FxHashMap::default();
        for nroot in &raw.native_roots {
            if nroot.id != 0 {
                raw_root_by_id.insert(nroot.id, nroot.index);
            }
        }
        let mut grouped_native_root_nodes: FxHashMap<(String, String), usize> = FxHashMap::default();
        // Index only high-degree sources. Ordinary objects keep their small linear lists.
        let indexed = std::cell::RefCell::new(FxHashMap::<usize, FxHashSet<(usize, EdgeKind)>>::default());
        let add_edge = |nodes: &mut [GraphNode], from: usize, to: usize, kind: EdgeKind| {
            if from == to {
                return;
            }
            let edges = &mut nodes[from].outgoing;
            if edges.len() < 32 {
                if edges.iter().any(|e| e.target == to && e.kind == kind) {
                    return;
                }
            } else {
                let mut index = indexed.borrow_mut();
                let seen = index.entry(from).or_insert_with(|| {
                    edges.iter().map(|e| (e.target, e.kind.clone())).collect()
                });
                if !seen.insert((to, kind.clone())) {
                    return;
                }
            }
            edges.push(GraphEdge { target: to, kind: kind.clone() });
            nodes[to].incoming.push(ReverseEdge { source: from, kind });
        };
        let mut ensure_native_root_node =
            |root_idx: usize, nodes: &mut Vec<GraphNode>| -> usize {
                let nr = &raw.native_roots[root_idx];
                let key = (nr.area_name.clone(), nr.object_name.clone());
                *grouped_native_root_nodes.entry(key).or_insert_with(|| {
                    let nid = push_node(
                        nodes,
                        NodeKind::NativeRoot {
                            root_index: root_idx,
                        },
                        0,
                    );
                    add_edge(nodes, virtual_root_id, nid, EdgeKind::Root);
                    nid
                })
            };

        // Managed & Native Object Nodes
        let mut managed_to_node = Vec::with_capacity(managed_objects.len());
        for mobj in &managed_objects {
            let nid = push_node(
                &mut nodes,
                NodeKind::ManagedObject {
                    managed_index: mobj.index,
                },
                mobj.size,
            );
            managed_to_node.push(nid);
        }

        let mut native_to_node = Vec::with_capacity(raw.native_objects.len());
        for nobj in &raw.native_objects {
            let nid = push_node(
                &mut nodes,
                NodeKind::NativeObject {
                    native_index: nobj.index,
                },
                nobj.size,
            );
            native_to_node.push(nid);
        }

        // Static Type Root Nodes (only for types that actually root objects)
        let mut static_type_nodes: FxHashMap<usize, usize> = FxHashMap::default();
        for (t_idx, field_label, m_idx) in static_root_edges {
            let st_nid = *static_type_nodes.entry(t_idx).or_insert_with(|| {
                let id = push_node(&mut nodes, NodeKind::StaticType { type_index: t_idx }, 0);
                add_edge(&mut nodes, virtual_root_id, id, EdgeKind::Root);
                id
            });
            add_edge(
                &mut nodes,
                st_nid,
                managed_to_node[m_idx],
                EdgeKind::StaticField(field_label),
            );
        }

        // GCHandle Root Nodes (if a NativeObject owns this GCHandle, connect NativeObject -> ManagedObject;
        // otherwise attach a standalone GCHandle root under VirtualRoot!)
        let mut native_owned_gchandles: FxHashSet<usize> = FxHashSet::default();
        for nobj in &raw.native_objects {
            if let Some(gch_idx) = nobj.gc_handle_index {
                native_owned_gchandles.insert(gch_idx);
            }
        }
        for (h_idx, m_idx) in gchandle_targets {
            if !native_owned_gchandles.contains(&h_idx) {
                let gch_nid = push_node(
                    &mut nodes,
                    NodeKind::GcHandle {
                        handle_index: h_idx,
                    },
                    0,
                );
                add_edge(&mut nodes, virtual_root_id, gch_nid, EdgeKind::Root);
                add_edge(
                    &mut nodes,
                    gch_nid,
                    managed_to_node[m_idx],
                    EdgeKind::GcHandle,
                );
            }
        }

        // Phase 1: Connect C++ Engine Singleton Managers (`IS_MANAGER`) + all Managed <-> NativeShell edges.
        // (`IS_ROOT`, `IS_DONT_DESTROY_ON_LOAD`, and named `NativeRoot` containers are deferred to Phase 2 so
        // they never short-circuit active C# Static / GCHandle -> ResourceManager -> AssetBundle -> Asset chains!)
        for nobj in &raw.native_objects {
            let n_nid = native_to_node[nobj.index];
            if nobj.flags.intersects(ObjectFlags::IS_MANAGER) {
                if let Some(&ri) = raw_root_by_id.get(&nobj.root_reference_id) {
                    let r_nid = ensure_native_root_node(ri, &mut nodes);
                    add_edge(&mut nodes, r_nid, n_nid, EdgeKind::Root);
                } else {
                    add_edge(&mut nodes, virtual_root_id, n_nid, EdgeKind::Root);
                }
            }
            if let Some(m_idx) = nobj.managed_object_index {
                add_edge(
                    &mut nodes,
                    n_nid,
                    managed_to_node[m_idx],
                    EdgeKind::NativeToManagedShell,
                );
                add_edge(
                    &mut nodes,
                    managed_to_node[m_idx],
                    n_nid,
                    EdgeKind::ManagedToNativeShell,
                );
            }
        }

        for &(from_id, to_id) in &raw.native_connections {
            if raw.format_version < unity_snap_format::format_version::NATIVE_CONNECTIONS_AS_INSTANCE_IDS {
                // Legacy v8/v9 Unified Object Index: [0..G) -> GCHandle, [G..G+N) -> NativeObject
                let g_count = raw.gc_handles.len();
                let resolve_legacy = |uid: i64| -> Option<usize> {
                    if uid < 0 {
                        return None;
                    }
                    let u = uid as usize;
                    if u < g_count {
                        let addr = *raw.gc_handles.get(u)?;
                        let &m_idx = address_to_managed.get(&addr)?;
                        Some(managed_to_node[m_idx])
                    } else {
                        let n_idx = u - g_count;
                        native_to_node.get(n_idx).copied()
                    }
                };
                if let (Some(fnid), Some(tnid)) = (resolve_legacy(from_id), resolve_legacy(to_id)) {
                    if fnid != tnid {
                        add_edge(&mut nodes, fnid, tnid, EdgeKind::NativeConnection);
                    }
                }
            } else if let (Some(&from_n), Some(&to_n)) =
                (native_id_map.get(&from_id), native_id_map.get(&to_id))
            {
                if from_n != to_n {
                    add_edge(
                        &mut nodes,
                        native_to_node[from_n],
                        native_to_node[to_n],
                        EdgeKind::NativeConnection,
                    );
                }
            }
        }

        // Managed -> Managed reference edges
        for (from_m, to_m, kind) in managed_edges {
            add_edge(
                &mut nodes,
                managed_to_node[from_m],
                managed_to_node[to_m],
                kind,
            );
        }

        // Phase 2: Mark everything already reachable from C# Statics, GCHandles, Managers, DontDestroyOnLoad,
        // and Named Roots; then attach fallback `NativeRoot` edges ONLY to remaining unreached subgraphs
        // (containers/scene roots first so they dominate their child components/assets!).
        let mut reached = vec![false; nodes.len()];
        let mut bfs_q = std::collections::VecDeque::new();
        let mark_reachable =
            |start: usize, nodes: &[GraphNode], reached: &mut Vec<bool>, q: &mut std::collections::VecDeque<usize>| {
                if start >= reached.len() || reached[start] {
                    return;
                }
                reached[start] = true;
                q.push_back(start);
                while let Some(u) = q.pop_front() {
                    for e in &nodes[u].outgoing {
                        if e.target < reached.len() && !reached[e.target] {
                            reached[e.target] = true;
                            q.push_back(e.target);
                        }
                    }
                }
            };
        mark_reachable(virtual_root_id, &nodes, &mut reached, &mut bfs_q);

        let mut unreached_natives: Vec<usize> = raw
            .native_objects
            .iter()
            .filter(|n| !reached[native_to_node[n.index]])
            .map(|n| n.index)
            .collect();
        unreached_natives.sort_by(|&a, &b| {
            let na = &raw.native_objects[a];
            let nb = &raw.native_objects[b];
            let nid_a = native_to_node[a];
            let nid_b = native_to_node[b];
            let ta = raw.native_types.get(na.native_type_index).map(|t| t.name.as_str()).unwrap_or("");
            let tb = raw.native_types.get(nb.native_type_index).map(|t| t.name.as_str()).unwrap_or("");
            let prio = |t: &str| -> u8 {
                match t {
                    "AssetBundle" => 4,
                    "GameObject" | "Transform" | "RectTransform" | "Canvas" => 3,
                    "MonoBehaviour" | "ScriptableObject" => 2,
                    "Material" | "Sprite" => 1,
                    _ => 0,
                }
            };
            // Prefer true zero-non-shell-incoming heads and DontDestroyOnLoad/Root heads first, then container types
            let non_shell_in = |nid: usize| -> usize {
                nodes[nid]
                    .incoming
                    .iter()
                    .filter(|re| !matches!(re.kind, EdgeKind::ManagedToNativeShell))
                    .count()
            };
            let head_a = na
                .flags
                .intersects(ObjectFlags::IS_DONT_DESTROY_ON_LOAD | ObjectFlags::IS_ROOT);
            let head_b = nb
                .flags
                .intersects(ObjectFlags::IS_DONT_DESTROY_ON_LOAD | ObjectFlags::IS_ROOT);
            (non_shell_in(nid_a) == 0)
                .cmp(&(non_shell_in(nid_b) == 0))
                .then_with(|| head_a.cmp(&head_b))
                .then_with(|| prio(ta).cmp(&prio(tb)))
                .then_with(|| nodes[nid_a].outgoing.len().cmp(&nodes[nid_b].outgoing.len()))
                .then_with(|| na.size.cmp(&nb.size))
                .reverse()
        });

        for n_idx in unreached_natives {
            let n_nid = native_to_node[n_idx];
            if reached[n_nid] {
                continue;
            }
            let nobj = &raw.native_objects[n_idx];
            if let Some(&ri) = raw_root_by_id.get(&nobj.root_reference_id) {
                let r_nid = ensure_native_root_node(ri, &mut nodes);
                if reached.len() < nodes.len() {
                    reached.resize(nodes.len(), true);
                }
                add_edge(&mut nodes, r_nid, n_nid, EdgeKind::Root);
            } else {
                add_edge(&mut nodes, virtual_root_id, n_nid, EdgeKind::Root);
            }
            mark_reachable(n_nid, &nodes, &mut reached, &mut bfs_q);
        }

        // Assign DFS Postorder Indices (matching MemorySnapshotAnalyzer postorder numbering)
        let mut visited = vec![false; nodes.len()];
        let mut postorder_to_node = Vec::with_capacity(nodes.len());
        dfs_postorder(
            virtual_root_id,
            &nodes,
            &mut visited,
            &mut postorder_to_node,
        );
        for (po_idx, &nid) in postorder_to_node.iter().enumerate() {
            nodes[nid].postorder_index = Some(po_idx);
        }

        Self {
            managed_objects,
            address_to_managed,
            nodes,
            virtual_root_id,
            managed_to_node,
            native_to_node,
            postorder_to_node,
        }
    }

    pub fn node_display_name(&self, node_id: usize, raw: &RawSnapshotData) -> String {
        match self.nodes[node_id].kind {
            NodeKind::VirtualRoot => "<RootSet>".to_string(),
            NodeKind::GcHandle { handle_index } => format!("GCHandle[{handle_index}]"),
            NodeKind::StaticType { type_index } => {
                format!("Static<{}>", raw.managed_types[type_index].name)
            }
            NodeKind::NativeRoot { root_index } => {
                let r = &raw.native_roots[root_index];
                if r.object_name.trim().is_empty() {
                    format!("NativeRoot({})", r.area_name)
                } else {
                    format!("NativeRoot({}: {})", r.area_name, r.object_name)
                }
            }
            NodeKind::ManagedObject { managed_index } => {
                let m = &self.managed_objects[managed_index];
                let tname = &raw.managed_types[m.type_index].name;
                if let Some(s) = &m.string_preview {
                    format!("{tname} \"{s}\" @ 0x{:X}", m.address)
                } else if m.is_leaked_shell {
                    format!("{tname} [LEAKED SHELL] @ 0x{:X}", m.address)
                } else if let Some(n_idx) = m.native_object_index {
                    format!(
                        "{tname} (\"{}\") @ 0x{:X}",
                        raw.native_objects[n_idx].name, m.address
                    )
                } else if let Some(len) = m.array_length {
                    format!("{tname}[len={len}] @ 0x{:X}", m.address)
                } else {
                    format!("{tname} @ 0x{:X}", m.address)
                }
            }
            NodeKind::NativeObject { native_index } => {
                let n = &raw.native_objects[native_index];
                let tname = raw
                    .native_types
                    .get(n.native_type_index)
                    .map(|t| t.name.as_str())
                    .unwrap_or("NativeObject");
                format!("Native<{tname}> \"{}\" (ID:{})", n.name, n.instance_id)
            }
        }
    }

    pub fn node_type_label(&self, node_id: usize, raw: &RawSnapshotData) -> String {
        match self.nodes[node_id].kind {
            NodeKind::VirtualRoot => "<RootSet>".to_string(),
            NodeKind::GcHandle { .. } => "GCHandle".to_string(),
            NodeKind::StaticType { type_index } => {
                format!("Static<{}>", raw.managed_types[type_index].name)
            }
            NodeKind::NativeRoot { root_index } => {
                format!("NativeRoot::{}", raw.native_roots[root_index].area_name)
            }
            NodeKind::ManagedObject { managed_index } => {
                raw.managed_types[self.managed_objects[managed_index].type_index]
                    .name
                    .clone()
            }
            NodeKind::NativeObject { native_index } => {
                let n = &raw.native_objects[native_index];
                format!(
                    "Native::{}",
                    raw.native_types
                        .get(n.native_type_index)
                        .map(|t| t.name.as_str())
                        .unwrap_or("Object")
                )
            }
        }
    }

    /// Disambiguated Unity Object class label matching `build_unity_objects_breakdown`
    /// (e.g., `"MonoBehaviour (TMPro.TextMeshProUGUI)"` or `"Texture2D"` for Native objects).
    pub fn unity_object_class_label(&self, node_id: usize, raw: &RawSnapshotData) -> Option<String> {
        match self.nodes[node_id].kind {
            NodeKind::NativeObject { native_index } => {
                let n = &raw.native_objects[native_index];
                let native_type = raw
                    .native_types
                    .get(n.native_type_index)
                    .map(|t| t.name.as_str())
                    .unwrap_or("UnknownNativeType");
                let managed_type = n
                    .managed_object_index
                    .and_then(|m_idx| self.managed_objects.get(m_idx))
                    .and_then(|m| raw.managed_types.get(m.type_index))
                    .map(|t| t.name.as_str());
                Some(match (native_type, managed_type) {
                    ("MonoBehaviour" | "ScriptableObject" | "EditorScriptableObject", Some(mt)) => {
                        format!("{native_type} ({mt})")
                    }
                    _ => native_type.to_string(),
                })
            }
            _ => None,
        }
    }
}

fn push_node(nodes: &mut Vec<GraphNode>, kind: NodeKind, shallow_size: u64) -> usize {
    let id = nodes.len();
    nodes.push(GraphNode {
        id,
        kind,
        shallow_size,
        postorder_index: None,
        outgoing: Vec::new(),
        incoming: Vec::new(),
    });
    id
}

fn dfs_postorder(
    start: usize,
    nodes: &[GraphNode],
    visited: &mut [bool],
    postorder: &mut Vec<usize>,
) {
    // Explicit stack DFS to avoid call-stack overflow on deep object chains
    let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
    visited[start] = true;
    while let Some((nid, edge_idx)) = stack.last_mut() {
        let cur = *nid;
        if *edge_idx < nodes[cur].outgoing.len() {
            let target = nodes[cur].outgoing[*edge_idx].target;
            *edge_idx += 1;
            if !visited[target] {
                visited[target] = true;
                stack.push((target, 0));
            }
        } else {
            postorder.push(cur);
            stack.pop();
        }
    }
}

fn build_ref_slots(
    type_idx: usize,
    is_static: bool,
    types: &[ManagedType],
    fields: &[ManagedField],
    header_size: usize,
) -> Vec<RefSlot> {
    let mut out = Vec::new();
    let ty = &types[type_idx];
    if ty.is_array() {
        return out;
    }
    let fids = if is_static {
        &ty.static_field_indices
    } else {
        &ty.instance_field_indices
    };
    let inst_bias = if is_static {
        0
    } else {
        instance_field_bias(ty, fields, header_size)
    };
    for &fid in fids {
        let f = &fields[fid];
        let base_off = (f.offset.max(0) as usize).saturating_sub(inst_bias);
        collect_field_ref_slots(f, base_off, &f.name, types, fields, header_size, &mut out, 0);
    }
    out.sort_by_key(|s| s.offset);
    out
}

fn instance_field_bias(ty: &ManagedType, fields: &[ManagedField], header_size: usize) -> usize {
    if !ty.is_value_type() {
        return header_size;
    }
    // In Unity IL2CPP/Mono .snap files, value-type instance field offsets include ObjectHeaderSize,
    // unless a custom producer wrote 0-based struct offsets (< header_size).
    let has_zero_based = ty
        .instance_field_indices
        .iter()
        .any(|&fid| fields[fid].offset >= 0 && (fields[fid].offset as usize) < header_size);
    if has_zero_based {
        0
    } else {
        header_size
    }
}

fn collect_field_ref_slots(
    field: &ManagedField,
    offset: usize,
    prefix: &str,
    types: &[ManagedType],
    fields: &[ManagedField],
    header_size: usize,
    out: &mut Vec<RefSlot>,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    let Some(ft) = types.get(field.type_index) else {
        return;
    };
    if ft.is_value_type() {
        let nested_bias = instance_field_bias(ft, fields, header_size);
        // Recurse into nested struct fields for reference fields
        for &nested_fid in &ft.instance_field_indices {
            let nf = &fields[nested_fid];
            let rel_off = (nf.offset.max(0) as usize).saturating_sub(nested_bias);
            let label = format!("{prefix}.{}", nf.name);
            collect_field_ref_slots(
                nf,
                offset + rel_off,
                &label,
                types,
                fields,
                header_size,
                out,
                depth + 1,
            );
        }
    } else {
        out.push(RefSlot {
            offset,
            label: prefix.to_string(),
        });
    }
}

fn parse_managed_object(
    addr: u64,
    index: usize,
    raw: &RawSnapshotData,
    native_addr_map: &FxHashMap<u64, usize>,
) -> Option<CrawledManagedObject> {
    let (_, slice) = raw.find_heap_slice(addr)?;
    let header_size = raw.vm_info.object_header_size as usize;
    if slice.len() < header_size {
        return None;
    }

    let ptr_identity = raw.read_ptr(slice)?;
    if ptr_identity == 0 {
        return None;
    }

    // 1. Direct TypeInfoAddress lookup (IL2CPP)
    // 2. Indirect Mono VTable -> klass lookup (Mono)
    let type_index = if let Some(&t_idx) = raw.type_info_to_index.get(&ptr_identity) {
        t_idx
    } else if let Some((_, vt_slice)) = raw.find_heap_slice(ptr_identity) {
        let klass_ptr = raw.read_ptr(vt_slice)?;
        *raw.type_info_to_index.get(&klass_ptr)?
    } else {
        return None;
    };

    let ty = raw.managed_types.get(type_index)?;
    let mut string_preview = None;
    let mut array_length = None;

    let size: u64 = if Some(type_index) == raw.string_type_index {
        if slice.len() < header_size + 4 {
            return None;
        }
        let char_len = i32::from_le_bytes(slice[header_size..header_size + 4].try_into().ok()?);
        if char_len < 0 {
            return None;
        }
        let char_len = char_len as usize;
        let byte_end = (header_size + 4).checked_add(char_len.checked_mul(2)?)?;
        if byte_end > slice.len() {
            return None;
        }
        let preview_chars = char_len.min(80);
        let u16s: Vec<u16> = slice[header_size + 4..header_size + 4 + preview_chars * 2]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let mut s = String::from_utf16_lossy(&u16s).replace('\n', "\\n");
        if char_len > 80 {
            s.push_str("...");
        }
        string_preview = Some(s);
        byte_end as u64
    } else if ty.is_array() {
        let arr_hdr = raw.vm_info.array_header_size as usize;
        if slice.len() < arr_hdr {
            return None;
        }
        let bounds_off = raw.vm_info.array_bounds_offset_in_header as usize;
        let size_off = raw.vm_info.array_size_offset_in_header as usize;
        let bounds_ptr = raw.read_ptr(slice.get(bounds_off..)?)?;
        let total_elems: usize = if bounds_ptr == 0 {
            let len = i32::from_le_bytes(slice.get(size_off..size_off.checked_add(4)?)?.try_into().ok()?);
            if len < 0 {
                return None;
            }
            len as usize
        } else if let Some((_, b_slice)) = raw.find_heap_slice(bounds_ptr) {
            let rank = ty.array_rank.max(1);
            if b_slice.len() < rank * 8 {
                return None;
            }
            let mut prod = 1usize;
            for r in 0..rank {
                let dlen = i32::from_le_bytes(b_slice[r * 8..r * 8 + 4].try_into().ok()?);
                if dlen < 0 {
                    return None;
                }
                prod = prod.saturating_mul(dlen as usize);
            }
            prod
        } else {
            return None;
        };
        let elem_size = ty
            .base_or_element_type_index
            .and_then(|e| raw.managed_types.get(e))
            .map(|et| {
                if et.is_value_type() {
                    et.size.max(0) as u64
                } else {
                    raw.vm_info.pointer_size as u64
                }
            })
            .unwrap_or(raw.vm_info.pointer_size as u64);
        let total_bytes = (arr_hdr as u64).saturating_add(elem_size.saturating_mul(total_elems as u64));
        if total_bytes > slice.len() as u64 {
            return None;
        }
        array_length = Some(total_elems);
        total_bytes
    } else if ty.is_value_type() {
        let total = (header_size as u64).saturating_add(ty.size.max(0) as u64);
        if total > slice.len() as u64 {
            return None;
        }
        total
    } else {
        let total = ty.size.max(header_size as i32) as u64;
        if total > slice.len() as u64 {
            return None;
        }
        total
    };

    // Inspect UnityEngine.Object.m_CachedPtr to link NativeObject or detect Leaked Managed Shell!
    let mut cached_ptr = None;
    let mut native_object_index = None;
    let mut is_leaked_shell = false;

    if ty.is_unity_object {
        if let Some(cptr_off) = raw.cached_ptr_offset {
            if cptr_off + (raw.vm_info.pointer_size as usize) <= slice.len() {
                let cptr = raw.read_ptr(&slice[cptr_off..]).unwrap_or(0);
                cached_ptr = Some(cptr);
                if cptr != 0 {
                    native_object_index = native_addr_map.get(&cptr).copied();
                }
            }
        }
        is_leaked_shell = native_object_index.is_none();
    }

    Some(CrawledManagedObject {
        index,
        address: addr,
        type_index,
        size,
        native_object_index,
        cached_ptr,
        is_leaked_shell,
        string_preview,
        array_length,
    })
}

impl CrawledManagedObject {
    /// The UI preview is truncated and escaped. Group by the original UTF-16 payload.
    pub(crate) fn string_bytes<'a>(&self, raw: &'a RawSnapshotData) -> Option<&'a [u8]> {
        self.string_preview.as_ref()?;
        let (_, bytes) = raw.find_heap_slice(self.address)?;
        let data = bytes.get(raw.vm_info.object_header_size as usize..)?;
        let count = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
        data.get(4..)?.get(..count.checked_mul(2)?)
    }
}

#[test]
fn long_strings_use_the_payload_beyond_the_preview() {
    let mut snap = crate::AnalyzedSnapshot::from_bytes(
        "strings.snap", unity_snap_format::build_synthetic_unity_snapshot(false)).unwrap();
    let mut section = snap.raw.heap_sections.last().unwrap().clone();
    section.start_address = section.end_address() + 4096;
    section.bytes.clear();
    let mut objects = Vec::new();
    for suffix in [65u16, 66, 65] {
        let mut obj = snap.graph.managed_objects[0].clone();
        obj.string_preview = Some("x".repeat(80));
        obj.address = section.start_address + section.bytes.len() as u64;
        section.bytes.extend(vec![0; snap.raw.vm_info.object_header_size as usize]);
        section.bytes.extend(81u32.to_le_bytes());
        for unit in std::iter::repeat_n(120u16, 80).chain([suffix]) {
            section.bytes.extend(unit.to_le_bytes());
        }
        objects.push(obj);
    }
    snap.raw.heap_sections.push(section);
    let values: Vec<_> = objects.iter().map(|o| o.string_bytes(&snap.raw).unwrap()).collect();
    assert_ne!(values[0], values[1]);
    assert_eq!(values[0], values[2]);
}
