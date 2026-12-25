//! A folder of the scan as the page draws it, and the demo's scan. Windows' Storage uses it too.
use crate::util::Get;
use crate::walk::{Node, Tree};
use serde_json::{Value, json};
use std::sync::Arc;

/// The demo map as a real Tree, so view() answers it like a scan. A name with slashes
/// ("/HOME", shifted to your home) is a chain of folders.
pub(super) fn demo_tree(v: Value) -> Arc<Tree> {
    fn add(nodes: &mut Vec<crate::walk::Node>, mut parent: u32, v: &Value) {
        let size = v["s"].as_u64().unwrap_or(0);
        if v["d"] != 1 { nodes[parent as usize].big.push((v.str_of("n").into(), size)); return; }
        let files = v["f"].as_u64().unwrap_or(0);
        let names: Vec<&str> = v.str_of("n").split('/').filter(|s| !s.is_empty()).collect();
        for (j, name) in names.iter().enumerate() {
            let last = j + 1 == names.len();
            // a folder on the way to your home holds just it: its sizes, never its folding;
            // one already there (a sibling of that name) takes it in
            if let Some(&k) = nodes[parent as usize].kids.iter().find(|&&k| &*nodes[k as usize].name == *name).filter(|_| !last) {
                nodes[k as usize].size += size; nodes[k as usize].files += files;
                parent = k;
                continue;
            }
            let i = nodes.len() as u32;
            nodes.push(crate::walk::Node { name: (*name).into(), parent, size, files, folded: last && v["fold"] == 1, ..Default::default() });
            nodes[parent as usize].kids.push(i);
            parent = i;
        }
        for k in v["kids"].as_array().into_iter().flatten() { add(nodes, parent, k); }
    }
    let mut nodes = vec![crate::walk::Node { size: v["s"].as_u64().unwrap_or(0), files: v["f"].as_u64().unwrap_or(0), ..Default::default() }];
    for k in v["kids"].as_array().into_iter().flatten() { add(&mut nodes, 0, k); }
    Arc::new(Tree { nodes, show: String::new(), denied: None, files: None })
}

/// A folder and `depth` levels under it, biggest first, the long tail as one "smaller items"
pub(super) fn view(t: &Tree, i: u32, depth: usize) -> Value {
    let n = &t.nodes[i as usize];
    let mut v = node(n);
    v["path"] = json!(t.path(i));
    v["kids"] = kids(t, n, depth, n.size);
    v
}

fn node(n: &Node) -> Value {
    let mut v = json!({ "n": &*n.name, "s": n.size, "f": n.files, "d": 1 });
    if n.folded { v["fold"] = json!(1); }
    if n.closed { v["closed"] = json!(1); }
    v
}

fn kids(t: &Tree, n: &Node, depth: usize, whole: u64) -> Value {
    if depth == 0 { return json!([]); }
    // a slice thinner than this can't be seen or clicked on the map
    let tiny = whole / 400;
    let mut all: Vec<(u64, Value)> = n.kids.iter().map(|k| {
        let c = &t.nodes[*k as usize];
        let mut v = node(c);
        if c.size > tiny && (!c.kids.is_empty() || !c.big.is_empty()) { v["kids"] = kids(t, c, depth - 1, whole); }
        (c.size, v)
    }).chain(n.big.iter().map(|(name, s)| (*s, json!({ "n": &**name, "s": s }))))
        // hard links and clones counted here because their names are in several folders below
        .chain((n.pooled > 0).then(|| (n.pooled, json!({ "n": "Shared by folders in here", "s": n.pooled, "v": "pooled" })))).collect();
    let listed: u64 = all.iter().map(|x| x.0).sum();
    let own = n.size.saturating_sub(listed);
    all.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = vec![];
    let mut rest = (own, 0u64);
    for (s, v) in all {
        if s > tiny && out.len() < 60 { out.push(v); } else { rest.0 += s; rest.1 += 1; }
    }
    // files too small to keep by name count too. Not where hard links below are pooled here: `files`
    // has those in it, and the map doesn't know how many
    if n.pooled == 0 { rest.1 += n.files.saturating_sub(n.kids.iter().map(|k| t.nodes[*k as usize].files).sum::<u64>() + n.big.len() as u64); }
    if rest.0 > 0 { out.push(json!({ "n": "Smaller items", "s": rest.0, "rest": rest.1 })); }
    json!(out)
}
