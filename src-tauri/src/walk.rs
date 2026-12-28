//! The Storage map: every folder on the Data volume with its size on disk, read with
//! getattrlistbulk (names and sizes of a whole folder in one call) on a thread per core.
//! Files aren't kept, only each folder's biggest ones and a total for the rest, so a
//! million-file disk stays a few tens of MB.
use std::collections::{HashMap, HashSet};
#[cfg(target_os = "macos")]
use std::ffi::{CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
#[cfg(windows)]
#[path = "windows/walk.rs"]
mod os;
#[cfg(target_os = "linux")]
#[path = "linux/walk.rs"]
mod os;
#[cfg(not(target_os = "macos"))]
use os::read_dir;
#[cfg(target_os = "linux")]
pub use os::{Mount, holds, mounts};

/// Files at least this big are kept by name; the rest of a folder is one "smaller files" total
const BIG: u64 = 1 << 20;
const KEEP_FILES: usize = 24;
/// The biggest files of each kind on the whole disk are kept too: a folder of 500 videos has more
/// than KEEP_FILES worth listing. Bounded, so it costs well under 1 MB whatever the disk holds
pub const KEEP_KIND: usize = 1000;

/// A file that makes its folder a project, so build folders inside it can be told apart
pub const MARKERS: [&str; 15] = [
    "package.json", "Cargo.toml", "go.mod", "pyproject.toml", "requirements.txt", "Package.swift", "pubspec.yaml",
    "build.gradle", "build.gradle.kts", "pom.xml", "mix.exs", "Gemfile", "composer.json", ".git", "Podfile",
];

/// A folder that can't be read or is on another disk. On Windows also a link or a file kept online
#[cfg(any(windows, target_os = "linux"))]
pub const AWAY: u8 = 1;
/// A git repository of its own, .git and all
#[cfg(any(windows, target_os = "linux"))]
pub const CHECKOUT: u8 = 2;
#[cfg(any(windows, target_os = "linux"))]
fn has_git(markers: u16) -> bool { markers & 1 << MARKERS.iter().position(|m| *m == ".git").unwrap() != 0 }

#[derive(Debug, Default, Clone)]
pub struct Node {
    pub name: Box<str>,
    pub parent: u32,
    /// size on disk of everything under it, filled in once the walk ends
    pub size: u64,
    pub files: u64,
    pub kids: Vec<u32>,
    pub big: Vec<(Box<str>, u64)>,
    /// bit i set: MARKERS[i] is in this folder
    pub markers: u16,
    pub mtime: i64,
    /// the latest change to any folder under it (editors save by replacing, which touches the folder)
    pub newest: i64,
    /// couldn't be read (permission) or skipped on purpose
    pub closed: bool,
    /// counted as one: its folders aren't kept (node_modules, .git, apps)
    pub folded: bool,
    /// bytes of hard links and clones with a name in here whose blocks count in a folder above
    /// (they have names elsewhere too): `size` is what deleting this folder frees, and
    /// `size + shared` is what it holds
    pub shared: u64,
    /// every big hard link and clone in this folder (also in `big` when it counts here)
    pub linked: Vec<(Box<str>, u64)>,
    /// bytes counted here that no file directly in here accounts for: hard links and clones
    /// whose names are in several folders under this one. On the top folder, also those with
    /// names outside the walk, which `shared` then repeats: the top's `size` holds them, but
    /// deleting everything walked wouldn't free them
    pub pooled: u64,
    /// what is in it or anywhere under it: AWAY, CHECKOUT
    #[cfg(any(windows, target_os = "linux"))]
    pub notes: u8,
}

/// What a big file is, by its extension
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind { Video, Audio, Image, Archive, Disk, Other }
impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Video, Kind::Audio, Kind::Image, Kind::Archive, Kind::Disk, Kind::Other];
    pub fn id(self) -> &'static str { ["video", "audio", "image", "archive", "disk", "other"][self as usize] }
    // ponytail: .ts is TypeScript far more often than a recording, so it stays Other
    pub fn of(name: &str) -> Kind {
        let ext = name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "mov" | "mp4" | "m4v" | "mkv" | "webm" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "m2ts" | "mts" | "3gp" | "vob" | "mxf" | "ogv" | "dv" => Kind::Video,
            "mp3" | "m4a" | "m4b" | "aac" | "wav" | "aif" | "aiff" | "aifc" | "flac" | "alac" | "caf" | "ogg" | "opus" | "wma" | "ape" | "amr" => Kind::Audio,
            "jpg" | "jpeg" | "png" | "heic" | "heif" | "tif" | "tiff" | "gif" | "webp" | "avif" | "bmp" | "psd" | "psb" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "exr" | "jp2" | "jxl" => Kind::Image,
            "zip" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "tar" | "pkg" | "xip" | "jar" | "whl" | "ipa" | "apk" | "cab" | "deb" | "rpm" | "lz4" => Kind::Archive,
            "dmg" | "iso" | "img" | "sparseimage" | "raw" | "qcow2" | "vmdk" | "vdi" | "vhd" | "vhdx" | "hdd" => Kind::Disk,
            _ => Kind::Other,
        }
    }
}

/// A video macOS has nothing to open or draw it with
pub fn foreign(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|x| ["mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "ogv", "vob"].contains(&x.1.to_ascii_lowercase().as_str()))
}

/// One of the disk's biggest files. `shared`: another name or clone holds the same blocks, so
/// removing this one frees nothing
#[derive(Clone, Debug, PartialEq)]
pub struct Big { pub folder: u32, pub name: Box<str>, pub size: u64, pub mtime: i64, pub shared: bool }

/// The KEEP_KIND biggest files of each kind, a heap per kind with the smallest on top
#[derive(Default)]
struct Top([std::collections::BinaryHeap<std::cmp::Reverse<(u64, std::cmp::Reverse<Box<str>>, u32, i64, bool)>>; 6]);
impl Top {
    fn push(&mut self, name: &str, size: u64, mtime: i64, folder: u32, shared: bool) {
        let heap = &mut self.0[Kind::of(name) as usize];
        if heap.len() == KEEP_KIND {
            if heap.peek().is_some_and(|x| x.0.0 >= size) { return; }
            heap.pop();
        }
        heap.push(std::cmp::Reverse((size, std::cmp::Reverse(name.into()), folder, mtime, shared)));
    }
    fn merge(&mut self, o: Top) {
        for x in o.0.into_iter().flatten() { let (size, name, folder, mtime, shared) = x.0; self.push(&name.0, size, mtime, folder, shared); }
    }
    fn list(self) -> Vec<Big> {
        let mut v: Vec<Big> = self.0.into_iter().flatten().map(|x| { let (size, name, folder, mtime, shared) = x.0; Big { folder, name: name.0, size, mtime, shared } }).collect();
        v.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)).then(a.folder.cmp(&b.folder)));
        v
    }
}

#[derive(Default)]
pub struct Progress { pub files: AtomicU64, pub bytes: AtomicU64, pub stop: AtomicBool }

/// `show` is how paths read: the Data volume's /System/Volumes/Data/Users is plain /Users
#[derive(Clone)]
pub struct Tree { pub nodes: Vec<Node>, pub show: String, pub denied: Option<Vec<Denied>>,
    /// the biggest files of each kind, biggest first. None on a map saved before Hunt kept them
    pub files: Option<Vec<Big>> }

/// A permission failure or a folder skipped to avoid prompting. A prior scan may
/// have measured it before access changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Denied { pub path: String, pub estimate: u64 }

impl Tree {
    pub fn path(&self, mut i: u32) -> String {
        let mut parts = vec![];
        while i != 0 { parts.push(&*self.nodes[i as usize].name); i = self.nodes[i as usize].parent; }
        parts.reverse();
        let mut p = self.show.clone();
        for s in parts { p.push('/'); p.push_str(s); }
        if p.is_empty() { p.push('/'); }
        p
    }
    /// What deleting a folder or a big file frees (files are kept only under their folder)
    pub fn size(&self, path: &str) -> Option<u64> {
        if let Some(i) = self.find(path) { return Some(self.nodes[i as usize].size); }
        let (dir, name) = path.rsplit_once('/')?;
        let n = &self.nodes[self.find(dir)? as usize];
        // a hard link or clone: another name keeps its blocks, so trashing it frees nothing
        if n.linked.iter().any(|(l, _)| &**l == name) { return Some(0); }
        n.big.iter().find(|(l, _)| &**l == name).map(|b| b.1)
            .or_else(|| self.big_file(path).map(|b| if b.shared { 0 } else { b.size }))
    }
    /// A file on the biggest files list, by its path
    pub fn big_file(&self, path: &str) -> Option<&Big> {
        let (dir, name) = path.rsplit_once('/')?;
        let i = self.find(dir)?;
        self.files.as_ref()?.iter().find(|b| b.folder == i && &*b.name == name)
    }
    /// Large files has it: a map saved before Hunt kept them goes by each folder's biggest
    pub fn lists(&self, path: &str) -> bool { self.big_file(path).is_some() || self.files.is_none() && self.size(path).is_some() }
    /// The node at a path, by walking names
    pub fn find(&self, path: &str) -> Option<u32> {
        let rest = path.strip_prefix(&self.show)?;
        if !rest.is_empty() && !rest.starts_with('/') { return None; }
        let mut i = 0u32;
        for part in rest.split('/').filter(|s| !s.is_empty()) {
            i = *self.nodes[i as usize].kids.iter().find(|k| &*self.nodes[**k as usize].name == part)?;
        }
        Some(i)
    }
}

/// A saved scan, so a restart doesn't mean a rescan. Plain little-endian fields, no new dependency.
/// 5 and 6 (with skipped folders) added shared bytes: an older map is scanned again.
/// 7 is 6 with the biggest files after it
const MAGIC: &[u8; 6] = b"DDMAP5";
impl Tree {
    pub fn save(&self, path: &std::path::Path, meta: [i64; 3]) -> std::io::Result<()> {
        use std::io::Write;
        let tmp = path.with_extension("tmp");
        let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let s = |w: &mut std::io::BufWriter<std::fs::File>, t: &str| -> std::io::Result<()> { w.write_all(&(t.len() as u32).to_le_bytes())?; w.write_all(t.as_bytes()) };
        let files = self.files.as_ref().filter(|_| self.denied.is_some());
        w.write_all(if files.is_some() { b"DDMAP7" } else if self.denied.is_some() { b"DDMAP6" } else { MAGIC })?;
        for m in meta { w.write_all(&m.to_le_bytes())?; }
        s(&mut w, &self.show)?;
        w.write_all(&(self.nodes.len() as u32).to_le_bytes())?;
        for n in &self.nodes {
            #[cfg(any(windows, target_os = "linux"))]
            let notes = (n.notes as u64) << 2;
            #[cfg(not(any(windows, target_os = "linux")))]
            let notes = 0;
            s(&mut w, &n.name)?;
            for v in [n.parent as u64, n.size, n.files, n.markers as u64, n.mtime as u64, n.newest as u64, n.closed as u64 | (n.folded as u64) << 1 | notes, n.shared, n.pooled] { w.write_all(&v.to_le_bytes())?; }
            w.write_all(&(n.kids.len() as u32).to_le_bytes())?;
            for k in &n.kids { w.write_all(&k.to_le_bytes())?; }
            for list in [&n.big, &n.linked] {
                w.write_all(&(list.len() as u32).to_le_bytes())?;
                for (name, size) in list { s(&mut w, name)?; w.write_all(&size.to_le_bytes())?; }
            }
        }
        if let Some(paths) = &self.denied {
            w.write_all(&(paths.len() as u32).to_le_bytes())?;
            for d in paths { s(&mut w, &d.path)?; w.write_all(&d.estimate.to_le_bytes())?; }
        }
        if let Some(files) = files {
            w.write_all(&(files.len() as u32).to_le_bytes())?;
            for b in files { s(&mut w, &b.name)?; for v in [b.folder as u64, b.size, b.mtime as u64, b.shared as u64] { w.write_all(&v.to_le_bytes())?; } }
        }
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(tmp, path)
    }

    /// None for a missing, older or damaged file: the page just offers a scan
    pub fn load(path: &std::path::Path) -> Option<(Tree, [i64; 3])> {
        let f = std::fs::File::open(path).ok()?;
        let file_len = f.metadata().ok()?.len() as usize;
        let mut r = Rd { f, left: file_len, b: Vec::new(), at: 0 };
        let (has_denied, has_files) = match r.take(6)? { b"DDMAP7" => (true, true), b"DDMAP6" => (true, false), b"DDMAP5" => (false, false), _ => return None };
        let meta = [r.u64()? as i64, r.u64()? as i64, r.u64()? as i64];
        let show = r.str()?;
        let len = r.u32()? as usize;
        let mut nodes = Vec::with_capacity(len.min(file_len / 60));
        for _ in 0..len {
            let name = r.str()?.into();
            let v: Vec<u64> = (0..9).map(|_| r.u64()).collect::<Option<_>>()?;
            let kids = (0..r.u32()?).map(|_| r.u32()).collect::<Option<Vec<u32>>>()?;
            let mut list = || (0..r.u32()?).map(|_| Some((r.str()?.into(), r.u64()?))).collect::<Option<Vec<_>>>();
            let (big, linked) = (list()?, list()?);
            nodes.push(Node { name, parent: v[0] as u32, size: v[1], files: v[2], markers: v[3] as u16, mtime: v[4] as i64, newest: v[5] as i64, closed: v[6] & 1 != 0, folded: v[6] & 2 != 0, shared: v[7], pooled: v[8], kids, big, linked, #[cfg(any(windows, target_os = "linux"))] notes: (v[6] >> 2) as u8 });
        }
        // a walk adds every folder after its parent, so parents point back and kids forward:
        // a damaged file can't send find() off the end or path() round a loop
        let n = nodes.len() as u32;
        if n == 0 || nodes[0].parent != 0 { return None; }
        let bad = nodes.iter().enumerate().any(|(i, x)| (i > 0 && x.parent as usize >= i) || x.kids.iter().any(|k| *k >= n || *k == 0 || nodes[*k as usize].parent as usize != i));
        if bad { return None; }
        let denied = if has_denied { Some((0..r.u32()?).map(|_| Some(Denied { path: r.str()?, estimate: r.u64()? })).collect::<Option<Vec<_>>>()?) } else { None };
        let files = if has_files {
            let v = (0..r.u32()?).map(|_| Some(Big { name: r.str()?.into(), folder: r.u64()? as u32, size: r.u64()?, mtime: r.u64()? as i64, shared: r.u64()? != 0 })).collect::<Option<Vec<_>>>()?;
            if v.iter().any(|b| b.folder >= n) { return None; }
            Some(v)
        } else { None };
        Some((Tree { nodes, show, denied, files }, meta))
    }
}

/// The file a megabyte at a time, so it never sits in memory whole next to the tree it becomes.
/// `left` is what's still on disk: a damaged length can't make it read or allocate past that.
struct Rd { f: std::fs::File, left: usize, b: Vec<u8>, at: usize }
impl Rd {
    #[inline]
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.b.len() - self.at < n { self.more(n)?; }
        let s = &self.b[self.at..self.at + n];
        self.at += n;
        Some(s)
    }
    #[cold]
    fn more(&mut self, n: usize) -> Option<()> {
        use std::io::Read;
        self.b.drain(..self.at);
        self.at = 0;
        let want = (n - self.b.len()).max(1 << 20).min(self.left);
        self.b.reserve_exact(want);
        self.left -= (&mut self.f).take(want as u64).read_to_end(&mut self.b).ok()?;
        (self.b.len() >= n).then_some(())
    }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn str(&mut self) -> Option<String> { let n = self.u32()? as usize; String::from_utf8(self.take(n)?.to_vec()).ok() }
}

struct Shared {
    nodes: Mutex<Vec<Node>>,
    queue: Mutex<(Vec<(u32, String, bool)>, usize)>, // folders to read (into node, path, folded), workers busy
    wake: Condvar,
    shared: Mutex<Names>,
    denied: Mutex<Vec<Denied>>,
    top: Mutex<Top>,
    #[cfg(windows)]
    met: Mutex<os::Met>,
    #[cfg(target_os = "linux")]
    disk: os::Disk,
}

/// Walk `root`, staying on its volume and leaving out `skip` (absolute paths)
pub fn walk(root: &str, skip: &[String], prog: &Progress) -> Tree {
    // reading is bound by the SSD: past ~12 threads they only wait on each other in the kernel
    walk_with(root, skip, &[], prog, threads(), false)
}

/// `walk`, with folders in `open` (absolute paths) itemized though their name would fold them,
/// each folder inside them folded instead
pub fn walk_open(root: &str, skip: &[String], open: &[String], prog: &Progress) -> Tree { walk_with(root, skip, open, prog, threads(), false) }

/// A walk of part of the disk on at most `n` threads: a clone's partners may be outside it,
/// so none counts as freed here
pub fn walk_partial(root: &str, prog: &Progress, n: usize) -> Tree { walk_with(root, &[], &[], prog, n.min(threads()), true) }

fn threads() -> usize { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(12) }

fn walk_with(root: &str, skip: &[String], open: &[String], prog: &Progress, n: usize, partial: bool) -> Tree {
    #[cfg(windows)]
    let dev = 0; // on Windows a folder of another disk is a reparse point, which read_dir never enters
    #[cfg(target_os = "linux")]
    let dev = 0; // there a disk can have several: see os::Disk
    #[cfg(target_os = "macos")]
    let dev = std::fs::metadata(root).map(|m| std::os::unix::fs::MetadataExt::dev(&m) as i32).unwrap_or(0);
    let sh = Shared {
        nodes: Mutex::new(vec![Node::default()]),
        queue: Mutex::new((vec![(0, root.to_string(), false)], 0)),
        wake: Condvar::new(),
        shared: Mutex::default(),
        denied: Mutex::default(),
        top: Mutex::default(),
        #[cfg(windows)]
        met: Mutex::default(),
        #[cfg(target_os = "linux")]
        disk: os::Disk::of(root),
    };
    let skip: HashSet<&str> = skip.iter().map(|s| s.as_str()).collect();
    let open: HashSet<&str> = open.iter().map(|s| s.as_str()).collect();
    std::thread::scope(|s| {
        for _ in 0..n { s.spawn(|| worker(&sh, dev, &skip, &open, prog)); }
    });
    let mut nodes = sh.nodes.into_inner().unwrap();
    let mut top = sh.top.into_inner().unwrap();
    #[cfg(windows)]
    os::find_links(root, &mut nodes, &mut sh.shared.lock().unwrap(), sh.met.into_inner().unwrap(), &mut top);
    place_shared(&mut nodes, sh.shared.into_inner().unwrap(), partial, &mut top);
    // children are always added after their parent, so one backwards pass totals every folder
    for i in (1..nodes.len()).rev() {
        let (size, files, p) = (nodes[i].size, nodes[i].files, nodes[i].parent as usize);
        let newest = nodes[i].newest.max(nodes[i].mtime);
        nodes[i].newest = newest;
        nodes[p].size += size;
        nodes[p].files += files;
        nodes[p].newest = nodes[p].newest.max(newest);
        #[cfg(any(windows, target_os = "linux"))]
        { nodes[p].notes |= nodes[i].notes | if nodes[i].closed { AWAY } else { 0 } | if has_git(nodes[i].markers) { CHECKOUT } else { 0 }; }
    }
    Tree { nodes, show: root.trim_end_matches('/').to_string(), denied: Some(sh.denied.into_inner().unwrap()), files: Some(top.list()) }
}

fn worker(sh: &Shared, dev: i32, skip: &HashSet<&str>, itemize: &HashSet<&str>, prog: &Progress) {
    let mut buf = vec![0u8; 256 << 10];
    let mut top = Top::default(); // each thread its own, put together at the end
    loop {
        let (id, path, folded) = {
            let mut q = sh.queue.lock().unwrap();
            loop {
                if prog.stop.load(Ordering::Relaxed) { q.0.clear(); }
                if let Some(t) = q.0.pop() { q.1 += 1; break t; }
                if q.1 == 0 { sh.wake.notify_all(); drop(q); sh.top.lock().unwrap().merge(top); return; }
                q = sh.wake.wait(q).unwrap();
            }
        };
        struct Done<'a>(&'a Shared);
        impl Drop for Done<'_> {
            fn drop(&mut self) { let mut q = self.0.queue.lock().unwrap_or_else(|e| e.into_inner()); q.1 -= 1; self.0.wake.notify_all(); }
        }
        let done = Done(sh);
        let mut r = read_dir(&path, dev, &mut buf, sh, prog, (!folded).then_some((&mut top, id)));
        #[cfg(windows)]
        if let Some(d) = &mut r { sh.met.lock().unwrap().add(id, std::mem::take(&mut d.met)); }
        if let Some(d) = &mut r { add_shared(sh, id, std::mem::take(&mut d.shared), prog); }
        let mut nodes = sh.nodes.lock().unwrap();
        let mut more = vec![];
        match r {
            None => nodes[id as usize].closed = true,
            Some(d) => {
                let me = &mut nodes[id as usize];
                // a file saved in place leaves its folder's own time as it was
                #[cfg(any(windows, target_os = "linux"))]
                { (me.newest, me.notes) = (me.newest.max(d.newest), me.notes | if d.away { AWAY } else { 0 } | if folded && has_git(d.markers) { CHECKOUT } else { 0 }); }
                me.size += d.size;
                me.files += d.files;
                if folded {
                    more.extend(d.dirs.into_iter().filter(|x| x.2).map(|(name, ..)| (id, format!("{path}/{name}"), true)));
                } else {
                    (me.big, me.markers) = (d.big, d.markers);
                    for (name, mtime, open) in d.dirs {
                        let child = nodes.len() as u32;
                        let full = format!("{}/{}", path.trim_end_matches('/'), name);
                        let skipped = open && skip.contains(full.as_str());
                        if skipped { sh.denied.lock().unwrap().push(Denied { path: full.clone(), estimate: 0 }); }
                        let closed = !open || skipped;
                        let fold = if itemize.contains(path.trim_end_matches('/')) { true } else { fold(&name) && !itemize.contains(full.as_str()) };
                        nodes.push(Node { name: name.into(), parent: id, mtime, closed, folded: fold, ..Default::default() });
                        nodes[id as usize].kids.push(child);
                        if !closed { more.push((child, full, fold)); }
                    }
                }
            }
        }
        drop(nodes);
        sh.queue.lock().unwrap().0.extend(more);
        drop(done);
    }
}

/// A folder's hard links and clones, noted for place_shared. Progress counts each file once, at
/// the first name met; a hard link that's also a clone counts its blocks once with the clone.
fn add_shared(sh: &Shared, id: u32, shared: Vec<Pending>, prog: &Progress) {
    if shared.is_empty() { return; }
    let mut s = sh.shared.lock().unwrap();
    let s = &mut *s;
    for Pending { link, clone, nlink, big, alloc, mtime } in shared {
        let (map, key) = match link { Some(k) => (&mut s.links, k), None => (&mut s.clones, clone) };
        let next = s.info.len() as u32;
        let file = *map.entry(key).or_insert(next);
        if file != next {
            // names seen, and a folder noted once however many of its names it has in a row
            let x = &mut s.info[file as usize];
            x.seen += 1;
            if x.last != id { x.last = id; s.note(file, id); }
        } else {
            s.info.push(Info { alloc, nlink: if link.is_some() { nlink } else { 0 }, seen: 1, last: id });
            s.note(file, id);
            prog.files.fetch_add(link.is_some() as u64, Ordering::Relaxed);
            let counted = match link {
                Some(_) if clone != 0 => { s.link_clones.push((file, clone)); s.clones.contains_key(&clone) || !s.link_clone_ids.insert(clone) }
                Some(_) => false,
                None => s.link_clone_ids.contains(&clone),
            };
            if !counted { prog.bytes.fetch_add(alloc, Ordering::Relaxed); }
        }
        if let Some(name) = big { s.big.push(BigName { file, folder: id, name, mtime }); }
    }
}

/// One name met in a folder, before place_shared knows where it counts
#[cfg_attr(windows, allow(dead_code))] // there windows/walk.rs finds hard links once the walk ends
struct Pending {
    /// its hard link's inode (a walk stays on one volume, so inodes don't repeat)
    link: Option<u64>,
    /// its clone id when it shares all its blocks, else 0
    clone: u64,
    nlink: u32,
    /// its name, when it's big enough to list
    big: Option<Box<str>>,
    alloc: u64,
    mtime: i64,
}

/// A hard link or clone: size on disk, link count (0 for a clone), names seen, the folder of the last one
struct Info { alloc: u64, nlink: u32, seen: u32, last: u32 }

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct BigName { file: u32, folder: u32, name: Box<str>, mtime: i64 }

/// Every hard link and clone the walk met, by a dense index into `info`
#[derive(Default)]
struct Names {
    links: HashMap<u64, u32>,
    clones: HashMap<u64, u32>,
    info: Vec<Info>,
    /// (file, folder) for the folders its names are in (a folder may repeat), in fixed-size
    /// chunks: a disk can have millions, and one growing Vec would briefly hold them twice
    names: Vec<Vec<(u32, u32)>>,
    /// a hard link whose blocks are also a clone's, and those clone ids (for progress)
    link_clones: Vec<(u32, u64)>,
    link_clone_ids: HashSet<u64>,
    big: Vec<BigName>,
}

impl Names {
    fn note(&mut self, i: u32, folder: u32) {
        const CHUNK: usize = 1 << 16;
        if self.names.last().is_none_or(|c| c.len() == CHUNK) { self.names.push(Vec::with_capacity(CHUNK)); }
        self.names.last_mut().unwrap().push((i, folder));
    }
}

/// A hard link counts once, and a clone's shared blocks once, in the deepest folder holding
/// every name: that folder's size is what deleting it frees, whatever order threads met them.
/// A hard link with names the walk never saw (outside it, or in a folder it couldn't read)
/// frees nothing from any folder here, so it counts at the top. A clone can't tell how many
/// partners it has, so one outside the walk isn't known: it counts where its seen names are.
/// Each folder below that also notes the bytes as `shared`, so it still shows what it holds.
fn place_shared(nodes: &mut [Node], mut s: Names, partial: bool, top_files: &mut Top) {
    if s.info.is_empty() { return; }
    let mut depth = vec![0u32; nodes.len()];
    for i in 1..nodes.len() { depth[i] = depth[nodes[i].parent as usize] + 1; }
    let common = |nodes: &[Node], mut a: u32, mut b: u32| {
        while depth[a as usize] > depth[b as usize] { a = nodes[a as usize].parent; }
        while depth[b as usize] > depth[a as usize] { b = nodes[b as usize].parent; }
        while a != b { (a, b) = (nodes[a as usize].parent, nodes[b as usize].parent); }
        a
    };
    // each file: where its names meet, and whether every hard link was seen
    let mut at = vec![u32::MAX; s.info.len()];
    for &(i, f) in s.names.iter().flatten() {
        let i = i as usize;
        at[i] = if at[i] == u32::MAX { f } else { common(nodes, at[i], f) };
    }
    for (i, a) in at.iter_mut().enumerate() {
        let Info { nlink, seen, .. } = s.info[i];
        if seen < nlink || partial && nlink == 0 { *a = 0; }
        // a hard link is one file wherever its names are
        if nlink > 0 { nodes[*a as usize].files += 1; }
    }
    // a hard link that's also a clone shares its blocks with the clone's other copies
    let mut group: Vec<u32> = (0..s.info.len() as u32).collect();
    for &(i, clone) in &s.link_clones {
        let g = *s.clones.entry(clone).or_insert(i);
        group[i as usize] = g;
        at[g as usize] = common(nodes, at[g as usize], at[i as usize]);
    }
    drop((s.links, s.clones));
    for (g, a) in at.iter().enumerate() { if group[g] == g as u32 { nodes[*a as usize].size += s.info[g].alloc; } }
    // folders between a name and where it counts hold the bytes without freeing them
    // each group's folders side by side (a counting sort: 4 bytes a name, then the chunks go)
    let mut start = vec![0u32; s.info.len() + 1];
    for &(i, _) in s.names.iter().flatten() { start[group[i as usize] as usize + 1] += 1; }
    for g in 0..s.info.len() { start[g + 1] += start[g]; }
    let mut fill = start.clone();
    let mut folders = vec![0u32; *start.last().unwrap() as usize];
    for &(i, f) in s.names.iter().flatten() {
        let g = group[i as usize] as usize;
        folders[fill[g] as usize] = f;
        fill[g] += 1;
    }
    drop((s.names, fill));
    // a hard link with names the walk didn't see: held at the top, freed by nothing walked
    let mut outside = vec![false; s.info.len()];
    for (i, x) in s.info.iter().enumerate() { if x.seen < x.nlink || partial && x.nlink == 0 { outside[group[i] as usize] = true; } }
    let mut stamp = vec![u32::MAX; nodes.len()];
    for g in 0..s.info.len() {
        let (top, alloc) = (at[g], s.info[g].alloc);
        let mine = &folders[start[g] as usize..start[g + 1] as usize];
        if mine.is_empty() { continue; } // a hard link counted with its clone's group
        // counted here, but not as a file of this folder: a slice of its own on the map
        if mine.iter().all(|f| *f != top) { nodes[top as usize].pooled += alloc; }
        if outside[g] { nodes[0].shared += alloc; }
        for &f in mine {
            let mut x = f;
            while x != top && stamp[x as usize] != g as u32 {
                nodes[x as usize].shared += alloc;
                stamp[x as usize] = g as u32;
                x = nodes[x as usize].parent;
            }
        }
    }
    // big ones by name: all in `linked` (the duplicate finder's sign that trashing one may free
    // nothing), and also in `big` where they count; one name per file and folder
    let mut big: Vec<BigName> = s.big.into_iter().map(|b| BigName { file: group[b.file as usize], ..b }).collect();
    big.sort_unstable();
    big.dedup_by(|a, b| (a.file, a.folder) == (b.file, b.folder));
    let mut grew = HashSet::new();
    let mut listed = u32::MAX;
    for BigName { file, folder, name, mtime } in big {
        let n = &mut nodes[folder as usize];
        if n.folded { continue; }
        let alloc = s.info[file as usize].alloc;
        // one file however many names it has, so the biggest files list has it once
        if listed != file { listed = file; top_files.push(&name, alloc, mtime, folder, true); }
        if at[file as usize] == folder { n.big.push((name.clone(), alloc)); }
        n.linked.push((name, alloc));
        grew.insert(folder);
    }
    for f in grew {
        let n = &mut nodes[f as usize];
        for list in [&mut n.big, &mut n.linked] { list.sort_by(by_size); list.truncate(KEEP_FILES); }
    }
}

/// Folders with thousands of small parts that nobody browses: sized whole, not itemized,
/// which keeps the map to a fraction of the folders on a developer's disk
fn fold(name: &str) -> bool {
    matches!(name, "node_modules" | ".git" | ".venv" | "venv" | "__pycache__" | ".next" | ".nuxt" | ".turbo" | ".gradle" | "Pods" | ".build" | "site-packages")
        || [".app", ".framework", ".xcarchive", ".simruntime", ".photoslibrary", ".bundle", ".plugin"].iter().any(|e| name.ends_with(e))
}

/// Biggest first, then by name, so ties list the same way every run
fn by_size(a: &(Box<str>, u64), b: &(Box<str>, u64)) -> std::cmp::Ordering { b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)) }

#[derive(Default)]
struct Dir {
    size: u64, files: u64, big: Vec<(Box<str>, u64)>, dirs: Vec<(String, i64, bool)>, markers: u16, shared: Vec<Pending>,
    #[cfg(windows)]
    met: Vec<os::File>,
    /// the latest change to a file in it, and whether something in it leads away or is kept online
    #[cfg(any(windows, target_os = "linux"))]
    newest: i64,
    #[cfg(any(windows, target_os = "linux"))]
    away: bool,
}

#[cfg(target_os = "macos")]
/// A file's APFS clone id when it shares all its blocks with another clone: deleting one such
/// copy frees nothing while another is left
pub fn shared_clone(path: &str) -> Option<u64> {
    let c = CString::new(path).ok()?;
    let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
    al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    al.forkattr = EXT;
    let mut buf = [0u8; 4 + 16];
    let r = unsafe { libc::getattrlist(c.as_ptr(), &mut al as *mut _ as *mut _, buf.as_mut_ptr() as *mut _, buf.len(), libc::FSOPT_ATTR_CMN_EXTENDED | libc::FSOPT_NOFOLLOW) };
    if r != 0 { return None; }
    let (clone, flags) = (u64::from_ne_bytes(buf[4..12].try_into().ok()?), u64::from_ne_bytes(buf[12..20].try_into().ok()?));
    (flags & EF_SHARES_ALL_BLOCKS != 0 && clone != 0).then_some(clone)
}

// what getattrlistbulk returns per entry, in this order (FSOPT_PACK_INVAL_ATTRS keeps it fixed)
#[cfg(target_os = "macos")]
const CMN: u32 = libc::ATTR_CMN_RETURNED_ATTRS | libc::ATTR_CMN_NAME | libc::ATTR_CMN_DEVID | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_MODTIME | libc::ATTR_CMN_FLAGS | libc::ATTR_CMN_FILEID;
#[cfg(target_os = "macos")]
const DIR_A: u32 = libc::ATTR_DIR_MOUNTSTATUS;
#[cfg(target_os = "macos")]
const FILE: u32 = libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE;
#[cfg(target_os = "macos")]
/// APFS copies made with clonefile share their blocks: counting each would add the same space twice
const EXT: u32 = libc::ATTR_CMNEXT_CLONEID | libc::ATTR_CMNEXT_EXT_FLAGS;
#[cfg(target_os = "macos")]
const EF_SHARES_ALL_BLOCKS: u64 = 0x40;
#[cfg(target_os = "macos")]
const VREG: u32 = 1;
#[cfg(target_os = "macos")]
const VDIR: u32 = 2;
#[cfg(target_os = "macos")]
/// an iCloud or File Provider folder whose contents aren't on this Mac: reading it would download them
const SF_DATALESS: u32 = 0x40000000;

#[cfg(target_os = "macos")]
fn read_dir(path: &str, dev: i32, buf: &mut [u8], sh: &Shared, prog: &Progress, mut top: Option<(&mut Top, u32)>) -> Option<Dir> {
    let c = CString::new(path).ok()?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    let record_denial = || {
        if matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EPERM | libc::EACCES)) {
            sh.denied.lock().unwrap().push(Denied { path: path.to_owned(), estimate: 0 });
        }
    };
    if fd < 0 { record_denial(); return None; }
    // a volume mounted here (a disk image, a VM's share, a network drive) isn't this disk
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_dev != dev { unsafe { libc::close(fd) }; return None; }
    let mut al: libc::attrlist = unsafe { std::mem::zeroed() };
    al.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    al.commonattr = CMN;
    al.dirattr = DIR_A;
    al.fileattr = FILE;
    al.forkattr = EXT;
    let mut d = Dir::default();
    loop {
        let n = unsafe {
            libc::getattrlistbulk(fd, &mut al as *mut _ as *mut _, buf.as_mut_ptr() as *mut _, buf.len(), libc::FSOPT_ATTR_CMN_EXTENDED as u64)
        };
        if n < 0 { record_denial(); break; }
        if n == 0 { break; }
        let mut at = 0usize;
        for _ in 0..n {
            let Some(len) = buf.get(at..at + 4).map(|b| u32::from_ne_bytes(b.try_into().unwrap()) as usize) else { break };
            let Some(e) = buf.get(at..at + len) else { break };
            parse(e, dev, &mut d, &mut top);
            at += len.max(4);
        }
    }
    unsafe { libc::close(fd) };
    prog.files.fetch_add(d.files, Ordering::Relaxed);
    prog.bytes.fetch_add(d.size, Ordering::Relaxed);
    d.big.sort_by(by_size);
    d.big.truncate(KEEP_FILES);
    Some(d)
}

#[cfg(target_os = "macos")]
/// Reads one entry in order, taking only what the kernel says it returned
struct Cur<'a> { e: &'a [u8], at: usize }
#[cfg(target_os = "macos")]
impl Cur<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> { let v = self.e.get(self.at..self.at + N)?.try_into().ok()?; self.at += N; Some(v) }
    fn u32(&mut self) -> Option<u32> { self.take::<4>().map(u32::from_ne_bytes) }
    fn u64(&mut self) -> Option<u64> { self.take::<8>().map(u64::from_ne_bytes) }
}

#[cfg(target_os = "macos")]
fn parse(e: &[u8], dev: i32, d: &mut Dir, top: &mut Option<(&mut Top, u32)>) -> Option<()> {
    let mut c = Cur { e, at: 4 };
    // what came back: common, volume, directory, file, extended
    let (cm, _vol, dir, file, ext) = (c.u32()?, c.u32()?, c.u32()?, c.u32()?, c.u32()?);
    let has = |set: u32, bit: u32| set & bit != 0;
    let name_at = c.at;
    let raw: &[u8] = if has(cm, libc::ATTR_CMN_NAME) {
        let off = c.u32()? as i32 as i64;
        let len = c.u32()? as usize;
        let from = (name_at as i64 + off) as usize;
        let r = e.get(from..from + len)?;
        CStr::from_bytes_until_nul(r).map(|s| s.to_bytes()).unwrap_or_default()
    } else { return None };
    let edev = if has(cm, libc::ATTR_CMN_DEVID) { c.u32()? as i32 } else { dev };
    let kind = if has(cm, libc::ATTR_CMN_OBJTYPE) { c.u32()? } else { 0 };
    let mtime = if has(cm, libc::ATTR_CMN_MODTIME) { let t = c.u64()? as i64; c.u64()?; t } else { 0 };
    let flags = if has(cm, libc::ATTR_CMN_FLAGS) { c.u32()? } else { 0 };
    let ino = if has(cm, libc::ATTR_CMN_FILEID) { c.u64()? } else { 0 };
    let mounted = has(dir, libc::ATTR_DIR_MOUNTSTATUS) && c.u32()? & libc::DIR_MNTSTATUS_MNTPOINT != 0;
    let links = if has(file, libc::ATTR_FILE_LINKCOUNT) { c.u32()? } else { 1 };
    let alloc = if has(file, libc::ATTR_FILE_ALLOCSIZE) { c.u64()? } else { 0 };
    let clone = if has(ext, libc::ATTR_CMNEXT_CLONEID) { c.u64()? } else { 0 };
    let xflags = if has(ext, libc::ATTR_CMNEXT_EXT_FLAGS) { c.u64()? } else { 0 };
    if let Some(i) = MARKERS.iter().position(|m| m.as_bytes() == raw) { d.markers |= 1 << i; }
    let name = || String::from_utf8_lossy(raw).into_owned();
    match kind {
        VDIR => d.dirs.push((name(), mtime, !mounted && edev == dev && flags & SF_DATALESS == 0)),
        VREG => {
            let clone = if xflags & EF_SHARES_ALL_BLOCKS != 0 { clone } else { 0 };
            // where shared blocks count is settled after the walk: see add_shared and place_shared
            if links > 1 || clone != 0 {
                let big = (alloc >= BIG).then(|| name().into());
                let link = (links > 1).then_some(ino);
                if link.is_none() { d.files += 1; }
                d.shared.push(Pending { link, clone, nlink: links, big, alloc, mtime });
                return Some(());
            }
            d.files += 1;
            d.size += alloc;
            if alloc >= BIG {
                let name = name();
                if let Some((top, folder)) = top { top.push(&name, alloc, mtime, *folder, false); }
                d.big.push((name.into(), alloc));
            }
        }
        _ => d.size += alloc,
    }
    Some(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn sizes_add_up_and_hard_links_count_once() {
        let t = std::env::temp_dir().join(format!("hunt-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(t.join("app/node_modules/x")).unwrap();
        fs::create_dir_all(t.join("skipme")).unwrap();
        fs::write(t.join("app/package.json"), "{}").unwrap();
        fs::write(t.join("app/node_modules/x/big.bin"), vec![1u8; 3 << 20]).unwrap();
        fs::hard_link(t.join("app/node_modules/x/big.bin"), t.join("app/link.bin")).unwrap();
        fs::write(t.join("skipme/f"), vec![1u8; 1 << 20]).unwrap();
        let root = t.to_string_lossy().into_owned();
        let p = Progress::default();
        // A denial inside a folded folder still needs its own path, not the fold's path.
        use std::os::unix::fs::PermissionsExt;
        let private = t.join("app/node_modules/private");
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0)).unwrap();
        let denied = fs::read_dir(&private).is_err();
        let tree = walk(&root, &[format!("{root}/skipme")], &p);
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
        let app = tree.find(&format!("{root}/app")).unwrap();
        let nm = tree.find(&format!("{root}/app/node_modules")).unwrap();
        assert!(tree.find(&format!("{root}/app/node_modules/x")).is_none(), "node_modules is one item");
        let n = |i: u32| &tree.nodes[i as usize];
        // the 3 MB file is counted once even though two names point at it
        assert!(n(0).size >= 3 << 20 && n(0).size < (4 << 20) + 64 * 1024, "{}", n(0).size);
        assert_eq!(n(app).size, n(0).size - n(tree.find(&format!("{root}/skipme")).unwrap()).size);
        assert!(n(tree.find(&format!("{root}/skipme")).unwrap()).closed);
        assert_eq!(n(app).markers & 1, 1, "package.json marks a project");
        assert_eq!(n(nm).parent, app);
        assert!(n(nm).folded && n(nm).size + n(app).big.iter().map(|b| b.1).sum::<u64>() >= 3 << 20);
        assert_eq!(tree.path(nm), format!("{root}/app/node_modules"));
        assert_eq!(tree.size(&format!("{root}/app/node_modules")), Some(n(nm).size));
        assert!(tree.size(&format!("{root}/app/package.json")).is_none(), "small files aren't kept");
        assert_eq!(p.files.load(Ordering::Relaxed), 2);

        // a saved scan comes back the same, and a damaged one doesn't come back at all
        let f = t.join("map.bin");
        tree.save(&f, [7, 8, 9]).unwrap();
        let (back, meta) = Tree::load(&f).unwrap();
        assert_eq!(meta, [7, 8, 9]);
        let paths: HashSet<_> = back.denied.as_ref().unwrap().iter().map(|d| d.path.as_str()).collect();
        assert!(paths.contains(format!("{root}/skipme").as_str()));
        assert_eq!(paths.contains(private.to_str().unwrap()), denied);
        assert_eq!(back.denied, tree.denied);
        let mut legacy = tree.clone();
        legacy.denied = None;
        let old_file = t.join("legacy.bin");
        legacy.save(&old_file, meta).unwrap();
        assert!(Tree::load(&old_file).unwrap().0.denied.is_none());
        assert_eq!((back.show.as_str(), back.nodes.len()), (tree.show.as_str(), tree.nodes.len()));
        for (a, b) in tree.nodes.iter().zip(&back.nodes) {
            assert_eq!((&a.name, a.parent, a.size, a.files, &a.kids, &a.big, a.markers, a.mtime, a.newest, a.closed, a.folded, (a.shared, &a.linked)),
                       (&b.name, b.parent, b.size, b.files, &b.kids, &b.big, b.markers, b.mtime, b.newest, b.closed, b.folded, (b.shared, &b.linked)));
        }
        assert_eq!(back.find(&format!("{root}/app/node_modules")), Some(nm));
        let bytes = fs::read(&f).unwrap();
        for end in [0, MAGIC.len() - 1, 15, 32, bytes.len() / 2, bytes.len() - 1] {
            fs::write(&f, &bytes[..end]).unwrap();
            assert!(Tree::load(&f).is_none(), "cut short at {end}");
        }
        let mut extra = bytes.clone();
        extra.extend_from_slice(b"trailing bytes");
        fs::write(&f, &extra).unwrap();
        assert!(Tree::load(&f).is_some());
        extra[0] ^= 1;
        fs::write(&f, &extra).unwrap();
        assert!(Tree::load(&f).is_none(), "bad magic");
        let mut looped = back.clone();
        let last = looped.nodes.len() - 1;
        looped.nodes[0].kids.push(last as u32 + 1);
        looped.save(&f, [0; 3]).unwrap();
        assert!(Tree::load(&f).is_none(), "a missing child");
        looped.nodes[0].kids.pop();
        looped.nodes[1].parent = last as u32;
        looped.save(&f, [0; 3]).unwrap();
        assert!(Tree::load(&f).is_none(), "a parent loop");
        fs::write(&f, b"junk").unwrap();
        assert!(Tree::load(&f).is_none(), "not a map");
        fs::remove_dir_all(&t).unwrap();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod links {
    use super::*;
    use std::fs;

    /// Per-folder sizes keyed by path, so node order (which differs run to run) doesn't matter
    type Row = (String, u64, u64, Vec<(Box<str>, u64)>, u64, Vec<(Box<str>, u64)>);
    fn sizes(t: &Tree) -> Vec<Row> {
        let mut v: Vec<_> = (0..t.nodes.len() as u32).map(|i| { let n = &t.nodes[i as usize]; (t.path(i), n.size, n.files, n.big.clone(), n.shared, n.linked.clone()) }).collect();
        v.sort();
        v
    }

    struct Gone(std::path::PathBuf);
    impl Drop for Gone { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    #[test]
    fn shared_blocks_count_where_deleting_frees_them() {
        let t = Gone(std::env::temp_dir().join(format!("hunt-links-{}", std::process::id())));
        let _ = fs::remove_dir_all(&t.0);
        let r = t.0.join("root");
        for d in ["a", "b/deep", "c", "z", "m/node_modules/x", "pair", "nest/x/y", "nest/q", "solo"] { fs::create_dir_all(r.join(d)).unwrap(); }
        fs::create_dir_all(t.0.join("out")).unwrap();
        let mb = 1u64 << 20;
        // spread across top-level folders: deleting any one of them frees nothing
        for i in 0..40 {
            let src = r.join(format!("z/f{i}"));
            fs::write(&src, vec![1u8; if i % 5 == 0 { 2 << 20 } else { 8192 }]).unwrap();
            for d in ["a", "b/deep", "c", "m/node_modules/x"] { if (i + d.len()) % 3 != 0 { fs::hard_link(&src, r.join(format!("{d}/f{i}"))).unwrap(); } }
        }
        // two names in one folder: that folder holds it, listed once
        fs::write(r.join("pair/p1"), vec![2u8; 2 << 20]).unwrap();
        fs::hard_link(r.join("pair/p1"), r.join("pair/p2")).unwrap();
        // names in two subfolders: their common parent holds it
        fs::write(r.join("nest/x/y/h"), vec![3u8; 3 << 20]).unwrap();
        fs::hard_link(r.join("nest/x/y/h"), r.join("nest/q/h")).unwrap();
        // a name outside the walk: no folder inside frees it
        fs::write(r.join("solo/s"), vec![4u8; 2 << 20]).unwrap();
        fs::hard_link(r.join("solo/s"), t.0.join("out/s")).unwrap();
        // APFS clones (cp -c) share all their blocks; skipped where cp -c can't clone
        let cloned = (0..10).all(|i| {
            let src = r.join(format!("z/c{i}"));
            fs::write(&src, vec![i as u8 + 1; 2 << 20]).unwrap();
            ["c", "a", "b/deep"].iter().all(|d| std::process::Command::new("cp").arg("-c").arg(&src).arg(r.join(format!("{d}/c{i}"))).status().is_ok_and(|s| s.success()))
        });
        let root = r.to_string_lossy().into_owned();
        let first = walk_with(&root, &[], &[], &Progress::default(), 1, false);
        let want = sizes(&first);
        for n in [1, 2, 8, 12, 1, 12] {
            assert_eq!(sizes(&walk_with(&root, &[], &[], &Progress::default(), n, false)), want, "{n} threads");
        }
        let n = |p: &str| &first.nodes[first.find(&format!("{root}/{p}")).unwrap() as usize];
        let own = |p: &str| { let x = n(p); x.size - x.kids.iter().map(|k| first.nodes[*k as usize].size).sum::<u64>() };
        assert_eq!(n("a").size, 0, "a's names all have others elsewhere");
        assert_eq!(n("m/node_modules").size, 0);
        assert!((2 * mb..2 * mb + 65536).contains(&n("pair").size) && n("pair").big.len() == 1, "{:?}", n("pair").big);
        assert!((3 * mb..3 * mb + 65536).contains(&own("nest")) && n("nest/q").size == 0 && n("nest/x").size == 0);
        assert_eq!(n("solo").size, 0);
        // what a folder holds without freeing it: still known, so Clean keeps listing it
        let in_a: u64 = (0..40u64).filter(|i| (i + 1) % 3 != 0).map(|i| if i % 5 == 0 { 2 << 20 } else { 8192 }).sum();
        assert_eq!(n("a").shared, in_a + if cloned { 10 * (2 << 20) } else { 0 });
        assert_eq!((n("solo").shared, n("nest/q").shared, n("nest").shared), (2 * mb, 3 * mb, 0));
        assert_eq!(first.nodes[0].shared, 2 * mb, "the top holds solo/s, but its other name is outside: nothing walked frees it");
        // counted in a folder, but no file directly in it: a slice of its own on the map
        assert_eq!((n("nest").pooled, n("pair").pooled, n("nest/q").pooled), (3 * mb, 0, 0));
        assert!(first.nodes[0].pooled >= 2 * mb + 8 * (2 << 20), "{}", first.nodes[0].pooled);
        assert_eq!((n("pair").big.len(), n("pair").linked.len()), (1, 1), "listed once, and known to be shared");
        // big names are kept where they sit, for the duplicate finder
        assert!(n("a").linked.iter().any(|b| &*b.0 == "f0") && n("solo").linked.len() == 1 && n("nest/q").linked.len() == 1);
        // every file still counted once in the total
        assert_eq!(first.nodes[0].files, 40 + 3 + if cloned { 40 } else { 0 });
        let all = 8 * 8192 * 4 + 8 * (2 << 20) + (7 << 20) + if cloned { 10 * (2 << 20) } else { 0 };
        assert!((all..all + (1 << 20)).contains(&first.nodes[0].size), "{} vs {all}", first.nodes[0].size);
        if cloned { assert_eq!(n("a").files, 10, "a clone is still a file in its own folder"); }
        // a folder named to fold, itemized when asked, each folder in it folded instead
        fs::create_dir_all(r.join("solo/.gradle/caches/x")).unwrap();
        let g = walk_open(&root, &[], &[format!("{root}/solo/.gradle")], &Progress::default());
        let caches = &g.nodes[g.find(&format!("{root}/solo/.gradle/caches")).unwrap() as usize];
        assert!(caches.folded && caches.kids.is_empty());
        // a partial walk (storage.rs quick_look) can't see a clone's partners elsewhere: none freed
        if cloned {
            let p = walk_partial(&format!("{root}/c"), &Progress::default(), 2);
            assert!(p.nodes[0].shared >= 10 * (2 << 20), "{}", p.nodes[0].shared);
        }
    }
}

#[cfg(test)]
mod bench {
    /// cargo test --release walk_bench -- --ignored --nocapture
    #[test]
    #[ignore]
    fn walk_bench() {
        let h = crate::util::home().to_string_lossy().into_owned();
        let skip: Vec<String> = ["Desktop", "Documents", "Downloads", "Library/Mobile Documents", "Library/CloudStorage", "Library/Containers", "Library/Group Containers"]
            .iter().map(|s| format!("/System/Volumes/Data{h}/{s}")).collect();
        let p = super::Progress::default();
        let t = std::time::Instant::now();
        let root = std::env::var("WALK_ROOT").unwrap_or("/System/Volumes/Data".into());
        let tree = super::walk(&root, &skip, &p);
        let closed = tree.nodes.iter().filter(|n| n.closed).count();
        let show = |i: u32, d: usize| { let mut k = tree.nodes[i as usize].kids.clone(); k.sort_by_key(|k| std::cmp::Reverse(tree.nodes[*k as usize].size)); for k in k.iter().take(6) { println!("{}{} {:.1} GB", "  ".repeat(d), tree.path(*k), tree.nodes[*k as usize].size as f64 / 1e9); } k };
        for a in show(0, 0).iter().take(3) { for b in show(*a, 1).iter().take(3) { show(*b, 2); } }
        println!("{:?}: {} files, {} folders ({} closed), {:.1} GB", t.elapsed(), tree.nodes[0].files, tree.nodes.len(), closed, tree.nodes[0].size as f64 / 1e9);
    }
}
