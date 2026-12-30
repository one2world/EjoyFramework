use crate::AnalyzedSnapshot;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CategoryDiffRow {
    pub category: String,
    pub bytes_a: u64,
    pub bytes_b: u64,
    pub delta_bytes: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TypeDiffRow {
    pub type_name: String,
    pub count_a: usize,
    pub count_b: usize,
    pub delta_count: isize,
    pub size_a: u64,
    pub size_b: u64,
    pub delta_size: i64,
    pub retained_a: u64,
    pub retained_b: u64,
    pub delta_retained: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotDiffReport {
    pub snapshot_a_name: String,
    pub snapshot_b_name: String,
    pub same_session: bool,
    pub total_committed_a: u64,
    pub total_committed_b: u64,
    pub delta_committed: i64,
    pub categories: Vec<CategoryDiffRow>,
    pub unity_object_types: Vec<TypeDiffRow>,
    pub managed_types: Vec<TypeDiffRow>,
    pub new_native_objects: Vec<(i64, String, String, u64)>,
    pub warnings: Vec<String>,
}

pub fn compare_snapshots(a: &AnalyzedSnapshot, b: &AnalyzedSnapshot) -> SnapshotDiffReport {
    let sum_a = a.summary();
    let sum_b = b.summary();

    let mut warnings = Vec::new();
    let guid_a = a
        .raw
        .target_info
        .as_ref()
        .map(|t| t.session_guid)
        .unwrap_or(0);
    let guid_b = b
        .raw
        .target_info
        .as_ref()
        .map(|t| t.session_guid)
        .unwrap_or(0);
    let same_session = guid_a != 0 && guid_a == guid_b;
    if !same_session {
        warnings.push(
            "Snapshots originate from different (or unknown) runtime sessions; InstanceIDs and raw addresses are not 1:1 comparable."
                .to_string(),
        );
    }
    if sum_a.unity_version != sum_b.unity_version {
        warnings.push(format!(
            "Unity version changed: '{}' vs '{}'.",
            sum_a.unity_version, sum_b.unity_version
        ));
    }
    if a.raw.capture_flags != b.raw.capture_flags {
        warnings.push(format!(
            "CaptureFlags differ: {:?} vs {:?}.",
            a.raw.capture_flags, b.raw.capture_flags
        ));
    }

    // Categories diff
    let map_cat_a: FxHashMap<&str, u64> = sum_a
        .categories
        .iter()
        .map(|c| (c.category.as_str(), c.committed_bytes))
        .collect();
    let mut categories = Vec::new();
    for cb in &sum_b.categories {
        let ba = map_cat_a.get(cb.category.as_str()).copied().unwrap_or(0);
        categories.push(CategoryDiffRow {
            category: cb.category.clone(),
            bytes_a: ba,
            bytes_b: cb.committed_bytes,
            delta_bytes: cb.committed_bytes as i64 - ba as i64,
        });
    }

    // Unity Objects diff
    let uo_a = a.unity_objects();
    let uo_b = b.unity_objects();
    let mut uo_keys: FxHashSet<String> = FxHashSet::default();
    let mut map_uo_a = FxHashMap::default();
    let mut map_uo_b = FxHashMap::default();
    for g in uo_a {
        uo_keys.insert(g.type_name.clone());
        map_uo_a.insert(g.type_name, (g.count, g.total_size));
    }
    for g in uo_b {
        uo_keys.insert(g.type_name.clone());
        map_uo_b.insert(g.type_name, (g.count, g.total_size));
    }
    let mut unity_object_types: Vec<TypeDiffRow> = uo_keys
        .into_iter()
        .map(|k| {
            let (ca, sa) = map_uo_a.get(&k).copied().unwrap_or((0, 0));
            let (cb, sb) = map_uo_b.get(&k).copied().unwrap_or((0, 0));
            TypeDiffRow {
                type_name: k,
                count_a: ca,
                count_b: cb,
                delta_count: cb as isize - ca as isize,
                size_a: sa,
                size_b: sb,
                delta_size: sb as i64 - sa as i64,
                retained_a: sa,
                retained_b: sb,
                delta_retained: sb as i64 - sa as i64,
            }
        })
        .collect();
    unity_object_types.sort_by(|x, y| y.delta_size.abs().cmp(&x.delta_size.abs()));

    // Managed Heap Types diff (including Retained Size from DominatorTree!)
    let mt_a = a.dominator.summarize_by_type(&a.graph, &a.raw);
    let mt_b = b.dominator.summarize_by_type(&b.graph, &b.raw);
    let mut mt_keys: FxHashSet<String> = FxHashSet::default();
    let mut map_mt_a = FxHashMap::default();
    let mut map_mt_b = FxHashMap::default();
    for t in mt_a {
        mt_keys.insert(t.type_name.clone());
        map_mt_a.insert(t.type_name, (t.instance_count, t.shallow_size, t.retained_size));
    }
    for t in mt_b {
        mt_keys.insert(t.type_name.clone());
        map_mt_b.insert(t.type_name, (t.instance_count, t.shallow_size, t.retained_size));
    }
    let mut managed_types: Vec<TypeDiffRow> = mt_keys
        .into_iter()
        .map(|k| {
            let (ca, sa, ra) = map_mt_a.get(&k).copied().unwrap_or((0, 0, 0));
            let (cb, sb, rb) = map_mt_b.get(&k).copied().unwrap_or((0, 0, 0));
            TypeDiffRow {
                type_name: k,
                count_a: ca,
                count_b: cb,
                delta_count: cb as isize - ca as isize,
                size_a: sa,
                size_b: sb,
                delta_size: sb as i64 - sa as i64,
                retained_a: ra,
                retained_b: rb,
                delta_retained: rb as i64 - ra as i64,
            }
        })
        .collect();
    managed_types.sort_by(|x, y| y.delta_retained.abs().cmp(&x.delta_retained.abs()));

    // Newly allocated Native Objects when same_session is true
    let mut new_native_objects = Vec::new();
    if same_session {
        let existing_ids: FxHashSet<i64> =
            a.raw.native_objects.iter().map(|n| n.instance_id).collect();
        for nobj in &b.raw.native_objects {
            if !existing_ids.contains(&nobj.instance_id) {
                let tname = b
                    .raw
                    .native_types
                    .get(nobj.native_type_index)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "NativeObject".to_string());
                new_native_objects.push((nobj.instance_id, tname, nobj.name.clone(), nobj.size));
            }
        }
        new_native_objects.sort_by(|x, y| y.3.cmp(&x.3));
        let screenshot_objs: Vec<&(i64, String, String, u64)> = new_native_objects
            .iter()
            .filter(|o| o.2.starts_with("ProfilerScreenshot"))
            .collect();
        if !screenshot_objs.is_empty() {
            let ss_bytes: u64 = screenshot_objs.iter().map(|o| o.3).sum();
            warnings.push(format!(
                "Target B includes {} Unity Profiler capture-screenshot RenderTexture(s) ({}) — profiler capture overhead rather than gameplay leak.",
                screenshot_objs.len(),
                crate::unity_views::format_bytes(ss_bytes)
            ));
        }
    }

    SnapshotDiffReport {
        snapshot_a_name: a.raw.source_name.clone(),
        snapshot_b_name: b.raw.source_name.clone(),
        same_session,
        total_committed_a: sum_a.total_committed,
        total_committed_b: sum_b.total_committed,
        delta_committed: sum_b.total_committed as i64 - sum_a.total_committed as i64,
        categories,
        unity_object_types,
        managed_types,
        new_native_objects,
        warnings,
    }
}
