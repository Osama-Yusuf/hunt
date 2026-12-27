//! Storage on Linux: what fills a disk, folder by folder. It only reads sizes: nothing here opens a
//! file, deletes, moves or changes anything. The disk / is on is the one the page opens with and keeps
//! between starts; another mounted one is scanned when picked and forgotten when it's no longer looked at.
#[path = "../sources/storage/view.rs"]
mod view;

use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, dirname, now_ms};
use crate::walk::{Progress, Tree, mounts, walk};
use serde_json::{Value, json};
use std::ffi::CString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

const MAP: &str = "storage-map.bin";
const KEEP: i64 = 5 * 60_000;

#[derive(Default)]
struct St { running: bool, restored: bool, started: i64, took: i64, at: i64, scanned: Option<u64>, tree: Option<Arc<Tree>> }

/// One disk's scan
#[derive(Default)]
struct Scan {
    /// where it's mounted; "" for the disk / is on
    path: String,
    prog: Progress,
    st: Mutex<St>,
    /// when the map was last looked at: it's most of Hunt's memory, so it's let go after a while
    used: AtomicI64,
}

#[derive(Default)]
pub struct Storage { boot: Arc<Scan>, other: Mutex<Option<Arc<Scan>>> }

/// The folder scanned: all of the disk / is on, or a test's own
fn root() -> String { crate::migration::var("HUNT_STORAGE_ROOT").unwrap_or("/".into()) }

/// (size, free to you, used) of the disk a folder is on. A part may be kept for root, so the last two needn't add up to the first
fn space(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 { return None; }
    let b = |n| n as u64 * s.f_frsize as u64;
    Some((b(s.f_blocks), b(s.f_bavail), b(s.f_blocks - s.f_bfree)))
}

/// The other disks with files of yours: mounted, on a drive of this computer, each once. Network drives aren't asked
fn others(text: &str) -> Vec<String> {
    let all = mounts(text);
    let boot = all.iter().find(|m| m.path == "/").map(|m| m.source.clone()).unwrap_or_default();
    let mut seen = std::collections::HashSet::from([boot]);
    all.into_iter().filter(|m| m.source.starts_with("/dev/") || m.kind == "zfs")
        // a snap's or a disc's files can't be cleaned, and what the computer starts from isn't yours to
        .filter(|m| !matches!(m.kind.as_str(), "squashfs" | "erofs" | "iso9660" | "udf") && !["/boot", "/efi"].iter().any(|b| m.path == *b || m.path.starts_with(&format!("{b}/"))))
        .filter(|m| seen.insert(m.source.clone())).map(|m| m.path).collect()
}
fn listed() -> Vec<String> { others(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default()) }

impl Scan {
    fn json(&self) -> Value {
        let st = self.st.lock().unwrap();
        json!({ "running": st.running, "files": self.prog.files.load(Ordering::Relaxed), "bytes": self.prog.bytes.load(Ordering::Relaxed),
            "started": st.started, "took": st.took, "at": st.at, "scanned": st.scanned })
    }

    fn start(self: Arc<Self>) {
        {
            let mut st = self.st.lock().unwrap();
            if st.running { return; }
            (st.running, st.started) = (true, now_ms());
            self.prog.stop.store(false, Ordering::Relaxed);
            self.prog.files.store(0, Ordering::Relaxed);
            self.prog.bytes.store(0, Ordering::Relaxed);
        }
        tokio::spawn(async move {
            let c = crate::state::ctx();
            let me = self.clone();
            let tree = tokio::task::spawn_blocking(move || walk(&if me.path.is_empty() { root() } else { me.path.clone() }, &[], &me.prog)).await.ok()
                .filter(|t| !self.prog.stop.load(Ordering::Relaxed) && !t.nodes[0].closed).map(Arc::new);
            let meta = {
                let mut st = self.st.lock().unwrap();
                st.running = false;
                if let Some(t) = &tree { let now = now_ms(); (st.took, st.at, st.scanned, st.tree) = (now - st.started, now, Some(t.nodes[0].size), Some(t.clone())); }
                [st.at, st.took, 0]
            };
            self.used.store(now_ms(), Ordering::Relaxed);
            c.sources.poke("storage");
            let f = c.data.join(MAP);
            if let Some(t) = tree.filter(|_| self.path.is_empty()) { let _ = tokio::task::spawn_blocking(move || t.save(&f, meta)).await; }
        });
    }
}

impl Storage {
    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo {
            let mut v = c.demo_data.get("storage");
            for k in ["volumes", "hidden", "parts", "snapshots"] { v[k] = Value::Null; }
            for k in ["system", "purgeable"] { v["disk"][k] = Value::Null; }
            return Ok(v);
        }
        self.restore(c).await;
        let disk = space(&root()).map(|(total, free, data)| json!({ "total": total, "free": free, "data": data }));
        let other = self.other.lock().unwrap().as_ref().map(|s| json!({ "path": s.path, "scan": s.json() }));
        Ok(json!({ "disk": disk, "home": crate::util::home(), "scan": self.boot.json(), "vol": other }))
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        let vol = p.str_of("volume");
        let vol = if vol == "/" { "" } else { vol };
        match name {
            "scan" | "stop" if c.demo => Ok(json!({})),
            "scan" if vol.is_empty() => { self.boot.clone().start(); Ok(json!({})) }
            "scan" => {
                let v = vol.to_string();
                if !tokio::task::spawn_blocking(move || listed().contains(&v)).await.unwrap_or(false) { return Err(ApiErr::gone("That disk isn't mounted any more")); }
                let mut other = self.other.lock().unwrap();
                // one other disk at a time: a map is most of Hunt's memory
                if other.as_ref().is_none_or(|s| s.path != vol) {
                    if let Some(s) = other.replace(Arc::new(Scan { path: vol.into(), ..Default::default() })) { s.prog.stop.store(true, Ordering::Relaxed); }
                }
                if let Some(s) = &*other { s.clone().start(); }
                Ok(json!({}))
            }
            "stop" => { if let Some(s) = self.of(vol) { s.prog.stop.store(true, Ordering::Relaxed); } Ok(json!({})) }
            "tree" => {
                let t = if c.demo { view::demo_tree(c.demo_data.get("storageTree")) } else { self.tree(c, vol).await.ok_or_else(|| ApiErr::gone("Scan first"))? };
                let i = at(&t, p.str_of("path")).ok_or_else(|| ApiErr::gone("That folder is gone"))?;
                Ok(view::view(&t, i, p["depth"].as_u64().unwrap_or(4).min(6) as usize))
            }
            "volumes" => {
                if let Some(s) = self.of(vol) { s.used.store(now_ms(), Ordering::Relaxed); } // the page is looking at it
                let demo = c.demo;
                Ok(tokio::task::spawn_blocking(move || {
                    let row = |name: &str, path: &str| { let (total, free, used) = space(path)?; Some(json!({ "name": name, "path": path, "boot": path == "/", "kind": "disk", "total": total, "free": free, "used": used })) };
                    let more = if demo { vec![] } else { listed() };
                    // an action answers with an object: server.rs makes a bare list empty
                    json!({ "list": row("System drive", "/").into_iter().chain(more.iter().filter_map(|p| row(p, p))).collect::<Vec<_>>() })
                }).await.unwrap_or(json!({})))
            }
            "reveal" => {
                if c.demo { return Err(ApiErr::bad("Not in the demo")); }
                let path = p.str_of("path");
                let t = self.tree(c, vol).await.ok_or_else(|| ApiErr::gone("Scan first"))?;
                if t.find(path).is_none() && t.size(path).is_none() { return Err(ApiErr::gone("The scan doesn't have that")); }
                // the folder itself, or the one a file is in: never the file, which would open in some app
                let real = std::fs::symlink_metadata(path).map_err(|_| ApiErr::gone("It's gone"))?;
                crate::sources::apps::open(if real.is_dir() { path } else { dirname(path) })
            }
            // what the page asks along with the map: nothing is cleaned here
            "clean" => Ok(json!({ "items": [] })),
            "freed" => Ok(json!({ "since": 0, "log": [] })),
            _ => Err(ApiErr::gone("Not available on Linux yet")),
        }
    }

    pub fn quiet(name: &str) -> bool { !matches!(name, "scan" | "stop") }

    pub fn running(&self) -> bool { self.boot.st.lock().unwrap().running || self.other.lock().unwrap().as_ref().is_some_and(|s| s.st.lock().unwrap().running) }

    /// The scan of a disk, if there is one
    fn of(&self, vol: &str) -> Option<Arc<Scan>> {
        if vol.is_empty() { Some(self.boot.clone()) } else { self.other.lock().unwrap().clone().filter(|s| s.path == vol) }
    }

    /// The last scan, so a restart opens on it. Only its totals stay until the page asks for the map
    async fn restore(&self, c: &Ctx) {
        if std::mem::replace(&mut self.boot.st.lock().unwrap().restored, true) { return; }
        let Some((t, [at, took, _])) = load(c).await else { return };
        let mut st = self.boot.st.lock().unwrap();
        if st.at == 0 { (st.at, st.took, st.scanned) = (at, took, Some(t.nodes[0].size)); }
    }

    async fn tree(&self, c: &Ctx, vol: &str) -> Option<Arc<Tree>> {
        let s = self.of(vol)?;
        s.used.store(now_ms(), Ordering::Relaxed);
        let at = { let st = s.st.lock().unwrap(); if st.tree.is_some() || !vol.is_empty() { return st.tree.clone(); } st.at };
        let (t, meta) = load(c).await?;
        let mut st = s.st.lock().unwrap();
        // a scan that ended meanwhile is newer than the file
        if st.tree.is_none() && at == meta[0] && st.at == at { st.tree = Some(Arc::new(t)); }
        st.tree.clone()
    }

    /// Lets go of maps nobody has looked at for a while
    pub async fn auto(&'static self, c: &'static Ctx, _: fn(&str, &str)) {
        let old = |s: &Scan| now_ms() - s.used.load(Ordering::Relaxed) > KEEP && !s.st.lock().unwrap().running;
        { let mut o = self.other.lock().unwrap(); if o.as_ref().is_some_and(|s| old(s)) { *o = None; } }
        if !old(&self.boot) { return; }
        // only a map that's safely on disk
        let Ok(saved) = std::fs::metadata(c.data.join(MAP)).and_then(|m| m.modified()) else { return };
        let saved = saved.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let mut st = self.boot.st.lock().unwrap();
        if saved >= st.at { st.tree = None; }
    }

    pub fn app_icon(&self, _: &str) -> Option<String> { None }
    pub fn dupe_file(&self, _: &str) -> Option<String> { None }
    pub async fn listed_file(&self, _: &Ctx, _: &str) -> Option<String> { None }
    pub fn frame(&self, _: &Ctx, _: &str, _: &str) -> Option<PathBuf> { None }
}

/// The page asks for "/" to get the top, whichever disk it's on
fn at(t: &Tree, path: &str) -> Option<u32> { if matches!(path, "" | "/") { Some(0) } else { t.find(path) } }

async fn load(c: &Ctx) -> Option<(Tree, [i64; 3])> {
    let f = c.data.join(MAP);
    tokio::task::spawn_blocking(move || Tree::load(&f)).await.ok().flatten()
}

pub fn full_disk_access() -> bool { true }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_disks_are_drives_of_this_computer_each_once() {
        let at = |n: u32, path: &str, kind: &str, source: &str| format!("{n} 1 0:{n} / {path} rw - {kind} {source} rw\n");
        let text = [at(1, "/", "ext4", "/dev/sda2"), at(2, "/proc", "proc", "proc"), at(3, "/boot/efi", "vfat", "/dev/sda1"), at(4, "/home", "ext4", "/dev/sdb1"), at(5, "/srv/again", "ext4", "/dev/sdb1"),
            at(6, "/snap/core/1", "squashfs", "/dev/loop0"), at(7, "/mnt/nas", "nfs4", "nas:/x"), at(8, "/run/media/me/USB\\040STICK", "exfat", "/dev/sdc1"), at(9, "/var/snap", "ext4", "/dev/sda2")].concat();
        assert_eq!(others(&text), ["/home", "/run/media/me/USB STICK"]);
    }

    #[test]
    fn a_disk_has_a_size_and_what_is_used_fits_in_it() {
        let (total, free, used) = space("/").unwrap();
        assert!(total > 0 && free + used <= total && used > 0);
        assert!(space("/nope").is_none());
    }
}
