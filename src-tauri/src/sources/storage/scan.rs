//! Schedules full and quick scans, publishes scan state and runs automatic checks.
use super::findings::{
    CACHES, DAY, How, Item, derived_data, docker, docker_freed, findings, settle, simulators,
};
use super::hidden;
use super::hidden::{Skipped, Snapshots};
use super::map::MAP;
use super::state::{Quick, Storage};
use super::volumes::{DATA, free_bytes, full_disk_access, macos_total, mounts};
use crate::state::Ctx;
use crate::util::{ApiResult, find_bin, home, now_ms};
use crate::walk::{self, Progress, Tree};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// the quick look's walker threads: all of them, for a fast onboarding number
// ponytail: costs the first full scan ~+25% (only onboarding's first run asks); 2 threads keeps it ~+10% but the number crawls
const QUICK_THREADS: usize = 12;

/// Folders macOS asks the user about (or hides) unless Hunt has Full Disk Access:
/// skipped so a scan never pops a permission prompt
pub(super) const ASKS: [&str; 11] = ["Desktop", "Documents", "Downloads", "Library/Mobile Documents", "Library/CloudStorage", "Library/Containers", "Library/Group Containers",
    "Pictures/Photos Library.photoslibrary", "Library/Calendars", "Library/Application Support/AddressBook", "Music/Music"];

impl Storage {
    pub(super) fn stop_scan(&self) -> ApiResult<Value> {
        let _st = self.st.lock().unwrap(); // order Stop with starting and publishing a scan
        self.prog.stop.store(true, Ordering::Relaxed);
        self.quick.lock().unwrap().prog.stop.store(true, Ordering::Relaxed);
        self.scan_stopped.notify_waiters();
        Ok(json!({}))
    }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo {
            return Ok(c.demo_data.get("storage"));
        }
        self.since.get_or_init(now_ms);
        self.restore();
        let (mut disk, mut parts) = (self.disk().await, self.parts());
        if disk.is_object() && parts["macos"].is_array() {
            let devs: Vec<String> = mounts().iter().map(|m| unsafe { std::ffi::CStr::from_ptr(m.f_mntfromname.as_ptr()) }.to_string_lossy().into_owned()).collect();
            let (system, other) = macos_total(disk["system"].as_u64().unwrap_or(0), &parts["macos"], &devs);
            disk["system"] = system.into();
            parts["other"] = other.into();
        }
        self.vol_let_go(now_ms() - 5 * 60_000);
        let quick = { let q = self.quick.lock().unwrap(); json!({ "running": q.running, "found": q.found }) };
        let st = self.st.lock().unwrap();
        let (files, bytes) = (self.prog.files.load(Ordering::Relaxed), self.prog.bytes.load(Ordering::Relaxed));
        let scanned = st.tree.as_ref().map(|t| t.nodes[0].size).or(st.scanned);
        Ok(json!({
            "disk": disk,
            "fda": full_disk_access(),
            "demo": c.demo,
            "home": home(),
            "scan": { "running": st.running, "files": files, "bytes": bytes, "started": st.started, "took": st.took, "at": st.at, "scanned": scanned },
            "snapshots": st.snapshots.count,
            "parts": parts,
            "hidden": scanned.map(|n| hidden::breakdown(disk["data"].as_u64().unwrap_or(0), n, st.skipped.as_ref(), st.snapshots)),
            "quick": quick,
            "clean": st.items.iter().filter(|i| i.pick && i.blocked.is_none()).map(|i| i.size).sum::<u64>(),
            // the Clean list's grand total, the sum of its group totals: what cleaning frees (shared bytes stay out)
            "found": st.items.iter().map(|i| i.size).sum::<u64>(),
            "compress": self.compressing(),
            "vol": self.vol_json(),
        }))
    }

    pub fn running(&self) -> bool { self.st.lock().unwrap().running || self.vol.lock().unwrap().running || self.quick.lock().unwrap().running }

    pub(super) fn start(&self, quick: bool) -> ApiResult<Value> {
        let c = crate::state::ctx();
        {
            let mut st = self.st.lock().unwrap();
            if st.running { return Ok(json!({})); }
            self.prog.stop.store(false, Ordering::Relaxed);
            (st.running, st.started) = (true, now_ms());
            // onboarding asks, with no list yet: a quick look at only where findings live, while the full walk runs
            if quick && st.at == 0 && st.items.is_empty() { self.quick_look(c); }
        }
        self.prog.files.store(0, Ordering::Relaxed);
        self.prog.bytes.store(0, Ordering::Relaxed);
        tokio::spawn(async move {
            let me = &c.sources.storage;
            let h = home().to_string_lossy().into_owned();
            // tests point this at a folder of their own, so nothing real is ever offered
            let root = crate::migration::var("HUNT_STORAGE_ROOT").unwrap_or(DATA.into());
            let prefix = if root == DATA { DATA } else { "" };
            let skip: Vec<String> = if full_disk_access() { vec![] } else { ASKS.iter().map(|s| format!("{prefix}{h}/{s}")).collect() };
            let tree = tokio::task::spawn_blocking(move || me.walk(&root, &skip, &c.data)).await.ok();
            let stopped = me.prog.stop.load(Ordering::Relaxed);
            let tree = tree.filter(|_| !stopped).map(Arc::new);
            let items = match &tree { Some(t) => me.list(c, t, now_ms()).await, None => vec![] };
            let published = me.finish_scan(tree, items).await;
            c.sources.poke("storage");
            if published { me.save(c).await; }
        });
        Ok(json!({}))
    }

    /// The Clean list's own rules (findings, DerivedData, simulators, Docker) run over a few walks of
    /// just the places they look: caches, Xcode, the usual project folders. Each walk counts a
    /// hard link or clone with a name outside it as shared, never freed, so this is at most what
    /// the full scan finds there: "at least". Read-only, like the scan.
    pub(super) fn quick_look(&self, c: &'static Ctx) {
        let prog = Arc::new(Progress::default());
        { let mut q = self.quick.lock().unwrap(); q.prog.stop.store(true, Ordering::Relaxed); *q = Quick { running: true, found: 0, prog: prog.clone() }; }
        tokio::spawn(async move {
            let me = &c.sources.storage;
            // still the current look, not stopped: only then does it publish
            let live = || { let q = me.quick.lock().unwrap(); Arc::ptr_eq(&q.prog, &prog) && !prog.stop.load(Ordering::Relaxed) };
            let set = |running: bool, total: u64| { let mut q = me.quick.lock().unwrap(); if Arc::ptr_eq(&q.prog, &prog) { (q.running, q.found) = (running, total); } c.sources.poke("storage"); };
            let h = home().to_string_lossy().into_owned();
            let hdev = std::fs::metadata(&h).map(|m| std::os::unix::fs::MetadataExt::dev(&m)).ok();
            // tests: no docker from outside the fixture
            let mut dock = (!cfg!(test)).then(|| tokio::spawn(docker()));
            // the package caches first (a number in a second or two), Xcode last before projects (simctl is slow)
            let mut roots: Vec<String> = CACHES.iter().map(|x| format!("{h}/{}", x.1)).filter(|p| !p.starts_with(&format!("{h}/Library/Caches/"))).collect();
            roots.extend([format!("{h}/Library/Caches"), format!("{h}/Library/Developer")]);
            // ponytail: common project roots only; a project elsewhere waits for the full scan
            roots.extend(["repos", "code", "Code", "Projects", "projects", "Developer", "src", "dev", "work", "git", "github"].map(|d| format!("{h}/{d}")));
            let (mut total, mut walked) = (0, vec![]);
            for root in roots {
                if !live() { break; }
                if dock.as_ref().is_some_and(|d| d.is_finished()) { total += docker_freed(dock.take().unwrap().await.unwrap_or_default()); }
                if !quick_root(&root, hdev, &h, &mut walked) { continue; }
                let (r, p) = (root.clone(), prog.clone());
                let Ok(t) = tokio::task::spawn_blocking(move || walk::walk_partial(&r, &p, QUICK_THREADS)).await else { continue };
                let mut items = findings(&t, &h, now_ms(), &[], |b| find_bin(b).is_some());
                if root.ends_with("/Library/Developer") {
                    // Stop drops simctl (kill_on_drop) and ends the walk in sims_free
                    let gone = async { while !prog.stop.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(100)).await; } };
                    tokio::select! { (d, s) = async { tokio::join!(derived_data(&t, &h), simulators(&t, &h, prog.clone())) } => { items.extend(d); items.extend(s); }, _ = gone => break }
                }
                if !live() { break; }
                quick_sizes(&mut items, &t, &root);
                settle(&mut items);
                total += items.iter().map(|i| i.size).sum::<u64>();
                set(true, total);
            }
            if let Some(d) = dock.filter(|_| live()) { total += docker_freed(d.await.unwrap_or_default()); }
            set(false, total);
        });
    }

    pub(super) fn walk(&self, root: &str, skip: &[String], data: &Path) -> Tree {
        // Restore may still be rebuilding the clean list. Only the tree is needed here.
        let previous = self.st.lock().unwrap().tree.clone();
        let previous = previous.or_else(|| Tree::load(&data.join(MAP)).map(|(t, _)| Arc::new(t)));
        // ~/.gradle is Gradle's own cache, not a project's .gradle: itemized, so ~/.gradle/caches is listed
        let open = [format!("{}{}/.gradle", if root == DATA { DATA } else { "" }, home().to_string_lossy())];
        let mut tree = walk::walk_open(root, skip, &open, &self.prog);
        if root == DATA { tree.show.clear(); }
        if let Some(old) = previous { hidden::estimate_folders(&mut tree, &old); }
        tree
    }

    pub(super) async fn finish_scan(&self, tree: Option<Arc<Tree>>, items: Vec<Item>) -> bool {
        let stopped = self.scan_stopped.notified();
        let evidence = if tree.is_some() && !self.prog.stop.load(Ordering::Relaxed) {
            tokio::select! {
                _ = stopped => None,
                result = async {
                    let lock = self.snapshot_lock.lock().await;
                    (lock, Snapshots::read().await)
                } => Some(result),
            }
        } else { None };
        let skipped = tree.as_ref().and_then(|t| t.denied.as_ref()).map(|paths| Skipped::from_paths(paths, &home()));
        let mut st = self.st.lock().unwrap();
        st.running = false;
        // the full list is out: onboarding reads it now, the quick look has nothing to add
        { let mut q = self.quick.lock().unwrap(); q.prog.stop.store(true, Ordering::Relaxed); q.running = false; }
        st.disk = None;
        if let (Some(t), Some((_lock, snaps))) = (tree, evidence) {
            if !self.prog.stop.load(Ordering::Relaxed) {
                st.skipped = skipped;
                (st.scanned, st.tree, st.items, st.at, st.took, st.snapshots) =
                    (Some(t.nodes[0].size), Some(t), items, now_ms(), now_ms() - st.started, snaps);
                self.used.store(now_ms(), Ordering::Relaxed);
                return true;
            }
        }
        self.week.store(false, Ordering::Relaxed);
        false
    }

    /// Opt-in, both off by default, checked every minute: a banner when the disk runs low, and
    /// once a week the package managers' download caches cleaned (a fresh scan first)
    pub async fn auto(&'static self, c: &'static Ctx, notify: fn(&str, &str)) {
        if c.demo || self.auto_busy.swap(true, Ordering::Relaxed) { return; }
        // let go even if a check panics, or the alert and the clean stop until a restart
        struct Free(&'static AtomicBool);
        impl Drop for Free { fn drop(&mut self) { self.0.store(false, Ordering::Relaxed); } }
        let _free = Free(&self.auto_busy);
        self.auto_inner(c, notify).await;
    }

    async fn auto_inner(&self, c: &Ctx, notify: fn(&str, &str)) {
        self.let_go();
        let s = c.settings.get();
        // `serve` shows no banners: the log says what ran
        let notify = |t: &str, b: &str| { eprintln!("{t}: {b}"); notify(t, b) };
        if s["diskLowAlert"] == true {
            let gb = s["diskLowGB"].as_f64().unwrap_or(15.0);
            let free = free_bytes().unwrap_or(0) as f64 / 1e9;
            if free > 0.0 { if let Some(low) = low_now(free, gb, self.low.load(Ordering::Relaxed)) {
                self.low.store(low, Ordering::Relaxed);
                if low { notify("Disk almost full", &format!("{free:.0} GB left. Storage shows what's taking the space.")); }
            } }
        }
        if s["weeklyClean"] != true { self.week.store(false, Ordering::Relaxed); return; }
        let (running, at) = { let st = self.st.lock().unwrap(); (st.running, st.at) };
        if running { return; }
        if now_ms() - s["weeklyCleanAt"].as_i64().unwrap_or(0) >= 7 * DAY {
            // counted from the start: a scan you stop doesn't come back every minute
            c.settings.update(|v| v["weeklyCleanAt"] = json!(now_ms()));
            self.week.store(true, Ordering::Relaxed);
            // the list must be what's on disk now: an old scan's caches may be gone or grown
            if now_ms() - at > 3_600_000 { let _ = self.start(false); return; }
        }
        if now_ms() - at > 3_600_000 || !self.week.swap(false, Ordering::Relaxed) { return; }
        // a test's fake home doesn't fence in a tool's own clean command: files only, then
        let test = crate::migration::var_os("HUNT_STORAGE_ROOT").is_some();
        let ids: Vec<(String, bool)> = weekly(&self.st.lock().unwrap().items).map(|i| (i.id.clone(), matches!(i.how, How::Command(_)))).filter(|(_, cmd)| !test || !cmd).collect();
        let (mut freed, mut done) = (0u64, vec![]);
        for (id, cmd) in ids {
            match self.run(c, &id, "").await {
                // a deleted folder frees its size; a tool's prune, only what the disk says it did
                Ok(r) => { freed += r[if cmd { "freed" } else { "size" }].as_u64().unwrap_or(0); done.push(id); }
                Err(e) => eprintln!("Weekly clean {id}: {e}"),
            }
        }
        if !done.is_empty() { notify("Weekly clean", &format!("Freed {:.1} GB from {} download cache{}", freed as f64 / 1e9, done.len(), if done.len() == 1 { "" } else { "s" })); }
        c.sources.poke("storage");
    }
}

/// A quick-look root: a real folder under home with no symlink on the way (one may lead anywhere),
/// on home's disk like the full scan, outside the folders that ask for permission, and walked once:
/// not the same folder as one before (~/code is ~/Code), nor inside one, nor holding one
fn quick_root(root: &str, hdev: Option<u64>, h: &str, walked: &mut Vec<(PathBuf, u64)>) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::symlink_metadata(root) else { return false };
    let Ok(real) = std::fs::canonicalize(root) else { return false };
    let ok = m.is_dir() && Some(m.dev()) == hdev && real == Path::new(root) && real.starts_with(h)
        && !ASKS.iter().any(|a| real.starts_with(format!("{h}/{a}")))
        && !walked.iter().any(|(w, ino)| *ino == m.ino() || real.starts_with(w) || w.starts_with(&real));
    if ok { walked.push((real, m.ino())); }
    ok
}

/// The walk's top holds bytes with names outside it in both its size and its shared (walk_partial
/// puts every clone there too); the full scan counts them only as shared. An item that is the top
/// gives them back, so it frees and holds what the full scan says, and settle keeps the same items.
fn quick_sizes(items: &mut [Item], t: &Tree, root: &str) {
    for i in items.iter_mut().filter(|i| i.path.as_deref() == Some(root)) { i.size = i.size.saturating_sub(t.nodes[0].shared); }
}

/// What the weekly clean takes: the package managers' download caches the Clean list picks by
/// default, nothing an app is using; not JetBrains (every IDE re-indexing each week), not Homebrew
/// (its cleanup also removes old versions of installed tools, more than a download cache)
pub(super) fn weekly(items: &[Item]) -> impl Iterator<Item = &Item> {
    items.iter().filter(|i| i.group == "caches" && i.pick && i.blocked.is_none() && !["cache:jetbrains", "cache:brew"].contains(&i.id.as_str()))
}

/// Whether the low-disk banner state changes: low under the line, clear again 20% above it
pub(super) fn low_now(free_gb: f64, line: f64, was: bool) -> Option<bool> {
    if !was && free_gb < line { Some(true) } else if was && free_gb > line * 1.2 { Some(false) } else { None }
}
