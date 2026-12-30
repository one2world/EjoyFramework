//! Local schema-v1 adapter. Call tree construction belongs to ios-xtools.
use super::{json_ok, HttpRequest};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Serialize, Deserialize)]
struct Node {
    #[serde(skip)]
    system_frame: bool,
    #[serde(default)]
    kind: Option<String>,
    parent: Option<usize>,
    symbol: String,
    named: bool,
    module: Option<String>,
    uuid: Option<String>,
    offset: Option<String>,
    bytes: u64,
    count: u64,
    self_bytes: u64,
    self_count: u64,
}
#[derive(Deserialize)]
struct Graph {
    nodes: Vec<Node>,
    #[serde(flatten)]
    meta: Value,
    #[serde(skip)]
    children: Vec<Vec<usize>>,
}
impl Graph {
    fn read(data: &[u8]) -> Result<Self> {
        let mut g: Self = serde_json::from_slice(data)?;
        ensure!(
            g.meta["schema"] == 1
                && g.meta["root"] == 0
                && (g.meta["basis"] == "malloc+charged_vm"
                    || (g.meta["platform"] == "Android"
                        && matches!(
                            g.meta["basis"].as_str(),
                            Some(
                                "rss"
                                    | "requested"
                                    | "usable"
                                    | "app_rss"
                                    | "collector_rss"
                                    | "anon_pss_map" | "anon_pss_prot"
                                    | "system_pss_map" | "system_pss_state"
                                    | "sampled_live_top" | "file" | "anon" | "gpu" | "sampled_live"
                            )
                        )))
                && !g.nodes.is_empty(),
            "Unsupported graph schema"
        );
        g.children = vec![vec![]; g.nodes.len()];
        for (i, n) in g.nodes.iter().enumerate().skip(1) {
            let p = n.parent.context("Missing parent")?;
            ensure!(p < i, "Invalid parent order");
            g.children[p].push(i);
        }
        for (i, kids) in g.children.iter_mut().enumerate() {
            kids.sort_by_key(|&j| std::cmp::Reverse(g.nodes[j].bytes));
            let node = &g.nodes[i];
            ensure!(
                kids.iter()
                    .try_fold(node.self_bytes, |sum, &j| sum.checked_add(g.nodes[j].bytes))
                    == Some(node.bytes)
                    && kids
                        .iter()
                        .try_fold(node.self_count, |sum, &j| sum.checked_add(g.nodes[j].count))
                        == Some(node.count),
                "Tree totals disagree"
            );
        }
        // Only the validated tree can define the denominator. Preserve independent ledgers.
        g.meta["bytes"] = json!(g.nodes[0].bytes);
        g.meta["count"] = json!(g.nodes[0].count);
        let (source,evidence)=source_direction(&g);
        g.meta["source_direction"]=json!(source);
        g.meta["direction_evidence"]=json!(evidence);
        Ok(g)
    }
}
// The legacy system ledger stores [mapping class, recorded frames..., syscall]
// or [mapping class, missing reason]. Project only the former into the detail
// view. Keep the original graph, interval ledger and budget inputs untouched.
fn system_frames(source: &Graph) -> Result<Graph> {
    let m = &source.meta;
    ensure!(m["platform"]=="Android" && matches!(m["basis"].as_str(),Some("system_pss_map"|"system_pss_state"))
        && m["source_direction"]=="forward", "Expected a forward system ledger");
    let empty = |mut n: Node, parent| {
        n.parent=parent;
        n.bytes=0; n.count=0; n.self_bytes=0; n.self_count=0;
        n
    };
    let mut nodes=vec![empty(source.nodes[0].clone(),None)];
    let mut children=vec![Vec::new()];
    let mut edges=HashMap::new();
    let mut meta=m.clone();
    let mut ranges=Vec::new();
    let mut remaining:Vec<_>=source.nodes.iter().map(|n|(n.self_bytes,n.self_count)).collect();
    let mut classes=std::collections::BTreeMap::<String,u64>::new();
    for row in meta["vm_intervals"].as_array_mut().context("Missing interval ledger")? {
        let addr=|i:usize| -> Result<u64> {
            Ok(u64::from_str_radix(row[i].as_str().context("Missing address")?.trim_start_matches("0x"),16)?)
        };
        let (lo,hi)=(addr(1)?,addr(2)?);
        ensure!(lo<hi,"Empty interval");
        ranges.push((lo,hi));
        let size=row[3].as_u64().context("Missing PSS")?;
        let mut ids=Vec::new();
        let mut prev=0;
        for x in row[0].as_array().context("Missing interval path")? {
            let id=usize::try_from(x.as_u64().context("Invalid interval node")?)?;
            ensure!(source.nodes.get(id).is_some_and(|n| n.parent==Some(prev)), "Broken interval path");
            ids.push(id);
            prev=id;
        }
        ensure!(ids.len()>=2,"Incomplete interval path");
        let (bytes,count)=&mut remaining[prev];
        ensure!(*bytes>=size && *count>0,"Interval weight mismatch");
        *bytes-=size; *count-=1;
        let class=&source.nodes[ids[0]];
        ensure!(!class.named && class.offset.is_none() && class.module.as_deref().unwrap_or("").is_empty(),"Invalid mapping class");
        *classes.entry(class.symbol.clone()).or_default()+=size;
        let end=&source.nodes[prev];
        let mut path=Vec::new();
        if ids.len()==2 && end.symbol.starts_with("未归因 · ") {
            row[0]=json!([]);
        } else {
            ensure!(ids.len()>2 && end.module.as_deref()==Some("系统调用") && row[5]==end.symbol,"Unrecognized event boundary");
            nodes[0].bytes+=size; nodes[0].count+=1;
            let mut parent=0;
            for &id in &ids[1..ids.len()-1] {
                let n=&source.nodes[id];
                ensure!(n.offset.is_some() && n.module.as_deref().is_some_and(|s| !s.is_empty()),"Missing frame identity");
                // A return PC identifies a call site, not a distinct named function.
                // Keep raw offsets on the evidence graph, never label a merged
                // function with just the first PC we happened to encounter.
                let key=system_frame_key(n);
                let index=*edges.entry((parent,key)).or_insert_with(|| {
                    let j=nodes.len();
                    let mut projected=empty(n.clone(),Some(parent));
                    projected.system_frame=true;
                    if projected.named { projected.offset=None; }
                    nodes.push(projected);
                    children.push(Vec::new());
                    children[parent].push(j);
                    j
                });
                nodes[index].bytes+=size; nodes[index].count+=1;
                path.push(index);
                parent=index;
            }
            nodes[parent].self_bytes+=size; nodes[parent].self_count+=1;
            row[0]=json!(path);
        }
        row.as_array_mut().unwrap().push(json!(class.symbol));
    }
    ranges.sort_unstable();
    ensure!(ranges.windows(2).all(|r|r[0].1<=r[1].0),"Overlapping PSS intervals");
    let sys=&m["system_vm"];
    ensure!(remaining.iter().all(|&v| v==(0,0)) && sys["linked"]==nodes[0].bytes &&
        sys["unknown"]==source.nodes[0].bytes-nodes[0].bytes &&
        sys["smaps"].as_u64().and_then(|k|k.checked_mul(1024))==Some(source.nodes[0].bytes),"PSS reconciliation failed");
    if let Some(split) = sys.get("split").filter(|v| !v.is_null()) {
        let classified = split["system_only"].as_u64().context("Missing system-only bytes")?;
        let missing = split["missing"].as_u64().context("Missing unknown bytes")?;
        ensure!(classified.checked_add(missing) == sys["unknown"].as_u64()
            && sys["unknown"].is_u64(), "Unlinked PSS split does not reconcile");
    }
    for kids in &mut children {kids.sort_by_key(|&i|std::cmp::Reverse(nodes[i].bytes));}
    meta["mapping_classes"]=json!(classes);
    meta["bytes"]=json!(nodes[0].bytes);
    meta["count"]=json!(nodes[0].count);
    meta["nodes_count"]=json!(nodes.len());
    meta["confidence"]=json!("仅主进程已关联帧的 smaps PSS，未关联区间见内存明细");
    Ok(Graph{nodes,children,meta})
}

type Cache = VecDeque<(PathBuf, Arc<Graph>)>;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
fn graph(dir: &Path, id: &str, frames: bool) -> Result<Arc<Graph>> {
    ensure!(
        id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid graph ID"
    );
    let file = dir.join(format!("{}.json", id.to_ascii_lowercase()));
    let key=if frames {file.with_extension("frames")} else {file.clone()};
    let cache = CACHE.get_or_init(Default::default);
    let lookup = |entries: &mut Cache| {
        let index = entries.iter().position(|(p, _)| *p == key)?;
        let entry = entries.remove(index)?;
        let hit = entry.1.clone();
        entries.push_front(entry);
        Some(hit)
    };
    if let Some(hit) = lookup(&mut cache.lock().unwrap()) {
        return Ok(hit);
    }
    let g = Arc::new(if frames {
        let raw = graph(dir, id, false)?;
        system_frames(&raw)?
    } else {
        Graph::read(&fs::read(&file)?)?
    });
    let mut entries = cache.lock().unwrap();
    if let Some(hit) = lookup(&mut entries) {
        return Ok(hit);
    }
    entries.push_front((key, g.clone()));
    entries.truncate(4); // Both sources and both frame projections during comparison.
    Ok(g)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    label: String,
    module: String,
    exact: Option<String>,
    prefix: Option<String>,
    #[serde(default)]
    ancestors: Vec<String>,
    metric: String,
    limit: Option<u64>,
}
fn evaluate(g: &Graph, r: &Rule) -> Result<Value> {
    ensure!(
        !r.module.is_empty()
            && r.exact.is_some() != r.prefix.is_some()
            && r.exact
                .as_ref()
                .or(r.prefix.as_ref())
                .is_some_and(|s| !s.is_empty()),
        "Set module and exactly one non-empty function selector"
    );
    ensure!(
        matches!(r.metric.as_str(), "bytes" | "count"),
        "Metric must be bytes or count"
    );
    ensure!(g.meta["frame_counts"]!=false || r.metric=="bytes","采样树无逐帧次数");
    let mut covered = vec![false; g.nodes.len()];
    let mut hits = 0;
    let mut amount = 0u64;
    let mut examples = vec![];
    let mut incomplete = false;
    let mut images = std::collections::HashSet::new();
    // An inverted recording stores callers below callees. Walk each self
    // contribution from its outermost caller and charge the first matching frame.
    if g.meta["source_direction"]=="inverted" {
        for (i,leaf) in g.nodes.iter().enumerate().skip(1) {
            if leaf.self_bytes==0 && leaf.self_count==0 { continue; }
            let mut ancestors=Vec::new();
            let mut cur=i;
            while cur!=0 {
                let n=&g.nodes[cur];
                if n.module.as_deref()==Some(&r.module) {
                    if !n.named { incomplete=true; }
                    else if (r.exact.as_ref()==Some(&n.symbol) || r.prefix.as_ref().is_some_and(|p|n.symbol.starts_with(p)))
                        && ancestors.ends_with(&r.ancestors) {
                        images.insert(n.uuid.as_deref());
                        if !covered[cur] {
                            hits+=1;
                            covered[cur]=true;
                            if examples.len()<5 { examples.push(json!({"id":cur,"symbol":n.symbol,"module":n.module,"offset":n.offset})); }
                        }
                        amount+=if r.metric=="bytes"{leaf.self_bytes}else{leaf.self_count};
                        break;
                    }
                }
                if n.named {ancestors.push(n.symbol.clone());}
                else {ancestors.clear();if !r.ancestors.is_empty(){incomplete=true;}}
                cur=n.parent.context("Missing caller")?;
            }
        }
    } else {
    for (i, n) in g.nodes.iter().enumerate().skip(1) {
        if n.parent.is_some_and(|p| covered[p]) {
            covered[i] = true;
            continue;
        }
        if n.module.as_deref() != Some(&r.module) {
            continue;
        }
        if !n.named {
            incomplete = true;
            continue;
        }
        if !(r.exact.as_ref() == Some(&n.symbol)
            || r.prefix.as_ref().is_some_and(|s| n.symbol.starts_with(s)))
        {
            continue;
        }
        let mut p = n.parent;
        let mut matches = true;
        for a in r.ancestors.iter().rev() {
            if let Some(j) = p {
                let parent = &g.nodes[j];
                if !parent.named && j != 0 {
                    incomplete = true;
                }
                if !parent.named || parent.symbol != *a {
                    matches = false;
                    break;
                }
                p = parent.parent;
            } else {
                matches = false;
                break;
            }
        }
        if !matches {
            continue;
        }
        images.insert(n.uuid.as_deref());
        covered[i] = true;
        hits += 1;
        amount += if r.metric == "bytes" {
            n.bytes
        } else {
            n.count
        };
        if examples.len() < 5 {
            examples.push(json!({"id":i,"symbol":n.symbol,"module":n.module,"offset":n.offset}));
        }
    }
    }
    let known = hits > 0 && images.len() == 1 && !images.contains(&None);
    let status = match r.limit {
        _ if !known => "未评估",
        Some(l) if amount > l => "超限",
        Some(_)
            if !incomplete
                && g.meta["unresolved"] == 0
                && g.meta["no_stack_malloc_count"] == 0
                && g.meta["no_stack_vm_count"] == 0 =>
        {
            "达标"
        }
        _ => "未评估",
    };
    Ok(
        json!({"label":r.label,"metric":r.metric,"limit":r.limit,"observed":known.then_some(amount),"hits":hits,
   "status":status,"examples":examples,"module":r.module,"selector":r.exact.clone().unwrap_or_else(||format!("{}*",r.prefix.as_deref().unwrap_or(""))),"ancestors":r.ancestors}),
    )
}
// File IDs are content hashes. Cache only complete reports, so installing a
// missing XTool repairs old archives without a re-import or editing the graph.
pub(super) fn xtools_dir() -> Result<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("UNITY_PROFILER_XTOOLS_DIR") {
        let path = std::path::PathBuf::from(dir);
        ensure!(path.is_absolute() && path.is_dir(), "UNITY_PROFILER_XTOOLS_DIR 需指向现有绝对目录");
        return Ok(path);
    }
    Ok(std::env::current_exe()?.parent().context("找不到 XTools 目录")?.to_owned())
}

pub(super) fn xtool(name: &str) -> Result<std::path::PathBuf> {
    Ok(xtools_dir()?.join(format!("{name}{}",std::env::consts::EXE_SUFFIX)))
}

fn ios_reports(dir: &Path, id: &str) -> Result<Value> {
    ensure!(id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid graph ID");
    let file = dir.join(format!("{id}.memgraph"));
    ensure!(file.is_file() && !file.is_symlink(), "缺少原始 .memgraph");
    let cache = dir.join(format!("{id}.xtools-v1"));
    if let Ok(bytes) = fs::read(&cache) {
        if let Ok(report) = serde_json::from_slice::<Value>(&bytes) {
            return Ok(report);
        }
    }
    let bin = xtools_dir()?;
    let out = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .args(["-I", "-B", "-c", include_str!("../../../tools/memgraph/ios_details.py")])
        .arg(file).arg(bin).output().context("无法启动 XTools 明细解析器")?;
    ensure!(out.status.success(), "无法解析 XTools 输出");
    let report: Value = serde_json::from_slice(&out.stdout)?;
    if report["footprint"]["bytes"].is_u64() && report["vmmap"]["regions"].is_array() {
        let tmp = dir.join(format!(".{id}-{}-{:?}.xtmp", std::process::id(), std::thread::current().id()));
        if fs::write(&tmp, &out.stdout).is_ok() && fs::rename(&tmp, cache).is_err() {
            let _ = fs::remove_file(tmp);
        }
    }
    Ok(report)
}

fn ios_footprint(dir: &Path, row: &mut Value) {
    if row["source"] != "ios-xtools.memgraph" || row["footprint_source"] == "xfootprint" {
        return;
    }
    let Some(id) = row["id"].as_str() else { return };
    let embedded = row["footprint"].as_u64();
    if let Ok(report) = ios_reports(dir, id) {
        if let Some(bytes) = report["footprint"]["bytes"].as_u64() {
            if let Some(raw) = embedded { row["embedded_phys_footprint"] = json!(raw); }
            row["footprint"] = json!(bytes);
            row["footprint_source"] = json!("xfootprint");
            if row["missing"].is_object() {
                row["missing"]["footprint"] = json!(false);
            }
        }
    }
}

fn summary(dir: &Path, id: &str, g: &Graph) -> Result<Value> {
    let mut v = g.meta.clone();
    if let Some(m) = v.as_object_mut() {
        m.remove("corrections");
    }
    v["id"] = json!(id);
    v["nodes_count"] = json!(g.nodes.len());
    if let (Some(project), Some(platform), Some(model)) = (
        v["project"].as_str(),
        v["platform"].as_str(),
        v["model"].as_str(),
    ) {
        let cfg = dir.parent().unwrap().join("memgraph-budget.json");
        if cfg.exists() {
            let Ok(data) = fs::read(cfg)
                .ok()
                .map(|b| serde_json::from_slice::<Value>(&b))
                .transpose()
            else {
                v["config_error"] = json!("配置不可解析");
                return Ok(v);
            };
            let Some(data) = data else { return Ok(v) };
            let Some(tiers) = data["projects"][project]["platforms"][platform].as_object() else {
                return Ok(v);
            };
            let mut matching = tiers.iter().filter(|(_, tier)| {
                tier["models"]
                    .as_array()
                    .is_some_and(|ms| ms.iter().any(|m| m == model))
                    && ["source", "basis", "domain", "sampling", "observation"]
                        .iter()
                        .all(|&k| !v[k].is_null() && tier[k] == v[k])
            });
            let Some((tier, config)) = matching.next() else {
                return Ok(v);
            };
            if matching.next().is_some() {
                v["config_error"] = json!("机型匹配多个档位，未评估");
                return Ok(v);
            }
            v["tier"] = json!(tier);
            if let Some(rules) = config["rules"].as_array() {
                let mut results = vec![];
                for item in rules {
                    match serde_json::from_value::<Rule>(item.clone())
                        .map_err(anyhow::Error::from)
                        .and_then(|r| evaluate(g, &r))
                    {
                        Ok(row) => results.push(row),
                        Err(e) => results.push(json!({"label":e.to_string(),"status":"无效配置"})),
                    }
                }
                v["budgets"] = json!(results);
            }
        }
    }
    Ok(v)
}
pub(super) fn import(dir: &Path, data: &[u8], filename: Option<&str>, captured: Option<&str>) -> Result<Value> {
    ensure!(
        data.starts_with(b"MEMGRAPH") || data.starts_with(b"bplist00"),
        "Expected a raw .memgraph archive"
    );
    let captured = captured.map(|time|time.parse::<chrono::DateTime<chrono::Utc>>()).transpose()?;
    let id = unity_analysis::store::sha256_hex(data);
    let target = dir.join(format!("{id}.json"));
    if !target.exists() {
        fs::create_dir_all(dir)?;
        let stage = dir.join(format!(".{id}-{:?}", std::thread::current().id()));
        fs::create_dir(&stage)?;
        let result = (|| -> Result<()> {
            let path = stage.join("input.memgraph");
            fs::write(&path, data)?;
            let exe = xtool("up-memgraph-export")?;
            let out = Command::new(exe)
                .arg(&path)
                .env_clear()
                .output()
                .context("Run python3 tools/memgraph/build.py for this server profile")?;
            ensure!(
                out.status.success(),
                "无法解析此 Memory Graph 或缺少可读的调用栈"
            );
            let g = Graph::read(&out.stdout)?;
            fs::write(stage.join("tree"), out.stdout)?;
            fs::write(
                stage.join("summary"),
                serde_json::to_vec(&summary(dir, &id, &g)?)?,
            )?;
            fs::rename(path, dir.join(format!("{id}.memgraph")))?;
            fs::rename(stage.join("tree"), &target)?;
            fs::rename(stage.join("summary"), dir.join(format!("{id}.summary")))?;
            Ok(())
        })();
        let _ = fs::remove_dir_all(&stage);
        result?;
    }
    let index = dir.join(format!("{id}.summary"));
    let mut info: Value = serde_json::from_slice(&fs::read(&index)?)?;
    ios_footprint(dir, &mut info);
    if let Some(name) = filename.filter(|n| !n.is_empty()) { info["filename"] = json!(name); }
    if info["captured"].as_str().unwrap_or("").is_empty() {
        if let Some(time) = captured { info["captured"] = json!(time); }
    }
    let tmp = dir.join(format!(".{id}-{:?}.tmp", std::thread::current().id()));
    fs::write(&tmp, serde_json::to_vec(&info)?)?;
    fs::rename(tmp, index)?;
    Ok(json!({"id":id}))
}
// Keys never contain absolute PCs. An unsigned, unidentified image stays side-specific.
fn source_direction(g: &Graph) -> (&'static str, &'static str) {
    for meta in [&g.meta, &g.meta["export_options"], &g.meta["capture_parameters"]] {
        if let Some(invert) = meta["invert"].as_bool() {
            return (if invert { "inverted" } else { "forward" }, "explicit");
        }
        for key in ["source_direction", "direction"] {
            match meta[key].as_str() {
                Some("inverted" | "reverse" | "leaf_to_root") => return ("inverted", "explicit"),
                Some("forward" | "root_to_leaf") => return ("forward", "explicit"),
                _ => {}
            }
        }
    }
    let (mut allocations, mut callers, mut unknown) = (0,0,0);
    let mut pending=g.children[0].clone();
    while let Some(i)=pending.pop() {
        let n=&g.nodes[i];
        if matches!(n.kind.as_deref(),Some("root"|"process"|"module"|"image"|"thread"|"wrapper"))
            || (!n.named && matches!(n.symbol.as_str(),"[root]"|"Root"|"[process]"|"[module]")) {
            if n.self_bytes>0 || g.children[i].is_empty() { unknown+=1; }
            pending.extend_from_slice(&g.children[i]);
            continue;
        }
        let compact_frame=matches!(n.kind.as_deref(),Some("frame"|"native_frame")) && n.symbol.contains('!');
        let name=if compact_frame {
            n.symbol.split_once('!').unwrap().1.split(" +0x").next().unwrap().split(" PC 0x").next().unwrap()
        } else { n.symbol.as_str() };
        if (!n.named && !compact_frame) || name.is_empty() || ["0x","+0x","PC 0x","!!!","[","<"].iter().any(|s|name.starts_with(*s)) || name=="unknown" {
            unknown+=1;
        } else if matches!(name.trim_start_matches('_'),
            "malloc"|"calloc"|"realloc"|"reallocarray"|"aligned_alloc"|"memalign"|"posix_memalign"|
            "valloc"|"malloc_zone_malloc"|"malloc_zone_calloc"|"malloc_zone_realloc"|
            "malloc_zone_memalign"|"malloc_zone_malloc_instrumented_or_legacy"|
            "mmap"|"mmap64"|"vm_allocate"|"mach_vm_allocate"|"operator new"|"operator new[]"|
            "operator new(unsigned long)"|"operator new[](unsigned long)"|"Znwm"|"Znam") {
            allocations+=1;
        } else { callers+=1; }
    }
    match (allocations,callers,unknown) {
        (1..,0,0) => ("inverted","inferred"),
        (0,1..,0) => ("forward","inferred"),
        _ => ("forward","fallback"),
    }
}

fn oriented_rows(a:&Graph,b:Option<&Graph>,pa:Option<&String>,pb:Option<&String>,direction:&str)->Result<Vec<Value>> {
    ensure!(matches!(direction,"inverted"|"forward"),"Invalid direction");
    let flip_a=a.meta["source_direction"]!=direction;
    let flip_b=b.map_or(flip_a,|g|g.meta["source_direction"]!=direction);
    let parent=|path:Option<&String>| ->Result<Option<usize>> {
        path.map(|s|s.trim_end_matches('.').rsplit('.').next().filter(|s|!s.is_empty()).unwrap_or("0").parse().map_err(Into::into)).transpose()
    };
    if flip_a && flip_b {return inverted_rows(a,b,pa,pb);}
    if !flip_a && !flip_b {return rows(a,b,parent(pa)?,parent(pb)?);}
    let b=b.context("Missing B")?;
    // Normalize each side independently before joining siblings. Do not match ambiguous duplicates.
    let mut left=if flip_a {inverted_rows(a,Some(b),pa,None)?} else {rows(a,Some(b),parent(pa)?,None)?};
    let right=if flip_b {inverted_rows(a,Some(b),None,pb)?} else {rows(a,Some(b),None,parent(pb)?)?};
    let mut positions=HashMap::<String,Vec<usize>>::new();
    let mut freq=HashMap::new();
    for (j,r) in left.iter().enumerate() {
        let i=r["ia"].as_u64().context("Invalid A frame")? as usize;
        positions.entry(frame(&a.nodes[i],"a",i)).or_default().push(j);
    }
    let mut keys=vec![];
    for r in &right {
        let i=r["ib"].as_u64().context("Invalid B frame")? as usize;
        let k=frame(&b.nodes[i],"b",i);
        *freq.entry(k.clone()).or_insert(0)+=1;
        keys.push(k);
    }
    for (r,k) in right.into_iter().zip(keys) {
        if let Some([j])=positions.get(&k).map(Vec::as_slice).filter(|_|freq[&k]==1) {
            left[*j]["ib"]=r["ib"].clone();
            left[*j]["b"]=r["b"].clone();
            if r["kids"]==true {left[*j]["kids"]=json!(true);}
        } else {left.push(r);}
    }
    Ok(left)
}

fn system_frame_key(n: &Node) -> (&Option<String>, &Option<String>, bool, Option<&str>) {
    let identity=if n.named { Some(n.symbol.as_str()) } else { n.offset.as_deref() };
    (&n.module, &n.uuid, n.named, identity)
}

fn frame(n: &Node, side: &str, index: usize) -> String {
    if n.system_frame { return format!("system:{:?}",system_frame_key(n)); }
    match (&n.uuid, &n.offset) {
        (Some(uuid), Some(offset)) => {
            format!("{:?}:{uuid}:{offset}:{}", n.module, if n.named { &n.symbol } else { "" })
        }
        _ => format!("{side}:{index}"),
    }
}
fn rows(a: &Graph, b: Option<&Graph>, pa: Option<usize>, pb: Option<usize>) -> Result<Vec<Value>> {
    if let Some(b) = b {
        // Only compare projected, verified stack bytes at identical cold checkpoints.
        let cold = a.meta["observation"]=="cold_vm" && a.meta["mapping_classes"].is_object()
            && b.meta["mapping_classes"].is_object() && a.meta["checkpoint"].is_string()
            && a.meta["checkpoint"]==b.meta["checkpoint"];
        ensure!(a.meta["platform"]!="Android" || cold || (!a.meta["run"].is_null() && a.meta["run"]==b.meta["run"]), "Android 需要同次进程或可比冷启动检查点");
        ensure!(
            [
                "platform",
                "domain",
                "sampling",
                "source",
                "basis",
                "observation",
                "project",
                "model",
                "build"
            ]
            .iter()
            .all(|&k| !a.meta[k].is_null() && a.meta[k] == b.meta[k]),
            "主镜像构建、项目或机型无法核实一致，未对齐调用路径"
        );
    }
    let mut entries: Vec<[Option<usize>; 2]> = vec![];
    let mut keys = HashMap::<String, Vec<usize>>::new();
    if let Some(p) = pa {
        for &i in a.children.get(p).context("Invalid A parent")? {
            keys.entry(frame(&a.nodes[i], "a", i))
                .or_default()
                .push(entries.len());
            entries.push([Some(i), None]);
        }
    }
    if let (Some(b), Some(p)) = (b, pb) {
        let kids = b.children.get(p).context("Invalid B parent")?;
        let mut freq = HashMap::new();
        for &i in kids {
            *freq.entry(frame(&b.nodes[i], "b", i)).or_insert(0) += 1;
        }
        for &i in kids {
            let k = frame(&b.nodes[i], "b", i);
            if let Some([j]) = keys.get(&k).map(Vec::as_slice).filter(|_| freq[&k] == 1) {
                entries[*j][1] = Some(i);
            } else {
                entries.push([None, Some(i)]);
            }
        }
    }
    Ok(entries.into_iter().map(|[i,j]|{
   let na=i.map(|i|&a.nodes[i]);let nb=j.map(|j|&b.unwrap().nodes[j]);
   json!({"a":na,"b":nb,"ia":i,"ib":j,"kids":i.is_some_and(|i|!a.children[i].is_empty())||j.is_some_and(|j|!b.unwrap().children[j].is_empty())})
 }).collect())
}
// Query a single inverted level. Every own allocation contributes once at
// its terminal frame, including allocations on non-leaf frames.
fn inverted(g: &Graph, path: &str, side: &str) -> Result<Vec<(String, usize, Node, bool)>> {
    let prefix = path.split('.').filter(|x| !x.is_empty())
        .map(str::parse::<usize>).collect::<std::result::Result<Vec<_>,_>>()?;
    ensure!(prefix.len() <= 1024 && prefix.iter().all(|i| *i < g.nodes.len()), "Invalid path");
    let mut result = Vec::new();
    let mut index = HashMap::new();
    'allocations: for (leaf, own) in g.nodes.iter().enumerate() {
        if own.self_bytes == 0 && own.self_count == 0 { continue; }
        let mut pos = leaf;
        for &reference in &prefix {
            if pos == 0 || !same_frame(g,pos,reference) { continue 'allocations; }
            pos = g.nodes[pos].parent.unwrap();
            if pos == 0 { continue 'allocations; }
        }
        let n = &g.nodes[pos];
        let key = frame(n,side,pos);
        let slot = *index.entry(key.clone()).or_insert_with(|| {
            let mut node = n.clone();
            node.bytes=0;
            node.count=0;
            node.self_bytes=0;
            node.self_count=0;
            if pos == 0 { node.symbol="未归属 · Root Self".into(); }
            result.push((key,pos,node,false));
            result.len()-1
        });
        let (_,_,row,kids) = &mut result[slot];
        row.bytes += own.self_bytes;
        row.count += own.self_count;
        if n.parent.unwrap_or(0)==0 {
            row.self_bytes += own.self_bytes;
            row.self_count += own.self_count;
        } else {
            *kids=true;
        }
    }
    Ok(result)
}
fn same_frame(g:&Graph, i:usize, j:usize) -> bool {
    if i==j { return true; }
    let (a,b)=(&g.nodes[i],&g.nodes[j]);
    if a.system_frame || b.system_frame {
        return a.system_frame && b.system_frame && system_frame_key(a)==system_frame_key(b);
    }
    a.uuid.is_some() && a.offset.is_some() && a.uuid==b.uuid && a.offset==b.offset &&
        a.module==b.module && a.named==b.named && (!a.named || a.symbol==b.symbol)
}
fn inverted_rows(a:&Graph,b:Option<&Graph>,pa:Option<&String>,pb:Option<&String>) -> Result<Vec<Value>> {
    rows(a,b,None,None)?;
    let mut result=Vec::new();
    let mut positions=HashMap::new();
    if let Some(path)=pa {
        for (key,i,n,kids) in inverted(a,path,"a")? {
            positions.insert(key,result.len());
            result.push(json!({"ia":i,"a":n,"kids":kids}));
        }
    }
    if let (Some(b),Some(path))=(b,pb) {
        for (key,i,n,kids) in inverted(b,path,"b")? {
            if let Some(&j)=positions.get(&key) {
                result[j]["ib"]=json!(i);
                result[j]["b"]=json!(n);
                if kids { result[j]["kids"]=json!(true); }
            } else {
                result.push(json!({"ib":i,"b":n,"kids":kids}));
            }
        }
    }
    Ok(result)
}

// Advance past subpixel frames even when omitted. Never re-normalize visible children.
fn flame_row(n:&Node, i:usize, x:u64, depth:usize, total:u64, own:u64, context:bool) -> Value {
    let label=if depth==0 { "Root".to_owned() } else if i==0 { "Root Self".into() }
        else if n.named { n.symbol.clone() }
        else { format!("{} + {}",n.module.as_deref().unwrap_or(&n.symbol),n.offset.as_deref().unwrap_or("?")) };
    json!([i,x,depth,total,own,label,n.module,context])
}

fn flame(g:&Graph, focus:usize, width:usize) -> Result<Value> {
    let root=g.nodes.get(focus).context("Invalid frame")?;
    let mut frames=vec![];
    let mut chain=vec![];
    let mut p=root.parent;
    while let Some(i)=p {
        chain.push(i);
        p=g.nodes[i].parent;
    }
    for i in chain.into_iter().rev() {
        let n=&g.nodes[i];
        frames.push(flame_row(n,i,0,frames.len(),n.bytes,n.self_bytes,true));
    }
    let mut pending=vec![(focus,0u64,frames.len())];
    while let Some((i,x,depth))=pending.pop() {
        let n=&g.nodes[i];
        frames.push(flame_row(n,i,x,depth,n.bytes,n.self_bytes,false));
        let mut cursor=x;
        for &j in &g.children[i] {
            let size=g.nodes[j].bytes;
            if size>0 && u128::from(size)*width.clamp(320,4096) as u128>=u128::from(root.bytes) {
                pending.push((j,cursor,depth+1));
            }
            cursor+=size;
        }
    }
    Ok(json!({"total":root.bytes,"frames":frames}))
}

// Carry only the original terminal allocation weight and its current caller.
// Descend into the focus path even when the branch is below one screen pixel.
fn reverse_flame(g:&Graph, path:&str, width:usize) -> Result<Value> {
    let prefix=path.split('.').filter(|x|!x.is_empty()).map(str::parse::<usize>)
        .collect::<std::result::Result<Vec<_>,_>>()?;
    ensure!(prefix.len()<=1024,"Path too deep");
    let root=&g.nodes[0];
    let mut total=root.bytes;
    let mut frames=vec![flame_row(root,0,0,0,total,root.self_bytes,!prefix.is_empty())];
    let leaves:Vec<_>=g.nodes.iter().enumerate().skip(1).filter(|(_,n)|n.self_bytes>0)
        .map(|(i,n)|(i,n.self_bytes)).collect();
    let mut pending=vec![(leaves,0u64,0usize)];
    while let Some((entries,mut x,level))=pending.pop() {
        let mut groups=Vec::new();
        let mut keys=HashMap::new();
        for (i,weight) in entries {
            let n=&g.nodes[i];
            let k=*keys.entry(frame(n,"r",i)).or_insert_with(|| {
                groups.push((i,0u64,0u64,Vec::new()));
                groups.len()-1
            });
            let (_,size,own,next)=&mut groups[k];
            *size+=weight;
            match n.parent {
                Some(j) if j!=0 => next.push((j,weight)),
                _ => *own+=weight,
            }
        }
        if let Some(&id)=prefix.get(level) {
            ensure!(id < g.nodes.len(), "Unknown inverted path");
            groups.retain(|r|same_frame(g, r.0, id));
            ensure!(groups.len()==1,"Unknown inverted path");
            total=groups[0].1;
            x=0;
        }
        groups.sort_by_key(|r|std::cmp::Reverse(r.1));
        for (i,size,own,next) in groups {
            if u128::from(size)*width.clamp(320,4096) as u128>=u128::from(total) {
                frames.push(flame_row(&g.nodes[i],i,x,level+1,size,own,level+1<prefix.len()));
                if !next.is_empty() {pending.push((next,x,level+1));}
                else {ensure!(level+1>=prefix.len(),"Invalid inverted path");}
            }
            x+=size;
        }
    }
    Ok(json!({"total":total,"frames":frames}))
}
pub(super) fn serve(req: &HttpRequest, root: &Path) -> Result<(&'static str, Vec<u8>)> {
    if let Some(site) = req.headers.get("sec-fetch-site") {
        ensure!(
            site == "same-origin" || site == "none",
            "Local workbench only"
        );
    }
    if let Some(origin) = req.headers.get("origin") {
        let host = req.headers.get("host").context("Missing host")?;
        ensure!(
            origin == &format!("http://{host}") || origin == &format!("https://{host}"),
            "Cross-origin access disabled"
        );
    }
    let dir = root.join("memgraphs");
    let q = &req.query;
    let frames=q.get("view").is_some_and(|s|s=="frames");
    let normalized = q.get("id").map(|s| s.to_ascii_lowercase());
    let id = || normalized.as_ref().context("Missing id");
    let parent = |k: &str| q.get(k).map(|v| v.parse::<usize>()).transpose();
    match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/api/memgraph/import") => json_ok(&import(&dir, &req.body, q.get("filename").map(String::as_str), q.get("captured_at_utc").map(String::as_str))?),
        ("GET", "/api/memgraph/ios-details") => {
            json_ok(&ios_reports(&dir, id()?)?)
        }
        ("GET", "/api/memgraph/list") => {
            let mut list = vec![];
            if dir.exists() {
                for f in fs::read_dir(&dir)? {
                    let path = f?.path();
                    if path.extension().is_some_and(|e| e == "summary") {
                        let Ok(mut row) = fs::read(&path).map_err(anyhow::Error::from)
                            .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?)) else {
                            eprintln!("Skipping unreadable summary {}", path.display());
                            continue;
                        };
                        if !row.is_object() || row["id"].as_str()!=path.file_stem().and_then(|v|v.to_str()) {
                            eprintln!("Skipping invalid summary {}", path.display());
                            continue;
                        }
                        row.as_object_mut().unwrap().remove("budgets");
                        ios_footprint(&dir, &mut row);
                        list.push(row);
                    }
                }
            }
            json_ok(&list)
        }
        ("GET", "/api/memgraph/corrections") => {
            let id = id()?;
            ensure!(
                id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
                "Invalid graph ID"
            );
            let v: Value = serde_json::from_slice(&fs::read(dir.join(format!("{id}.json")))?)?;
            ensure!(
                v["platform"] == "Android" && v["basis"] == "rss" && v["corrections"].is_array(),
                "No RSS attribution ledger"
            );
            json_ok(&v["corrections"])
        }
        ("GET", "/api/memgraph/vmas" | "/api/memgraph/meminfo") => {
            let id = id()?;
            ensure!(
                id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
                "Invalid evidence ID"
            );
            let v: Value = serde_json::from_slice(&fs::read(dir.join(format!("{id}.json")))?)?;
            ensure!(
                v["platform"] == "Android" && v["basis"] == "smaps",
                "Expected Android smaps"
            );
            if req.path.ends_with("/meminfo") {
                if !v["memory_info"].is_null() {
                    return json_ok(&v["memory_info"]);
                }
                if v["source"] != "android-tools.smaps" {
                    return json_ok(&Value::Null);
                }
                let key=v["evidence_id"].as_str().context("Missing evidence")?;
                ensure!(key.len()==64 && key.bytes().all(|c| c.is_ascii_hexdigit()),"Invalid evidence ID");
                let raw: Value=serde_json::from_slice(&fs::read(dir.join(format!("{key}.evidence")))?)?;
                return json_ok(&json!({"totals":raw["totals"],"categories":raw["categories"],"app_summary":raw["app_summary"]}));
            }
            json_ok(&v["vmas"])
        }
        ("GET", "/api/memgraph/vm-detail") => {
            let key=id()?;
            let g=graph(&dir,key,true)?;
            let path=dir.join(format!("{key}.vm-detail"));
            if !path.exists() { return json_ok(&Value::Null); }
            let data=fs::read(path)?;
            #[derive(Deserialize)]
            struct Index { id:String, run:String, pid:u64, start_ticks:u64 }
            let index:Index=serde_json::from_slice(&data)?;
            ensure!(index.id==*key && g.meta["run"]==index.run && g.meta["pid"]==index.pid &&
                g.meta["start_ticks"]==index.start_ticks, "Wrong VM evidence");
            Ok(("application/json; charset=utf-8",data))
        }
        ("GET", "/api/memgraph/summary") => {
            let g = graph(&dir, id()?, false)?;
            let mut v=summary(&dir, id()?, &g)?;
            // Import metadata can be newer than the immutable graph or its cache.
            if let Some(index) = fs::read(dir.join(format!("{}.summary",id()?))).ok()
                .and_then(|b|serde_json::from_slice::<Value>(&b).ok()).filter(|row|row["id"]==v["id"]) {
                for key in ["filename","captured"] {
                    if let Some(value)=index[key].as_str().filter(|s|!s.is_empty()) {
                        v[key]=json!(value);
                    }
                }
            }
            ios_footprint(&dir, &mut v);
            if frames {
                let tree=graph(&dir,id()?,true)?;
                // Inverted rows reference representative nodes under different parents.
                let mut canonical=HashMap::new();
                let ids:Vec<_>=tree.nodes.iter().enumerate().map(|(i,n)|
                    *canonical.entry(system_frame_key(n)).or_insert(i)).collect();
                v["frame_ids"]=json!(ids);
                for key in ["mapping_classes","vm_intervals","bytes","count","nodes_count","confidence"] {
                    v[key]=tree.meta[key].clone();
                }
            }
            json_ok(&v)
        }
        ("GET", "/api/memgraph/flame") => {
            let g=graph(&dir,id()?,frames)?;
            if let Some(path)=q.get("reverse") {
                return json_ok(&reverse_flame(&g,path,parent("width")?.unwrap_or(1200))?);
            }
            json_ok(&flame(&g,parent("focus")?.unwrap_or(0),parent("width")?.unwrap_or(1200))?)
        }
        ("GET", "/api/memgraph/children") => {
            let a = graph(&dir, id()?, frames)?;
            let b = q.get("b").map(|v| graph(&dir, v, frames)).transpose()?;
            if let Some(direction)=q.get("direction") {
                return json_ok(&oriented_rows(&a,b.as_deref(),q.get("pa"),q.get("pb"),direction)?);
            }
            if q.contains_key("invert") {
                return json_ok(&inverted_rows(&a,b.as_deref(),q.get("pa"),q.get("pb"))?);
            }
            json_ok(&rows(&a, b.as_deref(), parent("pa")?, parent("pb")?)?)
        }
        _ => anyhow::bail!("Unknown graph endpoint"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn direction_sample(first:&str, second:&str, invert:Option<bool>) -> Graph {
        let make=|p:Option<usize>,name:&str,size:u64,own:u64|json!({
            "parent":p,"symbol":name,"named":true,"uuid":"fixture","module":"App","offset":name,
            "bytes":size,"self_bytes":own,"count":size,"self_count":own
        });
        let v=json!({"schema":1,"basis":"requested","root":0,"platform":"Android",
            "model":"Fixture","build":"test","project":"Fixture","source":"test","sampling":"test",
            "domain":"test","observation":"test","run":"one","invert":invert,
            "nodes":[make(None,"Root",42,0),make(Some(0),first,42,0),make(Some(1),second,42,42)]});
        Graph::read(&serde_json::to_vec(&v).unwrap()).unwrap()
    }

    #[test]
    fn system_call_tree_merges_named_sites_but_keeps_image_and_unknown_identity() {
        let mut g=direction_sample("Init()", "Init()", Some(false));
        g.nodes[1].offset=Some("0x10".into());
        g.nodes[2].offset=Some("0x20".into());
        assert!(!same_frame(&g,1,2)); // Original evidence is still site-specific.
        for n in &mut g.nodes[1..] { n.system_frame=true; }
        assert!(same_frame(&g,1,2));
        assert_eq!(frame(&g.nodes[1],"a",1),frame(&g.nodes[2],"a",2));
        g.nodes[2].module=Some("Plugin".into());
        assert!(!same_frame(&g,1,2));
        g.nodes[2].module=g.nodes[1].module.clone();
        g.nodes[2].uuid=Some("other-build".into());
        assert!(!same_frame(&g,1,2));
        g.nodes[2].uuid=g.nodes[1].uuid.clone();
        for n in &mut g.nodes[1..] { n.named=false; }
        assert!(!same_frame(&g,1,2));
        assert_ne!(frame(&g.nodes[1],"a",1),frame(&g.nodes[2],"a",2));
    }

    #[test]
    fn source_metadata_wins_and_inference_only_uses_top_frames() {
        for (first,second,invert,expected,evidence) in [
            ("malloc","main",Some(false),"forward","explicit"),
            ("main","malloc",Some(true),"inverted","explicit"),
            ("_malloc_zone_memalign","start",None,"inverted","inferred"),
            ("calloc","main",None,"inverted","inferred"),
            ("DeallocateBuffer","malloc",None,"forward","inferred"),
            ("malloc_helper","malloc",None,"forward","inferred"),
            ("start","calloc",None,"forward","inferred"),
            ("0xabcdef","malloc",None,"forward","fallback")
        ] {
            let g=direction_sample(first,second,invert);
            assert_eq!(g.meta["source_direction"],expected);
            assert_eq!(g.meta["direction_evidence"],evidence);
        }
        let mut g=direction_sample("App","malloc",None);
        g.meta=json!({});
        g.nodes[1].kind=Some("process".into());
        assert_eq!(source_direction(&g),("inverted","inferred"));
        g.nodes[2].named=false;
        assert_eq!(source_direction(&g),("forward","fallback"));
        g.meta=json!({"capture_parameters":{"invert":true}});
        assert_eq!(source_direction(&g),("inverted","explicit"));
        let mut mixed=sample();
        mixed.meta=json!({});
        mixed.nodes[1].symbol="malloc".into();
        assert_eq!(source_direction(&mixed),("forward","fallback"));
    }

    #[test]
    fn mixed_orientation_aligns_once_in_both_directions() {
        let a=direction_sample("main","malloc",Some(false));
        let b=direction_sample("malloc","main",Some(true));
        for (dir,first,last) in [("inverted","malloc","main"),("forward","main","malloc"),("inverted","malloc","main")] {
            for (l,r) in [(&a,&b),(&b,&a)] {
                let top=oriented_rows(l,Some(r),Some(&".".into()),Some(&".".into()),dir).unwrap();
                assert_eq!(top.len(),1);
                let pa=format!(".{}.",top[0]["ia"]);
                let pb=format!(".{}.",top[0]["ib"]);
                let children=oriented_rows(l,Some(r),Some(&pa),Some(&pb),dir).unwrap();
                assert_eq!(children.len(),1);
                for side in ["a","b"] {
                    assert_eq!(top[0][side]["symbol"],first);
                    assert_eq!(top[0][side]["bytes"],42);
                    assert_eq!(children[0][side]["symbol"],last);
                    assert_eq!(children[0][side]["self_bytes"],42);
                }
            }
        }
    }

    fn sample() -> Graph {
        let mut nodes = vec![];
        for (parent, name, bytes, own) in [
            (None, "root", 30, 0),
            (Some(0), "LoadA", 20, 8),
            (Some(1), "LoadB", 12, 12),
            (Some(0), "Entry", 10, 0),
            (Some(3), "LoadB", 10, 10),
        ] {
            nodes.push(json!({"parent":parent,"symbol":name,"named":true,"module":"App","uuid":"image","offset":format!("{:x}",nodes.len()),"bytes":bytes,"self_bytes":own,"count":bytes,"self_count":own}));
        }
        Graph::read(&serde_json::to_vec(&json!({"root":0,"schema":1,"basis":"malloc+charged_vm","model":"x","platform":"iOS","domain":"malloc+vm","observation":"snapshot","sampling":"stack_id_snapshot","source":"ios-xtools.memgraph","build":"test","project":"App","nodes":nodes,"unresolved":0,"no_stack_malloc_count":0,"no_stack_vm_count":0})).unwrap()).unwrap()
    }
    #[test]
    fn count_only_outermost_hits_across_independent_paths() {
        let mut g = sample();
        let mut r = Rule {
            module: "App".into(),
            prefix: Some("Load".into()),
            exact: None,
            ancestors: vec![],
            label: "demo".into(),
            metric: "bytes".into(),
            limit: Some(30),
        };
        let result = evaluate(&g, &r).unwrap();
        assert_eq!(result["observed"], 30);
        assert_eq!(result["hits"], 2);
        assert_eq!(result["status"], "达标");
        r.exact = Some("LoadB".into());
        r.prefix = None;
        r.ancestors = vec!["Entry".into()];
        assert_eq!(evaluate(&g, &r).unwrap()["observed"], 10);
        let mut inverted=sample();
        inverted.meta["source_direction"]=json!("inverted");
        inverted.nodes[3].symbol="LoadB".into();
        inverted.nodes[4].symbol="Entry".into();
        assert_eq!(evaluate(&inverted,&r).unwrap()["observed"],10);
        g.nodes[4].named = false;
        assert_eq!(evaluate(&g, &r).unwrap()["status"], "未评估");
    }
    #[test]
    fn android_budgets_cannot_cross_runs_or_treat_sampling_as_complete() {
        let mut g=sample();
        g.meta["platform"]=json!("Android");
        g.meta["basis"]=json!("requested");
        g.meta["run"]=json!("one");
        let rule=Rule{label:"test".into(),module:"App".into(),prefix:Some("Load".into()),
            exact:None,ancestors:vec![],metric:"bytes".into(),limit:Some(30)};
        assert_eq!(evaluate(&g,&rule).unwrap()["status"],"达标");
        let mut other=sample();
        other.meta=g.meta.clone();
        assert_eq!(inverted_rows(&g,Some(&other),Some(&".".into()),Some(&".".into())).unwrap().len(),3);
        other.meta["run"]=json!("two");
        assert!(rows(&g,Some(&other),Some(0),Some(0)).is_err());
        g.meta["no_stack_malloc_count"]=json!(1);
        assert_eq!(evaluate(&g,&rule).unwrap()["status"],"未评估");
        g.meta["frame_counts"]=json!(false);
        assert!(evaluate(&g,&Rule{metric:"count".into(),..rule}).is_err());
    }
    #[test]
    fn zoom_context_preserves_actual_ancestor_sizes() {
        let g=sample();
        for (f,parent) in [(flame(&g,2,1200).unwrap(),20),(reverse_flame(&g,"2.1",1200).unwrap(),12)] {
            let rows=f["frames"].as_array().unwrap();
            assert_eq!(rows.len(),3);
            assert_eq!(f["total"],12);
            for (depth,size) in [30,parent,12].into_iter().enumerate() {
                assert_eq!(rows[depth][2],depth);
                assert_eq!(rows[depth][3],size);
                assert_eq!(rows[depth][7],depth<2);
            }
        }
        let restored=reverse_flame(&g,".",1200).unwrap();
        assert_eq!(restored["total"],30);
        assert_eq!(restored["frames"].as_array().unwrap().iter().map(|r|r[4].as_u64().unwrap()).sum::<u64>(),30);
    }
    #[test]
    fn reverse_and_flame_conserve_own_bytes() {
        let mut g=sample();
        let root=inverted(&g,"","a").unwrap();
        assert_eq!(root.iter().map(|r|r.2.bytes).sum::<u64>(),30);
        assert_eq!(root[0].2.self_bytes,8);
        g.nodes[4].offset=g.nodes[2].offset.clone();
        assert_eq!(inverted(&g,"","a").unwrap().len(),2);
        assert_eq!(inverted(&g,"2","a").unwrap().iter().map(|r|r.2.bytes).sum::<u64>(),22);
        assert_eq!(reverse_flame(&g,"4",1200).unwrap()["total"],22);
        g.nodes[4].module=Some("Other".into());
        assert_eq!(inverted(&g,"","a").unwrap().len(),3);
        g.nodes[1].symbol="LoadB".into();
        g.nodes[1].offset=g.nodes[2].offset.clone();
        assert_eq!(inverted(&g,"2","a").unwrap()[0].2.bytes,12);
        g.nodes[4].named=false;
        let f=flame(&g,0,1200).unwrap();
        assert_eq!(f["total"],30);
        assert_eq!(f["frames"].as_array().unwrap().iter().map(|v|v[4].as_u64().unwrap()).sum::<u64>(),30);
        assert_eq!(inverted(&g,"","a").unwrap().iter().map(|r|r.2.bytes).sum::<u64>(),30);
    }
    #[test]
    fn unlabelled_frames_require_image_offset_and_build() {
        let mut a = sample();
        let mut b = sample();
        a.nodes[1].named = false;
        b.nodes[1].named = false;
        b.nodes[1].symbol = "0xdead".into();
        assert_eq!(rows(&a, Some(&b), Some(0), Some(0)).unwrap().len(), 2);
        b.nodes[1].uuid = Some("other".into());
        assert_eq!(rows(&a, Some(&b), Some(0), Some(0)).unwrap().len(), 3);
        b.meta["build"] = json!("other");
        assert!(rows(&a, Some(&b), Some(0), Some(0)).is_err());
    }
}
