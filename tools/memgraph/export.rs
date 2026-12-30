use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::io::{BufWriter, Write};

fn main() -> Result<()> {
    let input = std::env::args_os()
        .nth(1)
        .context("expected local memgraph")?;
    let bytes = std::fs::read(input)?;
    let graph = memgraph::MemGraph::from_bytes(&bytes)?;
    let payload = if bytes.starts_with(b"MEMGRAPH") {
        let offset = u64::from_le_bytes(bytes[16..24].try_into()?) as usize;
        let length = u64::from_le_bytes(bytes[24..32].try_into()?) as usize;
        bytes
            .get(offset..offset.saturating_add(length))
            .context("invalid container")?
    } else {
        &bytes[..]
    };
    let plist = plist::Value::from_reader(std::io::Cursor::new(payload))?;
    let info = plist
        .as_dictionary()
        .and_then(|d| d.get("details"))
        .and_then(|d| d.as_dictionary())
        .and_then(|d| d.get("processGraphInfo"))
        .and_then(|d| d.as_dictionary())
        .context("processGraphInfo missing")?;
    let description = info
        .get("processDescriptionString")
        .and_then(|v| v.as_string())
        .unwrap_or("");
    let field = |key: &str| {
        description
            .lines()
            .find_map(|s| s.strip_prefix(key))
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "???")
    };
    let project = info.get("processName").and_then(|v| v.as_string());
    let fp = info
        .get("showsPhysFootprint")
        .and_then(|v| v.as_boolean())
        .filter(|v| *v)
        .and_then(|_| info.get("physFootprint")?.as_unsigned_integer());
    let images = images::ImageTable::parse(&graph.binary_images_text().unwrap_or_default());
    let uuid = |im: &images::Image| {
        im.uuid
            .map(|u| u.iter().map(|b| format!("{b:02x}")).collect::<String>())
    };
    let build = images
        .iter()
        .find(|im| Some(im.label.as_str()) == project)
        .and_then(uuid);
    let stats = calltree::totals(&graph, false)?;
    let invert = false;
    let tree = calltree::build_tree(
        &graph, false, invert, false, false, false, false, 0, None, None,
    )?;
    let mut parents = vec![None; tree.nodes.len()];
    for (i, node) in tree.nodes.iter().enumerate() {
        for &j in &node.children {
            parents[j] = Some(i);
        }
    }
    let mut rows = Vec::new();
    let mut unresolved = 0;
    for (i, n) in tree.nodes.iter().enumerate() {
        let self_bytes = n
            .bytes
            .checked_sub(n.children.iter().map(|&j| tree.nodes[j].bytes).sum())
            .context("child bytes exceed parent")?;
        let self_count = n
            .count
            .checked_sub(n.children.iter().map(|&j| tree.nodes[j].count).sum())
            .context("child count exceeds parent")?;
        let image = images.image_for_pc(n.pc);
        let named = !n.name.is_empty()
            && !n.name.starts_with("0x")
            && !n.name.starts_with("???")
            && !n.name.starts_with("<<")
            && !n.name.contains("___lldb_unnamed_symbol");
        if !named && i != tree.root {
            unresolved += 1;
        }
        rows.push(json!({"parent":parents[i],"symbol":n.name,"named":named,
            "module":image.map(|im|&im.label),"uuid":image.and_then(uuid),
            "offset":image.map(|im|format!("0x{:x}",n.pc-im.lo)),
            "bytes":n.bytes,"count":n.count,"self_bytes":self_bytes,"self_count":self_count}));
    }
    ensure!(
        tree.nodes[tree.root].bytes == stats.total_bytes,
        "call tree does not reconcile"
    );
    let platform = field("OS Version:")
        .filter(|s| s.starts_with("iPhone OS ") || s.starts_with("iOS "))
        .map(|_| "iOS");
    let mut out = BufWriter::new(std::io::stdout());
    serde_json::to_writer(
        &mut out,
        &json!({"schema":1,"invert":invert,"basis":"malloc+charged_vm","platform":platform,
        "source":"ios-xtools.memgraph","domain":"malloc+vm","observation":"snapshot","sampling":"stack_id_snapshot",
        "coverage":{"stack_count":stats.total_count,"unmapped_vm":stats.vm_unmapped,"unresolved_frames":unresolved},
        "missing":{"malloc_stack":stats.no_stack_malloc_count,"vm_stack":stats.no_stack_vm_count,"footprint":fp.is_none()},"root":tree.root,
        "project":project,"model":field("Hardware Model:"),"captured":field("Date/Time:"),"version":field("Version:"),
        "os":field("OS Version:"),"build":build,"footprint":fp,
        "bytes":stats.total_bytes,"count":stats.total_count,"unresolved":unresolved,
        "no_stack_malloc_bytes":stats.no_stack_malloc_bytes,"no_stack_malloc_count":stats.no_stack_malloc_count,
        "no_stack_vm_bytes":stats.no_stack_vm_bytes,"no_stack_vm_count":stats.no_stack_vm_count,
        "nodes":rows}),
    )?;
    out.flush()?;
    Ok(())
}
