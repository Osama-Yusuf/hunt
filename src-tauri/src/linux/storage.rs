//! Storage on Linux: what fills a disk, folder by folder, and what of it can go to your Trash (clean.rs).
//! A scan only reads sizes: it opens no file and changes nothing. The disk / is on is the one the page
//! opens with and keeps between starts; another mounted one is scanned when picked and forgotten when
//! it's no longer looked at.
#[path = "../sources/storage/view.rs"]
mod view;
#[path = "clean.rs"]
mod clean;

use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, dirname, now_ms};
use crate::walk::{Mount, Progress, Tree, holds, mounts, walk};
use serde_json::{Value, json};
use std::ffi::CString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

/// The 2: the first one, storage-map.bin, knew when folders changed but not files, so a project in use could look idle
const MAP: &str = "storage-map-2.bin";
/// Your home folder's own map, when it isn't on the disk / is on: that's where there is something to clean
const HOME: &str = "storage-home.bin";
const LOG: &str = "storage-log.jsonl";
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
    /// your home folder's own map: see HOME
    home: Mutex<Option<Arc<Tree>>>,
}

#[derive(Default)]
pub struct Storage {
    boot: Arc<Scan>, other: Mutex<Option<Arc<Scan>>>,
    /// one clean at a time
    cleaning: tokio::sync::Mutex<()>,
}

/// The folder scanned: all of the disk / is on, or a test's own
fn root() -> String { crate::migration::var("HUNT_STORAGE_ROOT").unwrap_or("/".into()) }

/// Your home folder without a link in it, as the map has it
fn home() -> Option<String> { crate::util::home().canonicalize().ok()?.into_os_string().into_string().ok() }
fn has(t: &Tree, h: &str) -> bool { t.find(h).is_some_and(|i| !t.nodes[i as usize].closed) }

/// (size, free to you, used) of the disk a folder is on. A part may be kept for root, so the last two needn't add up to the first
fn space(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 { return None; }
    let b = |n| n as u64 * s.f_frsize as u64;
    Some((b(s.f_blocks), b(s.f_bavail), b(s.f_blocks - s.f_bfree)))
}

/// A disk to pick, and the names of others in the list that share its space
#[derive(Debug, PartialEq)]
struct Offer { path: String, with: Vec<String> }

/// The disk / is on, then those with other files of yours: on a drive of this computer, network drives aren't asked.
/// One disk can be mounted in parts. A part is left out only when the scan of a listed one has its files already
fn disks(text: &str) -> Vec<Offer> {
    let all = mounts(text);
    let mut some: Vec<&Mount> = all.iter().filter(|m| m.path == "/" || m.source.starts_with("/dev/") || m.kind == "zfs")
        // a snap's or a disc's files can't be cleaned, and what the computer starts from isn't yours to
        .filter(|m| m.path == "/" || !matches!(m.kind.as_str(), "squashfs" | "erofs" | "iso9660" | "udf") && !["/boot", "/efi"].iter().any(|b| holds(b, &m.path))).collect();
    // the widest first, so that the order they were mounted in doesn't matter
    some.sort_by_key(|m| (m.path != "/", m.folder.len(), m.path.len(), &m.path));
    let mut list: Vec<&Mount> = vec![];
    for m in some { if !list.iter().any(|l| (&l.source, &l.part) == (&m.source, &m.part) && holds(&l.folder, &m.folder)) { list.push(m); } }
    // the walk goes on from one Btrfs subvolume into those mounted in it
    let reached = |m: &Mount| {
        let mut m = m;
        while let Some(up) = all.iter().filter(|u| u.path != m.path && holds(&u.path, &m.path)).max_by_key(|u| u.path.len()).filter(|u| m.kind == "btrfs" && u.source == m.source) {
            if list.iter().any(|l| l.path == up.path) { return true; }
            m = up;
        }
        false
    };
    let mut list: Vec<&Mount> = list.iter().filter(|m| !reached(m)).copied().collect();
    list.sort_by_key(|m| &m.path);
    list.iter().map(|m| Offer { path: m.path.clone(), with: list.iter().filter(|o| o.path != m.path && o.source == m.source && m.source.starts_with("/dev/")).map(|o| label(&o.path).into()).collect() }).collect()
}
fn label(path: &str) -> &str { if path == "/" { "System drive" } else { path } }
fn listed() -> Vec<Offer> { disks(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default()) }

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
            let (tree, mine) = tokio::task::spawn_blocking(move || {
                let t = walk(&if me.path.is_empty() { root() } else { me.path.clone() }, &[], &me.prog);
                let mine = home().filter(|h| me.path.is_empty() && root() == "/" && !has(&t, h)).map(|h| Arc::new(walk(&h, &[], &me.prog)));
                (Some(Arc::new(t)), mine)
            }).await.unwrap_or_default();
            let tree = tree.filter(|t| !self.prog.stop.load(Ordering::Relaxed) && !t.nodes[0].closed);
            let meta = {
                let mut st = self.st.lock().unwrap();
                st.running = false;
                if let Some(t) = &tree { let now = now_ms(); (st.took, st.at, st.scanned, st.tree) = (now - st.started, now, Some(t.nodes[0].size), Some(t.clone())); }
                [st.at, st.took, 0]
            };
            if tree.is_some() { *self.home.lock().unwrap() = mine.clone(); }
            self.used.store(now_ms(), Ordering::Relaxed);
            c.sources.poke("storage");
            let (f, g) = (c.data.join(MAP), c.data.join(HOME));
            if let Some(t) = tree.filter(|_| self.path.is_empty()) { let _ = tokio::task::spawn_blocking(move || { if let Some(h) = mine { let _ = h.save(&g, meta); } t.save(&f, meta) }).await; }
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
                if !tokio::task::spawn_blocking(move || listed().iter().any(|d| d.path == v)).await.unwrap_or(false) { return Err(ApiErr::gone("That disk isn't mounted any more")); }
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
                    let row = |d: &Offer| { let (total, free, used) = space(&d.path)?; Some(json!({ "name": label(&d.path), "path": d.path, "boot": d.path == "/", "kind": "disk", "with": d.with, "total": total, "free": free, "used": used })) };
                    let list = if demo { vec![Offer { path: "/".into(), with: vec![] }] } else { listed() };
                    // an action answers with an object: server.rs makes a bare list empty
                    json!({ "list": list.iter().filter_map(row).collect::<Vec<_>>() })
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
            "clean" => Ok(json!({ "items": self.items(c).await.iter().map(clean::Item::json).collect::<Vec<_>>() })),
            "run" => self.run(c, p.str_of("id"), p["byHand"] == true).await,
            "stopClean" => Ok(json!({ "active": false })), // each step is one move, with nothing to stop halfway
            // the Trash gives space back when it's emptied, which Hunt doesn't do
            "freed" => Ok(json!({ "since": 0, "log": [] })),
            _ => Err(ApiErr::gone("Not available on Linux yet")),
        }
    }

    pub fn quiet(name: &str) -> bool { !matches!(name, "scan" | "stop" | "run") }

    pub fn running(&self) -> bool { self.boot.st.lock().unwrap().running || self.other.lock().unwrap().as_ref().is_some_and(|s| s.st.lock().unwrap().running) }

    /// The scan of a disk, if there is one
    fn of(&self, vol: &str) -> Option<Arc<Scan>> {
        if vol.is_empty() { Some(self.boot.clone()) } else { self.other.lock().unwrap().clone().filter(|s| s.path == vol) }
    }

    /// The Clean list: worked out from the last scan each time, without what has gone since
    async fn items(&self, c: &Ctx) -> Vec<clean::Item> {
        if c.demo { return vec![]; }
        let (Some(t), Some(h)) = (self.tree(c, "").await, home()) else { return vec![] };
        // judged as of the scan, not today: a saved one doesn't know what you worked on since
        let at = self.boot.st.lock().unwrap().at;
        let Some(t) = (if has(&t, &h) { Some(t) } else { self.home_tree(c, at).await }) else { return vec![] };
        tokio::task::spawn_blocking(move || {
            let mut items = clean::findings(&t, &h, at);
            items.retain_mut(|i| i.look("", std::path::Path::new(&h), now_ms()));
            clean::in_use(&mut items, &clean::programs(), "");
            items
        }).await.unwrap_or_default()
    }

    async fn home_tree(&self, c: &Ctx, at: i64) -> Option<Arc<Tree>> {
        let held = self.boot.home.lock().unwrap().clone();
        if held.is_some() { return held; }
        let t = load(c, HOME).await.filter(|m| m.1[0] == at).map(|m| Arc::new(m.0));
        *self.boot.home.lock().unwrap() = t.clone();
        t
    }

    async fn run(&self, c: &Ctx, id: &str, by_hand: bool) -> ApiResult<Value> {
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        let _one = self.cleaning.lock().await;
        let item = self.items(c).await.into_iter().find(|i| i.id == id).ok_or_else(|| ApiErr::gone("That isn't in the list any more"))?;
        let path = item.path.clone();
        // started since the list was shown, or the page wouldn't have it picked
        let running = item.running.filter(|_| !by_hand).map(|who| format!("{who} is running in this project, so Hunt doesn't pick it any more. Tick it yourself if it can go"));
        let done = match item.blocked.or(running) {
            Some(b) => Err(b),
            None => tokio::task::spawn_blocking(move || clean::clean(&path, std::path::Path::new(&home().ok_or("Hunt can't find your home folder")?))).await.unwrap_or_else(|e| Err(e.to_string())),
        };
        let mut line = json!({ "t": now_ms(), "do": id, "path": item.path, "size": item.size, "how": "trash", "status": if done.is_ok() { "done" } else { "failed" } });
        match &done { Ok(to) => line["to"] = json!(to.to_string_lossy()), Err(e) => line["error"] = json!(e) }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(c.data.join(LOG)) { let _ = std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()); }
        done.map(|_| json!({ "freed": 0, "size": item.size })).map_err(ApiErr::bad)
    }

    /// The last scan, so a restart opens on it. Only its totals stay until the page asks for the map
    async fn restore(&self, c: &Ctx) {
        if std::mem::replace(&mut self.boot.st.lock().unwrap().restored, true) { return; }
        forget(&c.data.join("storage-map.bin"));
        let Some((t, [at, took, _])) = load(c, MAP).await else { return };
        let mut st = self.boot.st.lock().unwrap();
        if st.at == 0 { (st.at, st.took, st.scanned) = (at, took, Some(t.nodes[0].size)); }
    }

    async fn tree(&self, c: &Ctx, vol: &str) -> Option<Arc<Tree>> {
        self.restore(c).await;
        let s = self.of(vol)?;
        s.used.store(now_ms(), Ordering::Relaxed);
        let at = { let st = s.st.lock().unwrap(); if st.tree.is_some() || !vol.is_empty() { return st.tree.clone(); } st.at };
        let (t, meta) = load(c, MAP).await?;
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
        *self.boot.home.lock().unwrap() = None;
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

/// Takes away a map this Hunt can't use: a plain file at this very place that starts as Hunt's maps do
fn forget(old: &std::path::Path) {
    let ours = || { let mut b = [0; 5]; std::io::Read::read_exact(&mut std::fs::File::open(old).ok()?, &mut b).ok()?; Some(b == *b"DDMAP") };
    if old.symlink_metadata().is_ok_and(|m| m.is_file()) && ours() == Some(true) { let _ = std::fs::remove_file(old); }
}

async fn load(c: &Ctx, file: &str) -> Option<(Tree, [i64; 3])> {
    let f = c.data.join(file);
    tokio::task::spawn_blocking(move || Tree::load(&f)).await.ok().flatten()
}

pub fn full_disk_access() -> bool { true }

#[cfg(test)]
mod tests {
    use super::*;

    fn at(folder: &str, path: &str, kind: &str, source: &str, more: &str) -> String { format!("22 1 0:30 {folder} {path} rw shared:1 - {kind} {source} rw,relatime{more}\n") }
    /// what's offered, whatever order it was mounted in, and what shares a disk
    fn offered(lines: &[String]) -> (Vec<String>, Vec<(String, String)>) {
        let mut back = lines.to_vec();
        back.reverse();
        let (one, other) = (disks(&lines.concat()), disks(&back.concat()));
        assert_eq!(one, other, "the order must not matter");
        (one.iter().map(|d| d.path.clone()).collect(), one.iter().filter(|d| !d.with.is_empty()).map(|d| (d.path.clone(), d.with.join(", "))).collect())
    }

    #[test]
    fn other_disks_are_drives_of_this_computer_each_once() {
        let (paths, shared) = offered(&[at("/", "/", "ext4", "/dev/sda2", ""), at("/", "/proc", "proc", "proc", ""), at("/", "/boot/efi", "vfat", "/dev/sda1", ""), at("/", "/home", "ext4", "/dev/sdb1", ""),
            at("/", "/srv/again", "ext4", "/dev/sdb1", ""), at("/me/files", "/srv/files", "ext4", "/dev/sdb1", ""), at("/", "/snap/core/1", "squashfs", "/dev/loop0", ""), at("/", "/mnt/nas", "nfs4", "nas:/x", ""),
            at("/", "/run/media/me/USB\\040STICK", "exfat", "/dev/sdc1", ""), at("/var/snap", "/var/snap", "ext4", "/dev/sda2", "")]);
        assert_eq!((paths, shared.len()), (vec!["/".into(), "/home".into(), "/run/media/me/USB STICK".into()], 0));
    }

    #[test]
    fn subvolumes_of_one_disk_are_each_offered_unless_a_scan_goes_into_them() {
        let sub = |folder: &str, path: &str, part: &str| at(folder, path, "btrfs", "/dev/sdb1", &format!(",subvolid=256,subvol={part}"));
        // / on another disk
        let (paths, shared) = offered(&[at("/", "/", "ext4", "/dev/sda2", ""), sub("/@home", "/home", "/@home"), sub("/@data", "/data", "/@data"), sub("/@data/films", "/films", "/@data"), sub("/@home/x", "/home/me/x", "/@home")]);
        assert_eq!(paths, ["/", "/data", "/home"]);
        assert_eq!(shared, [("/data".into(), "/home".into()), ("/home".into(), "/data".into())]);
        // Fedora Workstation, and a disk whose top is mounted too: its subvolumes aren't gone into from there
        assert_eq!(offered(&[sub("/root", "/", "/root"), sub("/home", "/home", "/home")]).0, ["/"]);
        let (paths, shared) = offered(&[sub("/@", "/", "/@"), sub("/", "/mnt/top", "/"), at("/", "/srv", "nfs4", "nas:/x", ""), sub("/@www", "/srv/www", "/@www")]);
        assert_eq!((paths, &*shared[0].1), (vec!["/".into(), "/srv/www".into()], "/srv/www"));
    }

    #[test]
    fn atomic_desktops_offer_what_holds_the_home_folder() {
        const DEPLOY: &str = "/ostree/deploy/fedora";
        // one Btrfs disk, /var in the system's subvolume or in one of its own
        let sub = |folder: String, path: &str, part: &str| at(&folder, path, "btrfs", "/dev/sda3", &format!(",subvolid=256,subvol={part}"));
        let small = at("/", "/", "overlay", "composefs", ",lowerdir=/run/ostree/.private/cfsroot-lower");
        let top = [small.clone(), sub(format!("/root{DEPLOY}/deploy/abc.0/etc"), "/etc", "/root"), sub("/root".into(), "/sysroot", "/root"), sub("/home".into(), "/var/home", "/home")];
        let (paths, shared) = offered(&[&top[..], &[sub(format!("/root{DEPLOY}/var"), "/var", "/root")]].concat());
        assert_eq!(paths, ["/", "/sysroot", "/var/home"]);
        assert_eq!(shared[1], ("/var/home".into(), "/sysroot".into()));
        assert_eq!(offered(&[&top[..], &[sub("/var".into(), "/var", "/var")]].concat()).0, ["/", "/sysroot", "/var"], "a scan of /var goes into /var/home");
        // ext4: all of it is one folder tree
        let ext = |folder: &str, path: &str| at(folder, path, "ext4", "/dev/sda3", "");
        assert_eq!(offered(&[small, ext(&format!("{DEPLOY}/deploy/abc.0/etc"), "/etc"), ext("/", "/sysroot"), ext(&format!("{DEPLOY}/var"), "/var")]).0, ["/", "/sysroot"]);
    }

    #[test]
    fn only_hunts_own_old_map_is_taken_away() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |n: &str| tmp.path().join(n);
        for (name, text) in [("ours", "DDMAP7 and so on"), ("other", "my own notes"), ("short", "DD")] { std::fs::write(at(name), text).unwrap(); }
        std::os::unix::fs::symlink(at("ours"), at("link")).unwrap();
        std::fs::create_dir(at("folder")).unwrap();
        for name in ["link", "other", "short", "folder", "none"] { forget(&at(name)); }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 5);
        forget(&at("ours"));
        assert!(!at("ours").exists() && std::fs::read_dir(tmp.path()).unwrap().count() == 4);
    }

    #[test]
    fn a_disk_has_a_size_and_what_is_used_fits_in_it() {
        let (total, free, used) = space("/").unwrap();
        assert!(total > 0 && free + used <= total && used > 0);
        assert!(space("/nope").is_none());
    }
}
