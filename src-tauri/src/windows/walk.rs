//! What walk.rs needs from Windows: a folder's names and sizes on disk in one call. It opens folders,
//! and of a file only its attributes, so nothing is downloaded or changed. A junction, a symlink, a mounted drive and a
//! OneDrive folder are all reparse points, and it goes into none of them.
use super::{BIG, BigName, Denied, Dir, Info, KEEP_FILES, MARKERS, Names, Node, Progress, Shared, Top, by_size};
use crate::sys::wide;
use std::collections::HashMap;
use std::mem::{offset_of, size_of};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE, SetLastError};
use windows_sys::Win32::Storage::FileSystem::*;

/// A file met: its number on the drive (0 when it has none), size on disk, and its name and time when it's big enough to list
pub(super) struct File { id: u64, alloc: u64, big: Option<(Box<str>, i64)> }

/// Every file met. A listing doesn't say how many names a file has, so hard links show only once
/// the walk is over: the same number met twice.
// ponytail: 24 bytes a file, for the length of a scan. A name outside the walk stays unknown.
#[derive(Default)]
pub(super) struct Met { all: Vec<(u64, u64, u32)>, big: Vec<(u64, BigName, u64)> }
impl Met {
    pub(super) fn add(&mut self, folder: u32, files: Vec<File>) {
        for File { id, alloc, big } in files {
            self.all.push((id, alloc, folder));
            if let Some((name, mtime)) = big { self.big.push((id, BigName { file: 0, folder, name, mtime }, alloc)); }
        }
    }
}

/// Take files with several names out of the folders they were counted in and hand them to
/// place_shared, which counts each once. The other big files are listed where they are.
pub(super) fn find_links(root: &str, nodes: &mut [Node], s: &mut Names, mut met: Met, top: &mut Top) {
    met.all.sort_unstable();
    let mut links: HashMap<u64, u32> = HashMap::new();
    let volume = Open(unsafe { CreateFileW(long(root).as_ptr(), FILE_READ_ATTRIBUTES, SHARE, null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, null_mut()) });
    for names in met.all.chunk_by(|a, b| a.0 == b.0 && a.0 != 0).filter(|n| n.len() > 1) {
        let file = s.info.len() as u32;
        links.insert(names[0].0, file);
        // only the name a change went through lists it, so they may differ: Windows' updates get packed after they're linked
        let (least, most) = (names[0].1, names[names.len() - 1].1);
        let alloc = if least == most { most } else { on_disk(&volume, names[0].0).unwrap_or(most) };
        s.info.push(Info { alloc, nlink: names.len() as u32, seen: names.len() as u32, last: 0 });
        for &(_, alloc, folder) in names {
            let n = &mut nodes[folder as usize];
            n.size -= alloc;
            n.files -= 1;
            s.note(file, folder);
        }
    }
    for (id, b, alloc) in met.big {
        if let Some(&file) = links.get(&id) { s.big.push(BigName { file, ..b }); continue; }
        let n = &mut nodes[b.folder as usize];
        if n.folded { continue; }
        top.push(&b.name, alloc, b.mtime, b.folder, false);
        n.big.push((b.name, alloc));
        if n.big.len() > 8 * KEEP_FILES { n.big.sort_by(by_size); n.big.truncate(KEEP_FILES); }
    }
    for n in nodes.iter_mut().filter(|n| !n.big.is_empty()) { n.big.sort_by(by_size); n.big.truncate(KEEP_FILES); }
}

/// `\\?\C:\Users`: no length limit, and a name ending in a dot or a space is taken as it is
fn long(path: &str) -> Vec<u16> { wide(&format!(r"\\?\{}", path.replace('/', "\\"))) }

/// What a file really takes where its listing can't be trusted: a compressed or sparse one may give the size it
/// would have, and one Windows itself packs (CompactOS) gives 0
fn packed(path: &str) -> Option<u64> {
    let mut high = 0;
    unsafe { SetLastError(0) };
    let low = unsafe { GetCompressedFileSizeW(long(path).as_ptr(), &mut high) };
    (low != u32::MAX || unsafe { GetLastError() } == 0).then_some((high as u64) << 32 | low as u64)
}

/// Kept online, and fetched when it's opened or read
const CLOUD: u32 = FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
struct Open(HANDLE);
impl Drop for Open { fn drop(&mut self) { if self.0 != INVALID_HANDLE_VALUE { unsafe { CloseHandle(self.0); } } } }

/// The size on disk of the file with this number, whichever of its names was used last
fn on_disk(volume: &Open, id: u64) -> Option<u64> {
    let which = FILE_ID_DESCRIPTOR { dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: FileIdType, Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 } };
    allocated(&Open(unsafe { OpenFileById(volume.0, &which, FILE_READ_ATTRIBUTES, SHARE, null(), FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT) }))
}

/// The size on disk of an open file as it is now. Its listing keeps the one from when it was last closed
fn allocated(f: &Open) -> Option<u64> {
    let mut info = FILE_STANDARD_INFO::default();
    (f.0 != INVALID_HANDLE_VALUE && unsafe { GetFileInformationByHandleEx(f.0, FileStandardInfo, &mut info as *mut _ as *mut _, size_of::<FILE_STANDARD_INFO>() as u32) } != 0).then_some(info.AllocationSize as u64)
}

pub(super) fn read_dir(path: &str, _: i32, buf: &mut [u8], sh: &Shared, prog: &Progress, _: Option<(&mut Top, u32)>) -> Option<Dir> {
    let denied = || if unsafe { GetLastError() } == ERROR_ACCESS_DENIED { sh.denied.lock().unwrap().push(Denied { path: path.to_owned(), estimate: 0 }); };
    let h = unsafe { CreateFileW(long(path).as_ptr(), FILE_LIST_DIRECTORY, SHARE, null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, null_mut()) };
    if h == INVALID_HANDLE_VALUE { denied(); return None; }
    let h = Open(h);
    // looked at again now that it's open: it can't become a link to somewhere else any more
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    if unsafe { GetFileInformationByHandleEx(h.0, FileAttributeTagInfo, &mut tag as *mut _ as *mut _, size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32) } == 0 || tag.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 { return None; }
    let mut d = Dir::default();
    // the buffer is 256 KB, which the allocator aligns to 16; these entries need 8
    while unsafe { GetFileInformationByHandleEx(h.0, FileIdBothDirectoryInfo, buf.as_mut_ptr() as *mut _, buf.len() as u32) } != 0 {
        let mut at = 0;
        loop {
            const HEAD: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            if at + size_of::<FILE_ID_BOTH_DIR_INFO>() > buf.len() { break; }
            let e: FILE_ID_BOTH_DIR_INFO = unsafe { buf.as_ptr().add(at).cast::<FILE_ID_BOTH_DIR_INFO>().read_unaligned() };
            let Some(name) = buf.get(at + HEAD..at + HEAD + e.FileNameLength as usize) else { break };
            let name = String::from_utf16_lossy(&name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
            entry(path, name, &e, &mut d);
            if e.NextEntryOffset == 0 { break; }
            at += e.NextEntryOffset as usize;
        }
    }
    if unsafe { GetLastError() } != ERROR_NO_MORE_FILES { denied(); }
    prog.files.fetch_add(d.files, Ordering::Relaxed);
    prog.bytes.fetch_add(d.size, Ordering::Relaxed);
    Some(d)
}

fn entry(path: &str, name: String, e: &FILE_ID_BOTH_DIR_INFO, d: &mut Dir) {
    if name == "." || name == ".." { return; }
    if let Some(i) = MARKERS.iter().position(|m| *m == name) { d.markers |= 1 << i; }
    let has = |bits: u32| e.FileAttributes & bits != 0;
    let mtime = e.LastWriteTime / 10_000_000 - 11_644_473_600; // from 1601 in 100 ns steps
    d.away |= has(FILE_ATTRIBUTE_REPARSE_POINT | CLOUD | FILE_ATTRIBUTE_OFFLINE);
    if has(FILE_ATTRIBUTE_DIRECTORY) {
        // ponytail: OneDrive's own folder is a reparse point, so files it keeps on this computer aren't counted
        d.dirs.push((name, mtime, !has(FILE_ATTRIBUTE_REPARSE_POINT | CLOUD)));
        return;
    }
    let mut alloc = e.AllocationSize.max(0) as u64;
    let full = || format!("{}/{name}", path.trim_end_matches('/'));
    if alloc < e.EndOfFile.max(0) as u64 || has(FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE) { alloc = packed(&full()).unwrap_or(alloc); }
    // a virtual disk stays open and grows for as long as its machine runs
    // ponytail: another file listed under 1 MB that is still being written counts as listed, or every file would be opened
    else if (alloc >= BIG || name.rsplit_once('.').is_some_and(|(_, x)| ["vhdx", "vhd", "vmdk"].iter().any(|v| x.eq_ignore_ascii_case(v)))) && !has(FILE_ATTRIBUTE_REPARSE_POINT | CLOUD) {
        alloc = allocated(&Open(unsafe { CreateFileW(long(&full()).as_ptr(), FILE_READ_ATTRIBUTES, SHARE, null(), OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, null_mut()) })).unwrap_or(alloc);
    }
    d.files += 1;
    d.size += alloc;
    d.newest = d.newest.max(mtime);
    let big = (alloc >= BIG && !has(FILE_ATTRIBUTE_REPARSE_POINT)).then(|| (name.into(), mtime));
    d.met.push(File { id: if e.FileId == -1 { 0 } else { e.FileId as u64 }, alloc, big });
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use std::fs;
    use std::os::windows::process::CommandExt;

    fn cmd(line: &str) { assert!(std::process::Command::new("cmd").raw_arg(format!("/c {line}")).output().unwrap().status.success(), "{line}"); }

    #[test]
    fn sizes_add_up_links_count_once_and_nothing_is_followed() {
        let tmp = tempfile::tempdir().unwrap();
        // every size here is whole clusters, so the size on disk is the length
        let (t, out) = (tmp.path().join("root"), tmp.path().join("outside"));
        for d in ["app/node_modules/x", "skipme", "packed", "update", "long"] { fs::create_dir_all(t.join(d)).unwrap(); }
        fs::create_dir(&out).unwrap();
        fs::write(out.join("far.bin"), vec![1u8; 9 << 20]).unwrap();
        fs::write(t.join("app/package.json"), vec![b' '; 64 << 10]).unwrap();
        fs::write(t.join("app/only.mov"), vec![1u8; 2 << 20]).unwrap();
        fs::write(t.join("app/node_modules/x/big.bin"), vec![1u8; 3 << 20]).unwrap();
        fs::hard_link(t.join("app/node_modules/x/big.bin"), t.join("app/link.bin")).unwrap();
        fs::write(t.join("skipme/f"), vec![1u8; 1 << 20]).unwrap();
        fs::write(t.join("packed/zeros"), vec![0u8; 8 << 20]).unwrap();
        cmd(&format!("compact /c \"{}\"", t.join("packed\\zeros").display()));
        // as Windows does with its updates: linked, then packed through one of the names
        fs::write(t.join("update/a.dll"), vec![0u8; 8 << 20]).unwrap();
        fs::hard_link(t.join("update/a.dll"), t.join("update/b.dll")).unwrap();
        cmd(&format!("compact /c /exe:lzx \"{}\"", t.join("update\\a.dll").display()));
        // a path past 260 characters, and a name Explorer can't make
        let deep = (0..6).fold(std::path::PathBuf::from(format!(r"\\?\{}", t.join("long").display())), |p, i| p.join(format!("{i}{}", "d".repeat(60))));
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("dot."), vec![1u8; 1 << 20]).unwrap();
        // ways out: a junction, and symlinks where this account may make them (CI's may)
        cmd(&format!("mklink /J \"{}\" \"{}\"", t.join("junction").display(), out.display()));
        cmd(&format!("mklink /D \"{}\" \"{}\"", t.join("linked").display(), out.display()));
        cmd(&format!("mklink \"{}\" \"{}\"", t.join("file.bin").display(), out.join("far.bin").display()));

        let root = t.to_string_lossy().replace('\\', "/");
        let p = Progress::default();
        let tree = walk(&root, &[format!("{root}/skipme")], &p);
        let at = |x: &str| &tree.nodes[tree.find(&format!("{root}/{x}")).unwrap() as usize];
        assert_eq!(at("app").size, (5 << 20) + (64 << 10), "the 3 MB file is counted once though two names point at it");
        assert_eq!(at("app").files, 3);
        assert_eq!((at("app/node_modules").size, at("app/node_modules").shared), (0, 3 << 20), "deleting it frees nothing");
        assert!(at("app/node_modules").folded && at("app").markers & 1 == 1);
        assert_eq!(at("app").big.iter().map(|b| (&*b.0, b.1)).collect::<Vec<_>>(), [("link.bin", 3 << 20), ("only.mov", 2 << 20)]);
        assert_eq!(at("long").size, 1 << 20);
        assert!(at("packed").size < 2 << 20, "compressed: {}", at("packed").size);
        assert!(at("update").size < 2 << 20 && at("update").files == 1, "packed, with two names: {}", at("update").size);
        for x in ["junction", "linked", "skipme"] { let n = at(x); assert!(n.closed && n.size == 0 && n.kids.is_empty(), "{x}"); }
        assert_eq!(tree.nodes[0].size, at("app").size + at("long").size + at("packed").size + at("update").size, "nothing outside is counted");
        let files = tree.files.as_ref().unwrap();
        assert!(files.iter().any(|b| &*b.name == "only.mov" && !b.shared) && !files.iter().any(|b| &*b.name == "far.bin"));

        // the root itself may not be a link either
        let via = walk(&format!("{root}/junction"), &[], &p);
        assert!(via.nodes[0].closed && via.nodes[0].size == 0);

        let f = tmp.path().join("map.bin");
        tree.save(&f, [7, 8, 9]).unwrap();
        tree.save(&f, [7, 8, 9]).unwrap(); // over the last one
        let (back, meta) = Tree::load(&f).unwrap();
        assert_eq!((meta, back.nodes.len(), back.nodes[0].size, &back.files), ([7, 8, 9], tree.nodes.len(), tree.nodes[0].size, &tree.files));
        fs::remove_dir(t.join("junction")).unwrap(); // the links, not what they lead to
        fs::remove_dir(t.join("linked")).unwrap();
        assert!(out.join("far.bin").exists());
    }

    #[test]
    fn a_folder_it_may_not_read_is_said_to_be_closed() {
        let tmp = tempfile::tempdir().unwrap();
        crate::sys::no_backup_right();
        let shut = tmp.path().join("shut");
        fs::create_dir(&shut).unwrap();
        cmd(&format!("icacls \"{}\" /deny *S-1-1-0:(RD)", shut.display()));
        let root = tmp.path().to_string_lossy().replace('\\', "/");
        let tree = walk(&root, &[], &Progress::default());
        cmd(&format!("icacls \"{}\" /remove:d *S-1-1-0", shut.display()));
        assert!(tree.nodes[1].closed);
        assert_eq!(tree.denied.unwrap(), [Denied { path: format!("{root}/shut"), estimate: 0 }]);
    }

    /// A virtual disk grows for as long as its machine runs, and its folder lists the size it had before
    #[test]
    fn a_file_growing_while_it_is_open_counts_as_it_is() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let open: Vec<_> = [("big.bin", 2 << 20), ("small.vhdx", 64 << 10)].into_iter().map(|(name, before)| {
            let f = tmp.path().join(name);
            fs::write(&f, vec![1u8; before]).unwrap();
            let mut f = fs::OpenOptions::new().append(true).open(f).unwrap();
            f.write_all(&vec![1u8; 8 << 20]).unwrap();
            f
        }).collect();
        let tree = walk(&tmp.path().to_string_lossy().replace('\\', "/"), &[], &Progress::default());
        println!("two open files of 18 MB: {} bytes", tree.nodes[0].size);
        assert!(tree.nodes[0].size >= (18 << 20) + (64 << 10));
        drop(open);
    }
}
