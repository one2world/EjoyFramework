//! Mutually exclusive views. Never sum allocator/region or root summaries
//! with allocation rows. Inspect column coverage before accepting default zeros.
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use unity_analysis::snap::snapshot::RawSnapshotData;
use unity_snap_format::{EntryType as E, SnapshotReader};

pub(super) fn report(raw: &RawSnapshotData, reader: &SnapshotReader) -> Result<Value> {
    build(raw, |e| reader.entry_count(e))
}

fn build(raw: &RawSnapshotData, count: impl Fn(E) -> usize) -> Result<Value> {
    let mut roots = HashMap::new();
    for r in &raw.native_roots {
        // ID zero is the unassigned sentinel; do not charge it to System.
        if r.id != 0 {
            roots
                .entry(r.id)
                .and_modify(|v| *v = None)
                .or_insert(Some(r));
        }
    }
    let mut groups: BTreeMap<(&str, &str), (u64, Vec<Value>)> = BTreeMap::new();
    let n = raw.native_allocations.len();
    if n > 0 && count(E::NativeAllocations_Size) == n {
        for a in &raw.native_allocations {
            let root = roots.get(&a.root_reference_id).copied().flatten();
            let site = raw
                .native_sites
                .get(&a.allocation_site_id)
                .filter(|_| a.allocation_site_id != 0);
            let label = site
                .and_then(|s| s.memory_label_index)
                .and_then(|i| raw.native_labels.get(i));
            let region = raw.native_regions.get(a.memory_region_index as usize);
            let key = root
                .map(|r| ("root", r.area_name.trim()))
                .filter(|k| !k.1.is_empty())
                .or_else(|| {
                    label
                        .map(|l| ("label", l.name.trim()))
                        .filter(|k| !k.1.is_empty())
                })
                .or_else(|| {
                    region
                        .map(|r| ("region", r.name.trim()))
                        .filter(|k| !k.1.is_empty())
                })
                .unwrap_or(("unknown", ""));
            let (size, records) = groups.entry(key).or_default();
            *size = size
                .checked_add(a.size)
                .ok_or_else(|| anyhow::anyhow!("allocation size overflow"))?;
            records.push(
                json!({"id":a.index,"address":format!("0x{:X}",a.address),"bytes":a.size,
                "root":root.map(|r|&r.object_name),"region":region.map(|r|&r.name),
                "site":(a.allocation_site_id!=0).then(||a.allocation_site_id.to_string())}),
            );
        }
        let mut stacks = HashMap::new();
        for site in raw
            .native_sites
            .values()
            .filter(|s| !s.callstack_symbols.is_empty())
        {
            stacks.insert(
                site.id.to_string(),
                site.callstack_symbols
                    .iter()
                    .map(|key| {
                        raw.native_symbols
                            .get(key)
                            .cloned()
                            .unwrap_or_else(|| format!("0x{key:X}"))
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let mut rows:Vec<_>=groups.into_iter().map(|((source,name),(bytes,records))|json!({ "source":source,"name":name,"bytes":bytes,"records":records })).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r["bytes"].as_u64()));
        return Ok(json!({"mode":"records","groups":rows,"stacks":stacks,"count":n}));
    }
    // Show one available summary basis, preserving individual entries.
    let mut rows = vec![];
    let mode = if !raw.native_roots.is_empty()
        && count(E::NativeRootReferences_AccumulatedSize) == raw.native_roots.len()
    {
        for r in &raw.native_roots {
            rows.push(json!({"name":format!("{} / {} #{}",r.area_name,r.object_name,r.id),"bytes":r.accumulated_size}));
        }
        "roots"
    } else if !raw.native_allocators.is_empty()
        && count(E::NativeAllocatorInfo_UsedSize) == raw.native_allocators.len()
    {
        for a in &raw.native_allocators {
            rows.push(json!({"name":a.name,"bytes":a.used_size}));
        }
        "allocators"
    } else if !raw.native_regions.is_empty()
        && count(E::NativeMemoryRegions_AddressSize) == raw.native_regions.len()
    {
        for r in &raw.native_regions {
            rows.push(json!({"name":format!("{} #{}",r.name,r.index),"bytes":r.address_size}));
        }
        "regions"
    } else {
        "missing"
    };
    rows.sort_by_key(|r| std::cmp::Reverse(r["bytes"].as_u64()));
    Ok(json!({"mode":mode,"groups":rows,"incomplete":n>0||count(E::NativeAllocations_Size)>0}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_analysis::snap::snapshot::NativeAllocation;
    #[test]
    fn independent_bases() -> Result<()> {
        let mut raw = RawSnapshotData::load_bytes(
            "fixture",
            unity_snap_format::build_synthetic_unity_snapshot(true),
        )?;
        raw.native_allocations = vec![NativeAllocation {
            index: 0,
            memory_region_index: -1,
            root_reference_id: 0,
            allocation_site_id: 0,
            address: 123,
            size: 113,
            overhead_size: 5,
            padding_size: 4,
        }];
        let record = build(&raw, |_| 1)?;
        assert_eq!(record["groups"][0]["bytes"], 113);
        assert_eq!(record["groups"][0]["source"], "unknown");
        assert_eq!(build(&raw, |_| 0)?["mode"], "missing");
        raw.native_allocations.clear();
        let fallback = build(&raw, |e| {
            if e == E::NativeRootReferences_AccumulatedSize {
                raw.native_roots.len()
            } else {
                0
            }
        })?;
        assert_eq!(fallback["mode"], "roots");
        assert!(fallback["groups"][0].get("records").is_none());
        assert_eq!(build(&raw, |_| 0)?["mode"], "missing");
        Ok(())
    }
}
