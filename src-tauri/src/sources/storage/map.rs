//! Persists, restores and updates scan maps and renders folder views.
use super::findings::Item;
use super::hidden::{Skipped, Snapshots};
use super::state::Storage;
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, home, now_ms};
use crate::walk::{Node, Tree};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// the last scan, so a restart opens on it instead of an empty map
pub(super) const MAP: &str = "storage-map.bin";
const RESCANS: &str = "storage-rescans.json";

// Each command ID invalidates snapshots through the marked scan. A newer full
// scan clears the block even if the app exits between saving the map and a clean.
pub(super) fn rescan_marks(data: &Path) -> std::io::Result<BTreeMap<String, i64>> {
    match std::fs::read(data.join(RESCANS)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

pub(super) fn save_rescan_mark(data: &Path, id: &str, at: i64) -> std::io::Result<()> {
    let mut marks = rescan_marks(data)?;
    marks.insert(id.into(), at);
    let path = data.join(RESCANS);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(&marks)?)?;
    std::fs::rename(tmp, path)
}

pub(super) struct Hold<'a>(&'a std::sync::atomic::AtomicUsize);
impl Drop for Hold<'_> { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); } }

impl Storage {
    pub(super) async fn tree_view(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let t = self.map_for(c, super::volumes::vol_of(p)).await.ok_or_else(|| ApiErr::gone("Scan first"))?;
        let path = p.str_of("path");
        let i = if path.is_empty() || path == "/" { 0 } else { t.find(path).ok_or_else(|| ApiErr::gone("That folder is gone"))? };
        Ok(view(&t, i, p["depth"].as_u64().unwrap_or(4).min(6) as usize))
    }

    pub(super) fn size_of(&self, path: &str) -> u64 {
        let st = self.st.lock().unwrap();
        st.tree.as_ref().and_then(|t| t.size(path))
            .or_else(|| st.items.iter().find(|i| i.path.as_deref() == Some(path)).map(|i| i.size)).unwrap_or(0)
    }

    /// The saved scan, once, the first time the page asks
    pub(super) fn restore(&self) {
        let c = crate::state::ctx();
        if c.demo || std::mem::replace(&mut self.st.lock().unwrap().restored, true) { return; }
        super::compress::reclaim(&c.data);
        tokio::spawn(async move {
            let me = &c.sources.storage;
            let f = c.data.join(MAP);
            let Some((t, meta)) = tokio::task::spawn_blocking(move || Tree::load(&f)).await.ok().flatten() else { return };
            let t = Arc::new(t);
            // judged as of the scan, not today: what you worked on since shows its age then, and a
            // project that only crossed the stale line while Hunt was closed isn't picked for you
            let items = me.list(c, &t, meta[0]).await;
            me.publish_restore(c, t, items, meta, Snapshots::read()).await;
        });
    }

    pub(super) async fn publish_restore(&self, c: &Ctx, tree: Arc<Tree>, items: Vec<Item>, [at, took, _]: [i64; 3], snapshots: impl Future<Output = Snapshots>) {
        if !self.restored(&c.data, tree, items, at, took) { return; }
        c.sources.poke("storage");

        let _lock = self.snapshot_lock.lock().await;
        // finish_scan holds this same lock when it publishes a replacement.
        if self.st.lock().unwrap().at != at { return; }
        let snaps = snapshots.await;
        self.st.lock().unwrap().snapshots = snaps;
        c.sources.poke("storage");
    }

    /// The saved scan in place, unless a scan of your own got there first. Read for the totals and
    /// the clean list, not looked at: the map goes at the next check unless the page asks for it
    /// (reading it back takes ~30 ms)
    pub(super) fn restored(&self, data: &Path, t: Arc<Tree>, mut items: Vec<Item>, at: i64, took: i64) -> bool {
        let mut st = self.st.lock().unwrap();
        if st.running || st.at != 0 { return false; }
        let Ok(marks) = rescan_marks(data) else { return false };
        for item in &mut items {
            if marks.get(&item.id).is_some_and(|marked| *marked >= at) { item.require_rescan(); }
        }
        st.skipped = t.denied.as_ref().map(|paths| Skipped::from_paths(paths, &home()));
        (st.scanned, st.tree, st.items, st.at, st.took, st.snapshots) = (Some(t.nodes[0].size), Some(t), items, at, took, Snapshots::default());
        true
    }

    pub(super) async fn save(&self, c: &Ctx) {
        self.dirty.store(false, Ordering::Relaxed);
        let (t, meta) = { let st = self.st.lock().unwrap(); (st.tree.clone(), [st.at, st.took, st.snapshots.count.unwrap_or(0) as i64]) };
        let (Some(t), f) = (t, c.data.join(MAP)) else { return };
        // one writer at a time: a scan ending and a clean's delayed save share the temp file
        static SAVING: Mutex<()> = Mutex::new(());
        let ok = tokio::task::spawn_blocking(move || { let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner()); t.save(&f, meta) }).await.is_ok_and(|r| r.is_ok());
        if !ok { self.dirty.store(true, Ordering::SeqCst); } // a full disk: the map stays in memory, the only copy
    }

    fn map_changed(&self) {
        self.used.store(now_ms(), Ordering::Relaxed); // fresh edits stay in memory past the save that writes them
        // saved a moment later, once for a whole run of cleans
        if !self.dirty.swap(true, Ordering::Relaxed) {
            tokio::spawn(async { tokio::time::sleep(Duration::from_secs(3)).await; let c = crate::state::ctx(); c.sources.storage.save(c).await; });
        }
    }

    /// A file Hunt just made, in the map before the next scan
    pub(super) fn remember(&self, path: &str, size: u64, mtime: i64) {
        self.map_changed();
        let mut st = self.st.lock().unwrap();
        let Some(t) = st.tree.as_mut().map(Arc::make_mut) else { return };
        let Some((dir, name)) = path.rsplit_once('/') else { return };
        let Some(folder) = t.find(dir) else { return };
        t.nodes[folder as usize].big.push((name.into(), size));
        if let Some(files) = t.files.as_mut() {
            let at = files.partition_point(|b| b.size >= size);
            files.insert(at, crate::walk::Big { folder, name: name.into(), size, mtime, shared: false });
        }
        let mut up = folder;
        loop {
            let n = &mut t.nodes[up as usize];
            n.size += size;
            n.files += 1;
            if up == 0 { break; }
            up = n.parent;
        }
    }

    /// Take what's gone off the map and the list without a rescan
    pub(super) fn forget(&self, path: &str, size: u64) {
        self.map_changed();
        let mut st = self.st.lock().unwrap();
        st.items.retain(|i| i.path.as_deref().is_none_or(|p| p != path && !p.starts_with(&format!("{path}/"))));
        st.disk = None;
        let at = st.at;
        let Some(t) = st.tree.as_mut() else { return };
        let t = Arc::make_mut(t);
        // what it held without freeing: hard links and clones with names elsewhere
        let mut held = 0;
        let gone = t.find(path);
        if let Some(mut files) = t.files.take() {
            // the file itself, or whatever was in the folder
            files.retain(|b| {
                let mut i = Some(b.folder).filter(|_| gone.is_some());
                while let Some(n) = i.filter(|n| *n != 0 && Some(*n) != gone) { i = Some(t.nodes[n as usize].parent); }
                gone.is_some() && i != gone || gone.is_none() && path.rsplit_once('/').is_none_or(|(d, name)| *b.name != *name || t.find(d) != Some(b.folder))
            });
            t.files = Some(files);
        }
        if let Some(i) = gone {
            let mut up = t.nodes[i as usize].parent;
            held = t.nodes[i as usize].shared;
            let count = t.nodes[i as usize].files;
            let p = up;
            t.nodes[p as usize].kids.retain(|k| *k != i);
            loop {
                let n = &mut t.nodes[up as usize];
                n.size = n.size.saturating_sub(size);
                n.shared = n.shared.saturating_sub(held);
                n.files = n.files.saturating_sub(count);
                if up == 0 { break; }
                up = n.parent;
            }
        } else if let Some((dir, file)) = path.rsplit_once('/') {
            if let Some(i) = t.find(dir) {
                let n = &mut t.nodes[i as usize];
                // counted in a folder above (not in `big`): held here, its other names elsewhere
                let above = !n.big.iter().any(|(l, _)| &**l == file);
                held = n.linked.iter().find(|(l, _)| &**l == file && above).map(|l| l.1).unwrap_or(0);
                // a file the map has no size for wasn't in it; a hard link's other name is still that file
                let count = u64::from(size > 0 && !n.linked.iter().any(|(l, _)| &**l == file));
                n.big.retain(|(n, _)| &**n != file);
                n.linked.retain(|(n, _)| &**n != file);
                let mut up = i;
                loop {
                    let n = &mut t.nodes[up as usize];
                    n.size = n.size.saturating_sub(size);
                    n.shared = n.shared.saturating_sub(held);
                    n.files = n.files.saturating_sub(count);
                    if up == 0 { break; }
                    up = n.parent;
                }
            }
        }
        // a listed folder it was in holds that much less
        for i in st.items.iter_mut().filter(|i| i.path.as_deref().is_some_and(|p| Path::new(path).starts_with(p))) {
            i.size = i.size.saturating_sub(size); // `shared` stays: it's what makes it ask for a rescan below
        }
        // Its partners elsewhere may now be the only names left, so what any shared item frees may
        // have grown, and which ones is only known from a scan: until then they say so
        if held > 0 {
            let data = crate::state::ctx().data.clone();
            for item in st.items.iter_mut().filter(|i| i.shared > 0) {
                item.require_rescan();
                let _ = save_rescan_mark(&data, &item.id, at);
            }
        }
    }

    /// The map, read back from disk if it was let go; marks it used
    pub(super) async fn tree(&self, c: &Ctx) -> Option<Arc<Tree>> {
        self.used.store(now_ms(), Ordering::Relaxed);
        if let Some(t) = self.st.lock().unwrap().tree.clone() { return Some(t); }
        if c.demo { return Some(demo_tree(c.demo_data.get("storageTree"))); }
        if self.st.lock().unwrap().at == 0 { return None; }
        static LOADING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = LOADING.lock().await;
        if let Some(t) = self.st.lock().unwrap().tree.clone() { return Some(t); } // another ask loaded it
        let f = c.data.join(MAP);
        let (t, [at, ..]) = tokio::task::spawn_blocking(move || Tree::load(&f)).await.ok().flatten()?;
        let t = Arc::new(t);
        let mut st = self.st.lock().unwrap();
        // a scan that ended meanwhile is newer than the file
        if st.tree.is_none() && st.at == at { st.tree = Some(t.clone()); }
        st.tree.clone()
    }

    /// The map, kept until the returned guard drops: for anything that takes things off it
    pub(super) async fn hold(&self, c: &Ctx) -> Hold<'_> {
        self.holds.fetch_add(1, Ordering::SeqCst);
        let h = Hold(&self.holds);
        self.tree(c).await;
        h
    }

    /// Let the map go when nothing has looked at it for a while, never with a change to it unsaved
    /// (a failed save leaves it dirty) or a trash or clean under way
    pub(super) fn let_go(&self) {
        if now_ms() - self.used.load(Ordering::Relaxed) < 5 * 60_000 { return; }
        let mut st = self.st.lock().unwrap();
        if st.running || self.dirty.load(Ordering::SeqCst) || self.holds.load(Ordering::SeqCst) > 0 { return; }
        if let Some(t) = st.tree.take() { st.scanned = Some(t.nodes[0].size); } // a clean may have changed it
    }

    pub(super) fn mark_for_rescan(&self, data: &Path, id: &str) -> ApiResult<()> {
        let mut st = self.st.lock().unwrap();
        if let Some(item) = st.items.iter_mut().find(|i| i.id == id) { item.require_rescan(); }
        st.disk = None;
        save_rescan_mark(data, id, st.at)
            .map_err(|e| ApiErr::new(500, format!("Couldn't save the rescan requirement: {e}")))
    }
}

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
