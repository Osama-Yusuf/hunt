//! Storage on Windows: what fills the drive Windows is on, folder by folder. It only reads sizes:
//! nothing here opens a file, deletes, moves or changes anything.
#[path = "../sources/storage/view.rs"]
mod view;

use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, now_ms};
use crate::walk::{Progress, Tree, walk};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

const MAP: &str = "storage-map.bin";

#[derive(Default)]
struct St { running: bool, restored: bool, started: i64, took: i64, at: i64, scanned: Option<u64>, tree: Option<Arc<Tree>> }

#[derive(Default)]
pub struct Storage {
    prog: Arc<Progress>,
    st: Mutex<St>,
    /// when the map was last looked at: it's most of Hunt's memory, so it's let go after a while
    used: AtomicI64,
}

/// The folder scanned, with forward slashes: the drive Windows is on, or a test's own folder
fn root() -> String {
    let r = crate::migration::var("HUNT_STORAGE_ROOT").unwrap_or_else(|_| std::env::var("SystemDrive").unwrap_or("C:".into()) + "/");
    r.replace('\\', "/")
}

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
            "volumes" => Ok(json!([{ "name": root().trim_end_matches('/'), "path": "/", "boot": true, "kind": "internal" }])),
            // what the page asks along with the map: nothing is cleaned here
            "clean" => Ok(json!({ "items": [] })),
            "freed" => Ok(json!({ "since": 0, "log": [] })),
            _ => Err(ApiErr::gone("Not available on Windows yet")),
        }
    }

    pub fn quiet(name: &str) -> bool { !matches!(name, "scan" | "stop") }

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
