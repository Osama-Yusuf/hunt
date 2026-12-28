//! Storage on Windows: what fills the drive Windows is on, folder by folder, and what of it can go
//! to the Recycle Bin (clean.rs). A scan only reads sizes: it opens no file and changes nothing.
#[path = "../sources/storage/view.rs"]
mod view;
#[path = "clean.rs"]
mod clean;

use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, home, now_ms};
use crate::walk::{Progress, Tree, walk};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

const MAP: &str = "storage-map.bin";
const LOG: &str = "storage-log.jsonl";

#[derive(Default)]
struct St { running: bool, restored: bool, started: i64, took: i64, at: i64, scanned: Option<u64>, tree: Option<Arc<Tree>> }

#[derive(Default)]
pub struct Storage {
    prog: Arc<Progress>,
    st: Mutex<St>,
    /// when the map was last looked at: it's most of Hunt's memory, so it's let go after a while
    used: AtomicI64,
    /// one clean at a time
    cleaning: tokio::sync::Mutex<()>,
}

/// The folder scanned, with forward slashes: the drive Windows is on, or a test's own folder
fn root() -> String {
    let r = crate::migration::var("HUNT_STORAGE_ROOT").unwrap_or_else(|_| std::env::var("SystemDrive").unwrap_or("C:".into()) + "/");
    r.replace('\\', "/")
}

/// A path of the map as Windows has it
fn real(path: &str) -> String { format!("{}{path}", root().trim_end_matches('/')) }

impl Storage {
    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo {
            let mut v = c.demo_data.get("storage");
            for k in ["volumes", "hidden", "parts", "snapshots"] { v[k] = Value::Null; }
            v["root"] = json!("C:");
            return Ok(v);
        }
        self.restore(c).await;
        let root = root();
        let disk = crate::sys::disk(&root).map(|(total, free)| { let b = |mb: f64| (mb * 1048576.0) as u64; json!({ "total": b(total), "free": b(free), "data": b(total - free) }) });
        let st = self.st.lock().unwrap();
        Ok(json!({
            "disk": disk, "root": root.trim_end_matches('/'),
            "scan": { "running": st.running, "files": self.prog.files.load(Ordering::Relaxed), "bytes": self.prog.bytes.load(Ordering::Relaxed),
                "started": st.started, "took": st.took, "at": st.at, "scanned": st.scanned },
        }))
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        // no other drives yet: a scan of one must not come back as this one's
        if !matches!(p.str_of("volume"), "" | "/") { return Err(ApiErr::gone("Hunt scans the drive Windows is on")); }
        match name {
            "scan" | "stop" if c.demo => Ok(json!({})),
            "scan" => { self.start(); Ok(json!({})) }
            "stop" => { self.prog.stop.store(true, Ordering::Relaxed); Ok(json!({})) }
            "tree" => {
                let t = if c.demo { view::demo_tree(c.demo_data.get("storageTree")) } else { self.tree(c).await.ok_or_else(|| ApiErr::gone("Scan first"))? };
                let i = t.find(p.str_of("path")).ok_or_else(|| ApiErr::gone("That folder is gone"))?;
                Ok(view::view(&t, i, p["depth"].as_u64().unwrap_or(4).min(6) as usize))
            }
            "volumes" => Ok(json!({ "list": [{ "name": root().trim_end_matches('/'), "path": "/", "boot": true, "kind": "internal" }] })),
            "clean" => Ok(json!({ "items": self.items(c).await.iter().map(clean::Item::json).collect::<Vec<_>>() })),
            "run" => self.run(c, p.str_of("id"), p["byHand"] == true).await,
            "stopClean" => Ok(json!({ "active": false })), // each step is one move, with nothing to stop halfway
            // the Recycle Bin gives space back when it's emptied, which Hunt doesn't do
            "freed" => Ok(json!({ "since": 0, "log": [] })),
            _ => Err(ApiErr::gone("Not available on Windows yet")),
        }
    }

    pub fn quiet(name: &str) -> bool { !matches!(name, "scan" | "stop" | "run") }

    /// The Clean list: worked out from the last scan each time, without what has gone since
    async fn items(&self, c: &Ctx) -> Vec<clean::Item> {
        if c.demo { return vec![]; }
        let Some(t) = self.tree(c).await else { return vec![] };
        let (home, root) = (home().to_string_lossy().into_owned(), root());
        let Some(h) = home.strip_prefix(root.trim_end_matches('/')) else { return vec![] };
        let mut items = self.list(&t, h);
        tokio::task::spawn_blocking(move || {
            items.retain_mut(|i| i.look(&real(""), &crate::util::home(), now_ms()));
            clean::in_use(&mut items, &clean::programs(), &real(""));
            items
        }).await.unwrap_or_default()
    }

    /// Judged as of the scan, not today: a saved one doesn't know what you worked on since
    fn list(&self, t: &Tree, h: &str) -> Vec<clean::Item> { clean::findings(t, h, self.st.lock().unwrap().at) }

    async fn run(&self, c: &Ctx, id: &str, by_hand: bool) -> ApiResult<Value> {
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        let _one = self.cleaning.lock().await;
        let item = self.items(c).await.into_iter().find(|i| i.id == id).ok_or_else(|| ApiErr::gone("That isn't in the list any more"))?;
        let path = real(&item.path);
        // started since the list was shown, or the page wouldn't have it picked
        let running = item.running.filter(|_| !by_hand).map(|who| format!("{who} is running in this project, so Hunt doesn't pick it any more. Tick it yourself if it can go"));
        let done = match item.blocked.or(running) { Some(b) => Err(b), None => tokio::task::spawn_blocking(move || clean::clean(&path, &home())).await.unwrap_or_else(|e| Err(e.to_string())) };
        let mut line = json!({ "t": now_ms(), "do": id, "path": real(&item.path), "size": item.size, "how": "trash", "status": if done.is_ok() { "done" } else { "failed" } });
        if let Err(e) = &done { line["error"] = json!(e); }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(c.data.join(LOG)) { let _ = std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()); }
        done.map(|()| json!({ "freed": 0, "size": item.size })).map_err(ApiErr::bad)
    }

    pub fn running(&self) -> bool { self.st.lock().unwrap().running }

    fn start(&self) {
        let c = crate::state::ctx();
        {
            let mut st = self.st.lock().unwrap();
            if st.running { return; }
            (st.running, st.started) = (true, now_ms());
            self.prog.stop.store(false, Ordering::Relaxed);
            self.prog.files.store(0, Ordering::Relaxed);
            self.prog.bytes.store(0, Ordering::Relaxed);
        }
        let prog = self.prog.clone();
        tokio::spawn(async move {
            let me = &c.sources.storage;
            let p = prog.clone();
            let tree = tokio::task::spawn_blocking(move || {
                let mut t = walk(&root(), &[], &p);
                t.show = String::new(); // the page's paths start at the drive: /Users/…
                Arc::new(t)
            }).await.ok().filter(|t| !prog.stop.load(Ordering::Relaxed) && !t.nodes[0].closed);
            let meta = {
                let mut st = me.st.lock().unwrap();
                st.running = false;
                if let Some(t) = &tree { let now = now_ms(); (st.took, st.at, st.scanned, st.tree) = (now - st.started, now, Some(t.nodes[0].size), Some(t.clone())); }
                [st.at, st.took, 0]
            };
            me.used.store(now_ms(), Ordering::Relaxed);
            c.sources.poke("storage");
            let f = c.data.join(MAP);
            if let Some(t) = tree { let _ = tokio::task::spawn_blocking(move || t.save(&f, meta)).await; }
        });
    }

    /// The last scan, so a restart opens on it. Only its totals stay until the page asks for the map
    async fn restore(&self, c: &Ctx) {
        if std::mem::replace(&mut self.st.lock().unwrap().restored, true) { return; }
        let Some((t, [at, took, _])) = load(c).await else { return };
        let mut st = self.st.lock().unwrap();
        if st.at == 0 { (st.at, st.took, st.scanned) = (at, took, Some(t.nodes[0].size)); }
    }

    async fn tree(&self, c: &Ctx) -> Option<Arc<Tree>> {
        self.used.store(now_ms(), Ordering::Relaxed);
        let at = { let st = self.st.lock().unwrap(); if st.tree.is_some() { return st.tree.clone(); } st.at };
        let (t, meta) = load(c).await?;
        let mut st = self.st.lock().unwrap();
        // a scan that ended meanwhile is newer than the file
        if st.tree.is_none() && at == meta[0] && st.at == at { st.tree = Some(Arc::new(t)); }
        st.tree.clone()
    }

    pub async fn auto(&'static self, c: &'static Ctx, _: fn(&str, &str)) {
        if now_ms() - self.used.load(Ordering::Relaxed) < 5 * 60_000 { return; }
        // only a map that's safely on disk
        let Ok(saved) = std::fs::metadata(c.data.join(MAP)).and_then(|m| m.modified()) else { return };
        let saved = saved.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let mut st = self.st.lock().unwrap();
        if saved >= st.at { st.tree = None; }
    }

    pub fn app_icon(&self, _: &str) -> Option<String> { None }
    pub fn dupe_file(&self, _: &str) -> Option<String> { None }
    pub async fn listed_file(&self, _: &Ctx, _: &str) -> Option<String> { None }
    pub fn frame(&self, _: &Ctx, _: &str, _: &str) -> Option<PathBuf> { None }
}

async fn load(c: &Ctx) -> Option<(Tree, [i64; 3])> {
    let f = c.data.join(MAP);
    tokio::task::spawn_blocking(move || Tree::load(&f)).await.ok().flatten()
}

pub fn full_disk_access() -> bool { true }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::{MARKERS, Node};

    /// Untouched for a day when it was scanned, forty days ago: that says nothing about today
    #[test]
    fn a_saved_scan_is_judged_as_of_its_own_time() {
        let day = 86_400;
        let at = now_ms() / 1000 - 40 * day;
        let bit = |m: &str| 1 << MARKERS.iter().position(|x| *x == m).unwrap();
        let node = |name: &str, parent, kids: &[u32]| Node { name: name.into(), parent, kids: kids.into(), size: 30 << 20, newest: at - day, ..Default::default() };
        let nodes = vec![node("", 0, &[1]), node("you", 0, &[2]), Node { markers: bit("package.json") | bit(".git"), ..node("app", 1, &[3, 4]) }, node(".git", 2, &[]), node("node_modules", 2, &[])];
        let t = Tree { nodes, show: String::new(), denied: None, files: None };
        let s = Storage::default();
        let picks = |scanned: i64| { s.st.lock().unwrap().at = scanned * 1000; s.list(&t, "/you").iter().map(|i| i.picked()).collect::<Vec<_>>() };
        assert_eq!(picks(at), [false]);
        assert_eq!(picks(at + 40 * day), [true]);
    }
}
