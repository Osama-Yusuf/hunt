//! What walk.rs needs from Linux: a folder's names and their sizes on disk. It opens folders, never a
//! file, follows no symlink, and leaves other disks, network drives and what isn't a disk at all alone.
use super::{BIG, Denied, Dir, KEEP_FILES, MARKERS, Pending, Progress, Shared, Top, by_size};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

pub struct Mount { pub path: String, pub source: String, pub kind: String,
    /// the Btrfs subvolume, or "", and the folder of the disk that is mounted
    pub part: String, pub folder: String }

/// Spaces and the like are written as \040
fn plain(s: &str) -> String {
    let mut out = vec![];
    let mut b = s.as_bytes();
    while let [c, rest @ ..] = b {
        if let Some(n) = (*c == b'\\').then(|| rest.get(..3)).flatten().and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok()) { out.push(n); b = &rest[3..]; } else { out.push(*c); b = rest; }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// /proc/self/mountinfo, oldest first. One mounted over another hides it, so only the last at a path is kept
pub fn mounts(text: &str) -> Vec<Mount> {
    let mut all: Vec<Mount> = vec![];
    for l in text.lines() {
        let Some((left, right)) = l.split_once(" - ") else { continue };
        let mut l = left.split(' ').skip(3);
        let (Some(folder), Some(path), mut r) = (l.next(), l.next(), right.split(' ')) else { continue };
        let (Some(kind), Some(source)) = (r.next(), r.next()) else { continue };
        let path = plain(path);
        all.retain(|m| m.path != path);
        let part = r.next().and_then(|o| o.split(',').find_map(|o| o.strip_prefix("subvol="))).unwrap_or("");
        all.push(Mount { path, source: plain(source), kind: kind.into(), part: plain(part), folder: plain(folder) });
    }
    all
}

/// A folder is another one, or inside it
pub fn holds(a: &str, b: &str) -> bool { a == "/" || b.strip_prefix(a).is_some_and(|r| r.is_empty() || r.starts_with('/')) }

/// Which mounts belong to the disk being walked. Btrfs gives every subvolume a device number of its own,
/// so / and /home can be one disk with two; each is gone into once.
#[derive(Default)]
pub(super) struct Disk {
    /// the folders something else is mounted on, by the folder they're in. Never even looked at: a network
    /// drive that stopped answering would hold whoever asks
    shut: HashMap<String, HashSet<String>>,
    /// the disk's other device numbers, not met yet
    more: Mutex<HashSet<u64>>,
}
impl Disk {
    pub(super) fn of(root: &str) -> Disk { Self::from(root, mounts(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())) }
    fn from(root: &str, all: Vec<Mount>) -> Disk {
        let root = if root.len() > 1 { root.trim_end_matches('/') } else { root };
        let mine = all.iter().filter(|m| holds(&m.path, root)).max_by_key(|m| m.path.len()).map(|m| m.source.clone());
        let mut seen: HashSet<u64> = std::fs::symlink_metadata(root).map(|m| m.dev()).into_iter().collect();
        let mut d = Disk::default();
        for m in all.iter().filter(|m| m.path != root && holds(root, &m.path)) {
            // the same disk under another number, and not a second look at a folder that's already in it
            if m.kind == "btrfs" && Some(&m.source) == mine.as_ref() {
                if let Some(dev) = std::fs::symlink_metadata(&m.path).ok().map(|x| x.dev()).filter(|x| seen.insert(*x)) { d.more.lock().unwrap().insert(dev); continue; }
            }
            if let Some((dir, name)) = m.path.rsplit_once('/') { d.shut.entry(if dir.is_empty() { "/".into() } else { dir.into() }).or_default().insert(name.into()); }
        }
        d
    }
}

pub(super) fn read_dir(path: &str, _: i32, _: &mut [u8], sh: &Shared, prog: &Progress, mut top: Option<(&mut Top, u32)>) -> Option<Dir> {
    struct Open(*mut libc::DIR);
    impl Drop for Open { fn drop(&mut self) { unsafe { libc::closedir(self.0); } } }
    let denied = || if matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EPERM | libc::EACCES)) { sh.denied.lock().unwrap().push(Denied { path: path.to_owned(), estimate: 0 }); };
    let c = CString::new(path).ok()?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 { denied(); return None; }
    let mut me: libc::stat = unsafe { std::mem::zeroed() };
    let list = unsafe { libc::fdopendir(fd) };
    if list.is_null() { unsafe { libc::close(fd) }; return None; }
    let list = Open(list);
    if unsafe { libc::fstat(fd, &mut me) } != 0 { return None; }
    let shut = sh.disk.shut.get(if path.len() > 1 { path.trim_end_matches('/') } else { path });
    let mut d = Dir::default();
    loop {
        unsafe { *libc::__errno_location() = 0 };
        let e = unsafe { libc::readdir(list.0) };
        if e.is_null() { if std::io::Error::last_os_error().raw_os_error() != Some(0) { denied(); } break; }
        let raw = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) };
        if matches!(raw.to_bytes(), b"." | b"..") { continue; }
        let name = raw.to_string_lossy();
        if shut.is_some_and(|s| s.contains(&*name)) { d.dirs.push((name.into_owned(), 0, false)); continue; }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(fd, raw.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW | libc::AT_NO_AUTOMOUNT) } != 0 { continue; } // gone since
        if let Some(i) = MARKERS.iter().position(|m| *m == name) { d.markers |= 1 << i; }
        entry(&name, raw.to_str().is_ok(), &st, me.st_dev, sh, &mut d, &mut top);
    }
    prog.files.fetch_add(d.files, Ordering::Relaxed);
    prog.bytes.fetch_add(d.size, Ordering::Relaxed);
    d.big.sort_by(by_size);
    d.big.truncate(KEEP_FILES);
    Some(d)
}

fn entry(name: &str, utf8: bool, st: &libc::stat, dev: u64, sh: &Shared, d: &mut Dir, top: &mut Option<(&mut Top, u32)>) {
    let (alloc, mtime) = (st.st_blocks as u64 * 512, st.st_mtime);
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR { d.newest = d.newest.max(mtime); }
    match st.st_mode & libc::S_IFMT {
        // a name that isn't UTF-8 can't be asked for again as it was
        libc::S_IFDIR => d.dirs.push((name.into(), mtime, utf8 && (st.st_dev == dev || sh.disk.more.lock().unwrap().remove(&st.st_dev)))),
        // a file mounted over this one has another disk's size
        _ if st.st_dev != dev => d.away = true,
        libc::S_IFREG if st.st_nlink > 1 => {
            // subvolumes number their files each from the start
            let link = Some(st.st_ino ^ dev.rotate_left(40));
            d.shared.push(Pending { link, clone: 0, nlink: st.st_nlink as u32, big: (alloc >= BIG).then(|| name.into()), alloc, mtime });
        }
        libc::S_IFREG => {
            d.files += 1;
            d.size += alloc;
            if alloc >= BIG {
                if let Some((top, folder)) = top { top.push(name, alloc, mtime, *folder, false); }
                d.big.push((name.into(), alloc));
            }
        }
        _ => d.size += alloc,
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{Disk, mounts};
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[test]
    fn sizes_add_up_links_count_once_and_nothing_is_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let (t, out) = (base.join("root"), base.join("outside"));
        for d in ["app/node_modules/x", "skipme", "shut", "sparse"] { fs::create_dir_all(t.join(d)).unwrap(); }
        fs::create_dir(&out).unwrap();
        fs::write(out.join("far.bin"), vec![1u8; 9 << 20]).unwrap();
        fs::write(t.join("app/package.json"), "{}").unwrap();
        fs::write(t.join("app/only.mov"), vec![1u8; 2 << 20]).unwrap();
        fs::write(t.join("app/node_modules/x/big.bin"), vec![1u8; 3 << 20]).unwrap();
        fs::hard_link(t.join("app/node_modules/x/big.bin"), t.join("app/link.bin")).unwrap();
        fs::write(t.join("skipme/f"), vec![1u8; 1 << 20]).unwrap();
        fs::File::create(t.join("sparse/hole")).unwrap().set_len(1 << 30).unwrap();
        symlink(&out, t.join("linked")).unwrap();
        symlink(out.join("far.bin"), t.join("file.bin")).unwrap();
        fs::set_permissions(t.join("shut"), fs::Permissions::from_mode(0o0)).unwrap();
        let root_may = fs::read_dir(t.join("shut")).is_ok(); // run as root, nothing is closed

        let root = t.to_string_lossy().into_owned();
        let tree = walk(&root, &[format!("{root}/skipme")], &Progress::default());
        fs::set_permissions(t.join("shut"), fs::Permissions::from_mode(0o700)).unwrap();
        let on_disk = |x: &str| fs::symlink_metadata(t.join(x)).unwrap().blocks() * 512;
        let at = |x: &str| &tree.nodes[tree.find(&format!("{root}/{x}")).unwrap() as usize];
        assert_eq!(at("app").size, on_disk("app/link.bin") + on_disk("app/only.mov") + on_disk("app/package.json"), "the 3 MB file is counted once though two names point at it");
        assert_eq!(at("app").files, 3);
        assert_eq!((at("app/node_modules").size, at("app/node_modules").shared), (0, on_disk("app/link.bin")), "deleting it frees nothing");
        assert!(at("app/node_modules").folded && at("app").markers & 1 == 1);
        assert_eq!(at("app").big.iter().map(|b| &*b.0).collect::<Vec<_>>(), ["link.bin", "only.mov"]);
        assert!(at("sparse").size < 1 << 20, "a hole takes no room");
        assert!(at("skipme").closed && at("skipme").size == 0);
        assert!(tree.find(&format!("{root}/linked")).is_none(), "a symlink isn't a folder");
        assert_eq!(tree.nodes[0].size, at("app").size + at("sparse").size + on_disk("linked") + on_disk("file.bin"), "nothing outside is counted");
        let denied: Vec<String> = tree.denied.clone().unwrap().into_iter().map(|d| d.path).collect();
        assert_eq!((at("shut").closed, denied.contains(&format!("{root}/shut"))), (!root_may, !root_may));

        // the folder asked for may not be a link itself
        assert!(walk(&format!("{root}/linked"), &[], &Progress::default()).nodes[0].closed);
        let f = base.join("map.bin");
        tree.save(&f, [7, 8, 9]).unwrap();
        let (back, meta) = Tree::load(&f).unwrap();
        assert_eq!((meta, back.nodes.len(), back.nodes[0].size, &back.files), ([7, 8, 9], tree.nodes.len(), tree.nodes[0].size, &tree.files));
    }

    #[test]
    fn a_folder_with_something_mounted_on_it_is_left_alone() {
        let all = mounts("22 1 259:1 / / rw shared:1 - ext4 /dev/root rw\n30 22 0:30 / /mnt/my\\040nas rw - nfs4 nas:/x rw\n31 22 259:1 /srv /mnt/again rw - ext4 /dev/root rw\n\
            32 22 0:9 / /mnt/x rw - autofs systemd-1 rw\n33 32 8:1 / /mnt/x rw - ext4 /dev/sda1 rw\nnonsense");
        assert_eq!(all.iter().map(|m| (&*m.path, &*m.kind)).collect::<Vec<_>>(), [("/", "ext4"), ("/mnt/my nas", "nfs4"), ("/mnt/again", "ext4"), ("/mnt/x", "ext4")]);
        let d = Disk::from("/", all);
        let mut names: Vec<_> = d.shut["/mnt"].iter().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, ["again", "my nas", "x"], "the same disk again is the same files again");
        assert!(d.more.lock().unwrap().is_empty());
        // and /proc, which the walk of / meets on this machine
        assert!(Disk::of("/").shut["/"].contains("proc"));
    }
}
