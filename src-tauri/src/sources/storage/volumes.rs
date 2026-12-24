//! Enumerates mounted volumes, reads Disk Arbitration metadata and scans other disks.
use super::hidden;
use super::scan::ASKS;
use super::state::{Storage, VolScan};
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, home, now_ms};
use crate::walk::{self, Tree};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub(super) const DATA: &str = "/System/Volumes/Data";

impl Storage {
    /// a folder of its own as the map root, scanned like a disk (read-only)
    pub(super) async fn choose_folder() -> ApiResult<Value> {
        let Some(path) = crate::util::choose_folder("Pick a folder to map").await else { return Ok(json!({ "cancelled": true })) };
        let path = match path.trim_end_matches('/') { "" => "/", p => p };
        let h = host_of(path).ok_or_else(|| ApiErr::gone("That folder's disk isn't mounted"))?;
        let host = json!({ "path": h.path, "name": h.path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("Macintosh HD"),
            "total": h.total, "free": h.free });
        if h.path != path { return Ok(json!({ "path": path, "host": host })); } // a plain folder
        // a mount's own root: a disk when the picker lists it, judged like the listing judges it
        let owned = path.to_string();
        let (listed, excluded) = tokio::task::spawn_blocking(move || mount_pick(&owned)).await.unwrap_or_default();
        match disk_pick(path, listed, excluded).map_err(ApiErr::bad)? {
            Some(disk) => Ok(json!({ "path": disk, "disk": true })),
            None => Ok(json!({ "path": path, "host": host })),
        }
    }

    pub(super) fn start_volume(&self, p: &Value) -> ApiResult<Value> {
        let path = vol_of(p).to_string();
        // a fresh look at the mount table (never a stat that waits on a server): it may have just been plugged in or out
        let folder = p["folder"] == true;
        let Some(host) = host_of(&path).filter(|h| folder || h.path == path) else {
            return Err(ApiErr::gone(if folder { "That folder's disk isn't mounted" } else { "That disk is no longer mounted" }));
        };
        if !self.begin_volume(&path, &host.path).map_err(ApiErr::bad)? { return Ok(json!({})); }
        let me = &crate::state::ctx().sources.storage;
        tokio::task::spawn_blocking(move || { me.walk_volume(&path); crate::state::ctx().sources.poke("storage"); });
        Ok(json!({}))
    }

    pub(super) fn stop_volume(&self) -> ApiResult<Value> {
        // the page sees it stopped now, even if the walk is stuck on a network mount
        self.vprog.stop.store(true, Ordering::Relaxed);
        self.vol.lock().unwrap().running = false;
        Ok(json!({}))
    }

    /// The mounted disks, listed at most every 30s and only when the page asks
    pub(super) async fn volumes(&self, fresh: bool) -> Vec<Value> {
        let (old, mut rx) = {
            let mut g = self.vols.lock().await;
            if let Some((t, v)) = g.0.as_ref() { if !fresh && now_ms() - t < 30_000 { return v.clone(); } }
            let rx = g.1.get_or_insert_with(|| {
                let (tx, rx) = tokio::sync::watch::channel(None);
                tokio::spawn(async move {
                    let v = tokio::task::spawn_blocking(volumes).await.unwrap_or_default();
                    let me = &crate::state::ctx().sources.storage;
                    *me.vols.lock().await = (Some((now_ms(), v.clone())), None);
                    let _ = tx.send(Some(v));
                });
                rx
            }).clone();
            (g.0.clone().map(|(_, v)| v).unwrap_or_default(), rx)
        };
        // everyone shares the one listing, waiting at most 5s before taking the last list
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), rx.wait_for(Option::is_some)).await;
        let Ok(Ok(v)) = got.map(|r| r.map(|v| v.clone().unwrap_or_default())) else { return old };
        let path = self.vol.lock().unwrap().path.clone();
        let mount = self.vol.lock().unwrap().mount.clone();
        if !path.is_empty() && host_of(&mount).is_none_or(|h| h.path != mount) { // its disk unmounted: the page lets a folder go too
            self.vol_let_go(i64::MAX);
            self.vol.lock().unwrap().gone = path;
        }
        v
    }

    /// Another disk's map that nobody looked at since `before` goes
    pub(super) fn vol_let_go(&self, before: i64) {
        let mut v = self.vol.lock().unwrap();
        if !v.running && v.used < before { v.tree = None; v.at = 0; }
    }

    /// The map a tree or reveal reads: the startup disk's, or the picked disk's
    pub(super) async fn map_for(&self, c: &Ctx, volume: &str) -> Option<Arc<Tree>> {
        if matches!(volume, "" | "/") { self.tree(c).await } else { self.vol_map(volume) }
    }

    pub(super) fn vol_map(&self, vol: &str) -> Option<Arc<Tree>> {
        let mut v = self.vol.lock().unwrap();
        v.used = now_ms();
        v.tree.clone().filter(|_| v.path == vol)
    }

    /// Walks another disk from its mount path: blocking, a scan already under way wins
    /// Marks a scan of another disk as started, so a Stop right after counts. Ok(false): that disk is already being scanned
    pub(super) fn begin_volume(&self, path: &str, mount: &str) -> Result<bool, &'static str> {
        let mut v = self.vol.lock().unwrap();
        if v.running { return if v.path == path { Ok(false) } else { Err("Another disk's scan is still finishing. Try again in a moment") }; }
        if v.walking { return Err("The stopped scan is still finishing. Try again in a moment"); }
        // a rescan of the same disk keeps its map until the new one is done
        if v.path != path { *v = VolScan { path: path.into(), mount: mount.into(), ..Default::default() }; }
        v.gone.clear();
        (v.running, v.walking, v.started, v.used) = (true, true, now_ms(), now_ms());
        self.vprog.stop.store(false, Ordering::Relaxed);
        self.vprog.files.store(0, Ordering::Relaxed);
        self.vprog.bytes.store(0, Ordering::Relaxed);
        Ok(true)
    }

    /// Walks another disk from its mount path: blocking, after begin_volume
    pub(super) fn walk_volume(&self, path: &str) {
        // the startup scan's skip list: folders macOS asks about, counted for the Full Disk Access line
        let h = home().to_string_lossy().into_owned();
        let skip: Vec<String> = if full_disk_access() { vec![] } else {
            ASKS.iter().map(|s| format!("{h}/{s}")).filter(|s| s.starts_with(&format!("{path}/")) && Path::new(s).exists()).collect()
        };
        self.vol.lock().unwrap().skipped = skip.len();
        let tree = walk::walk(path, &skip, &self.vprog);
        let mounted = Path::new(path).is_dir();
        let mut v = self.vol.lock().unwrap();
        (v.running, v.walking) = (false, false);
        if !mounted { (v.tree, v.at) = (None, 0); return; } // the disk went away mid-scan
        if self.vprog.stop.load(Ordering::Relaxed) { return; } // stopped: the last map stays
        (v.tree, v.at, v.took, v.used) = (Some(Arc::new(tree)), now_ms(), now_ms() - v.started, now_ms());
    }

    #[cfg(test)]
    pub(super) fn scan_volume(&self, path: &str) { if self.begin_volume(path, path) == Ok(true) { self.walk_volume(path); } }

    pub(super) fn vol_json(&self) -> Value {
        let v = self.vol.lock().unwrap();
        let (files, bytes) = (self.vprog.files.load(Ordering::Relaxed), self.vprog.bytes.load(Ordering::Relaxed));
        json!({ "path": v.path, "gone": v.gone, "skipped": v.skipped, "scan": { "running": v.running, "files": files, "bytes": bytes, "started": v.started, "took": v.took, "at": v.at,
            "scanned": v.tree.as_ref().map(|t| t.nodes[0].size) } })
    }

    pub(super) async fn disk(&self) -> Value {
        if let Some((t, d)) = self.st.lock().unwrap().disk.clone() { if now_ms() - t < 30_000 { return d; } }
        let d = tokio::task::spawn_blocking(disk_now).await.unwrap_or(Value::Null);
        self.st.lock().unwrap().disk = Some((now_ms(), d.clone()));
        d
    }

    /// The container's volumes, refreshed in the background at most every 30s (a failure is
    /// cached too, so diskutil never runs per poll); the poll never waits. Swap is read fresh.
    pub(super) fn parts(&self) -> Value {
        let live = crate::migration::var_os("HUNT_STORAGE_ROOT").is_none();
        let ((macos, stale), empty) = {
            let st = self.st.lock().unwrap();
            (cached_parts(&st.parts, now_ms()), st.parts.is_none())
        };
        if stale && live && !self.parts_busy.swap(true, Ordering::Relaxed) {
            let c = crate::state::ctx();
            tokio::spawn(async move {
                // clears the flag even if the refresh panics, so the next poll retries
                struct Busy<'a>(&'a AtomicBool);
                impl Drop for Busy<'_> { fn drop(&mut self) { self.0.store(false, Ordering::Relaxed); } }
                let me = &c.sources.storage;
                let _busy = Busy(&me.parts_busy);
                let v = hidden::volumes().await;
                let first = me.st.lock().unwrap().parts.replace((now_ms(), v)).is_none();
                // the first fill ends "Measuring…"; later refreshes ride the normal poll
                if first { c.sources.poke("storage"); }
            });
        }
        let pending = parts_pending(empty, live, self.parts_busy.load(Ordering::Relaxed));
        let swap = hidden::swap();
        if macos.is_null() && swap.is_null() { return Value::Null; }
        json!({ "macos": macos, "swap": swap, "pending": pending })
    }
}

/// Can Hunt read everything? Opening the privacy database answers without a prompt
/// Only readable with Full Disk Access. macOS 27 has no per-user TCC.db any more, so the system one counts too
pub fn full_disk_access() -> bool {
    [home().join("Library/Application Support/com.apple.TCC/TCC.db"), "/Library/Application Support/com.apple.TCC/TCC.db".into()]
        .iter().any(|p| std::fs::File::open(p).is_ok())
}

pub(super) fn free_bytes() -> Option<u64> {
    let c = std::ffi::CString::new("/").unwrap();
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 { return None; }
    Some(s.f_bavail * s.f_bsize as u64)
}

/// The legend's macOS figure: the mounted volumes disk_now counted plus the unmounted ones the
/// volume list adds (Recovery), and what of that the list doesn't name (volumes you added)
pub(super) fn macos_total(mounted_sum: u64, vols: &Value, devs: &[String]) -> (u64, u64) {
    let vols = vols.as_array().map(Vec::as_slice).unwrap_or_default();
    let is_mounted = |dev: &str| devs.iter().any(|d| d.strip_prefix("/dev/").is_some_and(|d| d == dev || d.starts_with(&format!("{dev}s"))));
    let bytes = |v: &Value| v["bytes"].as_u64().unwrap_or(0);
    let unmounted: u64 = vols.iter().filter(|v| !is_mounted(v["dev"].as_str().unwrap_or(""))).map(bytes).sum();
    let system = mounted_sum + unmounted;
    (system, system.saturating_sub(vols.iter().map(bytes).sum()))
}

/// Still waiting on the first diskutil read: nothing cached and a read in flight
/// (a failed read caches Null or `[]`; a panicked one clears busy, so it stops being pending)
pub(super) fn parts_pending(empty: bool, live: bool, busy: bool) -> bool {
    live && empty && busy
}

/// A cached value and whether it's due a refresh; reading never moves the timestamp
pub(super) fn cached_parts(cache: &Option<(i64, Value)>, now: i64) -> (Value, bool) {
    match cache { Some((t, v)) => (v.clone(), now - t >= 30_000), None => (Value::Null, true) }
}

/// /dev/disk3s1s1 -> "3": every volume in that APFS container shares its space
pub(super) fn container_of(dev: &str) -> String {
    dev.trim_start_matches("/dev/disk").split('s').next().unwrap_or("").to_string()
}

/// The disk as macOS splits it: the volumes sharing the startup disk, and what's purgeable
fn disk_now() -> Value {
    let mounts = mounts();
    let cstr = |b: &[libc::c_char]| unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned();
    // /dev/disk3s1s1 → disk3: every volume in that APFS container shares its space
    let root = mounts.iter().find(|m| cstr(&m.f_mntonname) == "/");
    let Some(root) = root else { return Value::Null };
    let rb = container_of(&cstr(&root.f_mntfromname));
    let (mut data, mut system, mut swap) = (0u64, 0u64, 0u64);
    for m in &mounts {
        if cstr(&m.f_fstypename) != "apfs" || container_of(&cstr(&m.f_mntfromname)) != rb { continue; }
        let used = volume_used(&cstr(&m.f_mntonname));
        match cstr(&m.f_mntonname).as_str() { DATA => data += used, "/System/Volumes/VM" => swap += used, _ => system += used }
    }
    let total = root.f_blocks * root.f_bsize as u64;
    let free = root.f_bavail * root.f_bsize as u64;
    json!({ "total": total, "free": free, "purgeable": purgeable(free), "data": data, "system": system, "swap": swap })
}

/// The disk a scan or tree asks for: empty or "/" is the startup disk
pub(super) fn vol_of(p: &Value) -> &str { match p.str_of("volume") { "/" => "", v => v } }

/// A mount as getmntinfo lists it
pub struct Mount { pub path: String, pub fs: String, pub flags: u32 }

/// What Disk Arbitration says about a mount's device: a disk image, or a disk on an external bus
#[derive(Default, Clone, Copy)]
pub struct Device { pub image: bool, pub external: bool }

impl Device {
    /// `internal`: Disk Arbitration's DeviceInternal, None when it doesn't say
    pub(super) fn from_da(model: &str, protocol: &str, internal: Option<bool>) -> Self {
        let image = model == "Disk Image" || matches!(protocol, "Disk Image" | "Virtual Interface");
        Self { image, external: !image && internal == Some(false) }
    }
}

/// Disks Finder lists as locations: the startup disk and every mount not marked nobrowse, never macOS's own
pub fn browsable(m: &Mount) -> bool {
    m.path == "/" || m.flags & libc::MNT_DONTBROWSE as u32 == 0 && !m.path.starts_with("/System/Volumes/")
        && !m.path.starts_with("/private/var/") && !matches!(m.fs.as_str(), "devfs" | "autofs")
}

/// Time Machine's own mounts: backup destinations and snapshot mounts
fn time_machine(path: &str, from: &str) -> bool {
    path.contains("com.apple.TimeMachine") || path.contains(".timemachine") || from.contains("TimeMachine")
}

/// Worth asking Disk Arbitration about: any local mount under /Volumes that isn't Time Machine's
pub(super) fn candidate(m: &Mount, from: &str) -> bool {
    m.path.starts_with("/Volumes/") && m.flags & libc::MNT_LOCAL as u32 != 0 && !time_machine(&m.path, from)
}

/// The disk picker's list: browsable disks plus nobrowse disks under /Volumes on an external bus. Never a
/// mounted .dmg, Time Machine, or a nobrowse network mount
pub fn listed(m: &Mount, from: &str, dev: Device) -> bool {
    if dev.image || time_machine(&m.path, from) { return false; }
    browsable(m) || candidate(m, from) && dev.external
}

/// Every mounted disk worth a map: name, mount path, size, free, internal or removable
fn volumes() -> Vec<Value> {
    use objc2_foundation::{NSArray, NSNumber, NSString, NSURL, NSURLVolumeIsInternalKey, NSURLVolumeIsRemovableKey, NSURLVolumeLocalizedNameKey};
    let cstr = |b: &[libc::c_char]| unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned();
    let keys = unsafe { [NSURLVolumeLocalizedNameKey, NSURLVolumeIsInternalKey, NSURLVolumeIsRemovableKey] };
    let da = Da::default();
    mounts().into_iter().filter(|m| {
        if m.f_blocks == 0 { return false; }
        let (mount, from, dev) = mount_facts(m, &da);
        listed(&mount, &from, dev)
    }).map(|m| {
        let path = cstr(&m.f_mntonname);
        let (total, free) = (m.f_blocks * m.f_bsize as u64, m.f_bavail * m.f_bsize as u64);
        let name = path.rsplit('/').next().unwrap_or("").to_string();
        // a network or FUSE mount gets nothing that could block on a stale server: statfs (MNT_NOWAIT) only
        if m.f_flags & libc::MNT_LOCAL as u32 == 0 {
            let kind = if matches!(cstr(&m.f_fstypename).as_str(), "nfs" | "smbfs" | "afpfs" | "webdav" | "ftp") { "network" } else { "external" };
            return json!({ "name": name, "path": path, "total": total, "free": free, "used": total.saturating_sub(free), "kind": kind,
                "internal": false, "removable": false, "boot": false });
        }
        let d = NSURL::fileURLWithPath(&NSString::from_str(&path)).resourceValuesForKeys_error(&NSArray::from_slice(&keys)).ok();
        let flag = |k| d.as_ref().and_then(|d| d.objectForKey(k)).and_then(|v| v.downcast::<NSNumber>().ok()).is_some_and(|n| n.boolValue());
        let name = d.as_ref().and_then(|d| d.objectForKey(keys[0])).and_then(|v| v.downcast::<NSString>().ok()).map(|s| s.to_string())
            .unwrap_or(name);
        // its own share, not its APFS container's (0 where the filesystem can't say)
        let used = Some(volume_used(&path)).filter(|u| *u > 0).unwrap_or(total.saturating_sub(free));
        // the startup disk too: an external boot disk says external
        // FileVault: the volume's encrypted flag says false on Apple silicon, fdesetup knows
        let encrypted = path == "/" && filevault();
        let kind = if flag(keys[2]) { "removable" } else if flag(keys[1]) { "internal" } else { "external" };
        json!({ "name": name, "path": path, "total": total, "free": free, "used": used, "kind": kind,
                "internal": flag(keys[1]), "removable": flag(keys[2]), "boot": path == "/", "encrypted": encrypted })
    }).collect()
}

/// FileVault on? Asked at most hourly: turning it on or off is rare
/// A failed ask is retried after a minute
fn filevault() -> bool {
    static AT: Mutex<Option<(i64, i64, bool)>> = Mutex::new(None); // asked at, keep for, answer
    if let Some((at, keep, on)) = *AT.lock().unwrap() { if now_ms() - at < keep { return on; } }
    let on = fdesetup(); // off the lock: it can hang
    *AT.lock().unwrap() = Some((now_ms(), if on.is_some() { 3_600_000 } else { 60_000 }, on.unwrap_or(false)));
    on.unwrap_or(false)
}

/// `fdesetup isactive`, given 2s; None when it fails or hangs
fn fdesetup() -> Option<bool> {
    let mut c = std::process::Command::new("/usr/bin/fdesetup").arg("isactive").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let end = now_ms() + 2_000;
    while c.try_wait().ok()?.is_none() {
        if now_ms() > end { let _ = c.kill(); let _ = c.wait(); return None; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut c.stdout.take()?, &mut out).ok()?;
    Some(out.starts_with("true")) // exits 1 when off, still says "false"
}

/// A mount root picked in Finder: Some(disk) to map that disk ("/" for the startup disk's data volume), None to map
/// it as a folder (a nobrowse or otherwise unlisted mount), Err for a .dmg or Time Machine mount
pub(super) fn disk_pick(path: &str, listed: bool, excluded: bool) -> Result<Option<String>, &'static str> {
    if path == "/" || path == DATA { return Ok(Some("/".into())); }
    if excluded { return Err("Hunt doesn't map disk images or Time Machine disks"); }
    Ok(listed.then(|| path.to_string()))
}

/// What the disk picker's listing makes of one mount: its Mount, mntfrom and Device (asked only for candidates)
fn mount_facts(m: &libc::statfs, da: &Da) -> (Mount, String, Device) {
    let cstr = |b: &[libc::c_char]| unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned();
    let (mount, from) = (Mount { path: cstr(&m.f_mntonname), fs: cstr(&m.f_fstypename), flags: m.f_flags }, cstr(&m.f_mntfromname));
    let dev = if candidate(&mount, &from) { da.device(&from) } else { Device::default() };
    (mount, from, dev)
}

/// A mount root: (the picker lists it, it's a .dmg or Time Machine mount)
fn mount_pick(path: &str) -> (bool, bool) {
    let da = Da::default();
    let Some(m) = mounts().into_iter().find(|m| unsafe { std::ffi::CStr::from_ptr(m.f_mntonname.as_ptr()) }.to_bytes() == path.as_bytes()) else { return (false, false) };
    let (mount, from, dev) = mount_facts(&m, &da);
    (m.f_blocks > 0 && listed(&mount, &from, dev), dev.image || time_machine(&mount.path, &from))
}

/// The mount a path lives on, from the mount table alone (MNT_NOWAIT): nothing waits on a stale server
pub(super) struct Host { pub(super) path: String, pub(super) total: u64, pub(super) free: u64 }
pub(super) fn host_of(path: &str) -> Option<Host> {
    let cstr = |b: &[libc::c_char]| unsafe { std::ffi::CStr::from_ptr(b.as_ptr()) }.to_string_lossy().into_owned();
    mounts().into_iter().map(|m| (cstr(&m.f_mntonname), m)).filter(|(p, _)| p == "/" || path == p || path.starts_with(&format!("{p}/")))
        .max_by_key(|(p, _)| p.len())
        .map(|(p, m)| Host { path: p, total: m.f_blocks * m.f_bsize as u64, free: m.f_bavail * m.f_bsize as u64 })
}

/// Every mount, copied out: getmntinfo's shared buffer isn't thread-safe
pub(super) fn mounts() -> Vec<libc::statfs> {
    let n = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if n <= 0 { return vec![]; }
    let mut buf: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; n as usize + 4];
    let size = (buf.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    let n = unsafe { libc::getfsstat(buf.as_mut_ptr(), size, libc::MNT_NOWAIT) };
    buf.truncate(n.max(0) as usize);
    buf
}

/// Refuses a folder with a disk image or a network share mounted somewhere in it: deleting or
/// moving the folder would take that disk's files too
pub(in crate::sources) fn mounted_inside(p: &Path) -> Result<(), String> {
    if !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) { return Ok(()); }
    let p = p.canonicalize().unwrap_or_else(|_| p.into());
    let at = mounts().iter().map(|m| PathBuf::from(unsafe { std::ffi::CStr::from_ptr(m.f_mntonname.as_ptr()) }.to_string_lossy().into_owned())).collect::<Vec<_>>();
    #[cfg(test)]
    let at = [at, MOUNTED.lock().unwrap().clone()].concat();
    match at.iter().find(|m| **m != p && m.starts_with(&p)) {
        Some(m) => Err(format!("A disk is mounted inside it, at {}. Eject that disk first", m.display())),
        None => Ok(()),
    }
}
/// Mounts a test pretends are there
#[cfg(test)]
pub(in crate::sources) static MOUNTED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(vec![]);

/// One Disk Arbitration session per listing, made on the first question
#[derive(Default)]
pub(super) struct Da(std::cell::OnceCell<CfRef>);

type CfRef = *const std::ffi::c_void;
#[link(name = "DiskArbitration", kind = "framework")]
unsafe extern "C" {
    fn DASessionCreate(a: CfRef) -> CfRef;
    fn DADiskCreateFromBSDName(a: CfRef, s: CfRef, name: *const std::ffi::c_char) -> CfRef;
    fn DADiskCopyDescription(d: CfRef) -> CfRef;
    static kDADiskDescriptionDeviceModelKey: CfRef;
    static kDADiskDescriptionDeviceProtocolKey: CfRef;
    static kDADiskDescriptionDeviceInternalKey: CfRef;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryGetValue(d: CfRef, k: CfRef) -> CfRef;
    fn CFStringGetCString(s: CfRef, buf: *mut std::ffi::c_char, len: isize, enc: u32) -> bool;
    fn CFGetTypeID(r: CfRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFRelease(r: CfRef);
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(b: CfRef) -> bool;
}

impl Da {
    /// /dev/diskNsM by its model and bus protocol
    pub(super) fn device(&self, dev: &str) -> Device {
        let Ok(name) = std::ffi::CString::new(dev.trim_start_matches("/dev/")) else { return Device::default() };
        let session = *self.0.get_or_init(|| unsafe { DASessionCreate(std::ptr::null()) });
        if session.is_null() { return Device::default(); }
        unsafe {
            let disk = DADiskCreateFromBSDName(std::ptr::null(), session, name.as_ptr());
            let desc = if disk.is_null() { std::ptr::null() } else { DADiskCopyDescription(disk) };
            let text = |key: CfRef| -> String {
                let v = if desc.is_null() { std::ptr::null() } else { CFDictionaryGetValue(desc, key) };
                let mut buf = [0 as std::ffi::c_char; 64];
                if v.is_null() || CFGetTypeID(v) != CFStringGetTypeID() || !CFStringGetCString(v, buf.as_mut_ptr(), 64, 0x0800_0100) { return String::new(); }
                std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
            };
            let iv = if desc.is_null() { std::ptr::null() } else { CFDictionaryGetValue(desc, kDADiskDescriptionDeviceInternalKey) };
            let internal = (!iv.is_null() && CFGetTypeID(iv) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(iv));
            let d = Device::from_da(&text(kDADiskDescriptionDeviceModelKey), &text(kDADiskDescriptionDeviceProtocolKey), internal);
            for r in [desc, disk] { if !r.is_null() { CFRelease(r); } }
            d
        }
    }
}

impl Drop for Da {
    fn drop(&mut self) { if let Some(&s) = self.0.get() { if !s.is_null() { unsafe { CFRelease(s) } } } }
}

/// A volume's own share of its container: statfs only knows the container's total
fn volume_used(mount: &str) -> u64 {
    let Ok(c) = std::ffi::CString::new(mount) else { return 0 };
    let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
    al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    al.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_SPACEUSED;
    let mut buf = [0u8; 16];
    if unsafe { libc::getattrlist(c.as_ptr(), &mut al as *mut _ as *mut _, buf.as_mut_ptr() as *mut _, buf.len(), 0) } != 0 { return 0; }
    u64::from_ne_bytes(buf[4..12].try_into().unwrap())
}

/// Space macOS frees by itself when it's needed (snapshots, iCloud copies, caches it manages)
fn purgeable(free: u64) -> u64 {
    use objc2_foundation::{NSNumber, NSString, NSURL, NSURLVolumeAvailableCapacityForImportantUsageKey};
    let url = NSURL::fileURLWithPath(&NSString::from_str("/"));
    let key = unsafe { NSURLVolumeAvailableCapacityForImportantUsageKey };
    let Ok(d) = url.resourceValuesForKeys_error(&objc2_foundation::NSArray::from_slice(&[key])) else { return 0 };
    let important = d.objectForKey(key).and_then(|v| v.downcast::<NSNumber>().ok()).map(|n| n.longLongValue()).unwrap_or(0);
    (important.max(0) as u64).saturating_sub(free)
}
