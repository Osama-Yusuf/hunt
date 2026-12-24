//! Storage → Duplicates: files in your home folder with the same bytes. Candidates come from the
//! map's scan (a hard link or an APFS clone sharing all its blocks is dropped in find(), so each
//! copy found here is space you'd get back), then same size → same first 64 KB → same SHA-256 of everything.
use crate::walk::Tree;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Smaller files rarely add up to space worth a review
pub const MIN: u64 = 1 << 20;
const HEAD: u64 = 64 << 10;
const MAX_GROUPS: usize = 500;
/// Folders macOS and apps treat as one document: a file inside one isn't yours to pull out
const PACKAGES: [&str; 16] = [".app", ".photoslibrary", ".bundle", ".framework", ".plugin", ".kext", ".xcarchive", ".fcpbundle", ".logicx",
    ".band", ".imovielibrary", ".tvlibrary", ".musiclibrary", ".photolibrary", ".pkg", ".lrlibrary"];

#[derive(Debug, Clone)]
/// size: each copy's length. files: path, modified, shared (a hard link or a clone whose blocks
/// another copy holds: trashing it frees nothing, so it's only ever the copy kept), size on disk
/// (less than the length for one with holes or squeezed by the disk)
pub struct Group { pub id: String, pub size: u64, pub files: Vec<File> }
type File = (String, i64, bool, u64);

#[derive(Default)]
pub struct Prog { pub done: AtomicU64, pub total: AtomicU64 }

/// Your files only: under home, not in ~/Library, hidden folders, packages or projects (a repo's
/// files are its own, and git brings them back anyway)
/// Each with whether the walk saw it shared (None: read from disk, so not known yet)
pub fn candidates(t: &Tree, home: &str) -> Vec<(String, Option<bool>)> {
    let lib = format!("{home}/Library/");
    let mut out = vec![];
    // a folder is left out with everything under it, so one pass from the root in index order
    // (parents come before their folders) settles each by its parent
    let mut ok = vec![false; t.nodes.len()];
    let mut under_home = vec![false; t.nodes.len()];
    for i in 0..t.nodes.len() {
        let n = &t.nodes[i];
        let p = t.path(i as u32);
        let parent = n.parent as usize;
        let inside = i != 0 && under_home[parent];
        under_home[i] = inside || p == home;
        let name = n.name.to_lowercase();
        ok[i] = (p == home || (inside && ok[parent]))
            && !(i != 0 && (name.starts_with('.') || name.contains("cache") || PACKAGES.iter().any(|x| name.ends_with(x)))) && !project(t, i, home) && !n.folded
            && !format!("{p}/").starts_with(&lib);
        if !ok[i] { continue; }
        // the scan keeps a folder's 24 biggest files: a full folder may have more worth a look
        // `linked` names the big hard links and clones, whether or not they count in `big`
        let names: Vec<(String, Option<bool>)> = if n.big.len() >= 24 || n.linked.len() >= 24 { list(&p).into_iter().map(|f| (f, None)).collect() } else {
            let shared = |f: &str| n.linked.iter().any(|l| &*l.0 == f);
            n.big.iter().filter(|b| !shared(&b.0)).map(|b| (b.0.to_string(), Some(false))).chain(n.linked.iter().map(|b| (b.0.to_string(), Some(true)))).collect()
        };
        out.extend(names.into_iter().filter(|f| !f.0.starts_with('.') && !hashed(&f.0)).map(|(f, s)| (format!("{p}/{f}"), s)));
    }
    out
}

/// A repo anywhere but home itself (a dotfiles ~/.git), or a folder with a project file, except
/// macOS's own folders: a package.json dropped in ~/Downloads doesn't make Downloads a project
fn project(t: &Tree, i: usize, home: &str) -> bool {
    let n = &t.nodes[i];
    let p = t.path(i as u32);
    if p == home { return false; }
    const MAC: [&str; 7] = ["Desktop", "Documents", "Downloads", "Movies", "Music", "Pictures", "Public"];
    let mine = t.path(n.parent) == home && MAC.iter().any(|m| m.eq_ignore_ascii_case(&n.name));
    n.kids.iter().any(|k| &*t.nodes[*k as usize].name == ".git") || (n.markers != 0 && !mine)
}

/// Named by its own hash (23c993cc883d900ef1…): a tool's content store, not a file of yours
fn hashed(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    // all digits is an id (a Discord or tweet id), not a hash
    stem.len() >= 16 && stem.bytes().all(|b| b.is_ascii_hexdigit()) && stem.bytes().any(|b| b.is_ascii_alphabetic())
}

/// The double check before a copy goes: every byte against the copy that stays, not a hash
pub fn same_bytes(a: &Path, b: &Path) -> bool {
    let (Ok(fa), Ok(fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut ra, mut rb) = (std::io::BufReader::with_capacity(1 << 20, fa), std::io::BufReader::with_capacity(1 << 20, fb));
    let (mut x, mut y) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = match ra.read(&mut x) { Ok(n) => n, Err(_) => return false };
        if n == 0 { return rb.read(&mut y[..1]).is_ok_and(|m| m == 0); }
        if rb.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] { return false; }
    }
}

/// Quick Look's own thumbnail (pictures, PDFs, video frames, text), so you can see they match
pub async fn thumb(path: &str, side: u32) -> Option<std::path::PathBuf> {
    // a file changed at the same path is a new picture; one Quick Look can't draw is asked once
    let m = std::fs::metadata(path).ok()?;
    let key: String = Sha256::digest(format!("{path}\0{}\0{}\0{side}", m.len(), m.mtime()).as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join("hunt-thumbs").join(key);
    let find = |d: &Path| std::fs::read_dir(d).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "png"));
    if dir.exists() { return find(&dir); }
    // drawn aside, then moved in whole: a second ask meanwhile draws its own instead of finding an empty folder
    static N: AtomicU64 = AtomicU64::new(0);
    let part = dir.with_extension(format!("part{}", N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&part).ok()?;
    let drew = crate::util::run("/usr/bin/qlmanage", &["-t", "-s", &side.to_string(), "-o", &part.to_string_lossy(), path], std::time::Duration::from_secs(10)).await;
    // -1: it ran out of time (a busy Mac), so ask again another day
    if drew.code == -1 || std::fs::rename(&part, &dir).is_err() { let _ = std::fs::remove_dir_all(&part); }
    find(&dir)
}

fn list(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.metadata().is_ok_and(|m| m.len() >= MIN))
        .map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

pub fn hash(p: &Path, limit: u64) -> Option<[u8; 32]> {
    let mut f = std::fs::File::open(p).ok()?.take(limit);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf) { Ok(0) => break, Ok(n) => h.update(&buf[..n]), Err(_) => return None }
    }
    Some(h.finalize().into())
}

/// Same bytes, biggest waste first. A second name for a file already seen (hard link) is
/// dropped. A hard link or a clone sharing all its blocks, wherever its partner is, frees
/// nothing when trashed: it stays in a group only as the copy kept.
pub fn find(paths: Vec<(String, Option<bool>)>, prog: &Prog) -> Vec<Group> {
    let mut by_size: HashMap<u64, Vec<File>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for (p, walked) in paths {
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if !m.is_file() || m.len() < MIN || !seen.insert((m.dev(), m.ino())) { continue; }
        let shared = m.nlink() > 1 || walked.unwrap_or_else(|| crate::walk::shared_clone(&p).is_some());
        by_size.entry(m.len()).or_default().push((p, m.mtime() * 1000, shared, m.blocks() * 512));
    }
    let same: Vec<(u64, Vec<File>)> = by_size.into_iter().filter(|(_, v)| v.len() > 1).collect();
    prog.total.store(same.iter().map(|(s, v)| s * v.len() as u64).sum(), Ordering::Relaxed);
    let mut out = vec![];
    for (size, files) in same {
        // the first 64 KB tells most apart without reading the rest
        let mut by_head: HashMap<[u8; 32], Vec<File>> = HashMap::new();
        for f in files { if let Some(h) = hash(Path::new(&f.0), HEAD) { by_head.entry(h).or_default().push(f); } }
        for (_, files) in by_head.into_iter().filter(|(_, v)| v.len() > 1) {
            let mut by_all: HashMap<[u8; 32], Vec<File>> = HashMap::new();
            for f in files {
                if let Some(h) = hash(Path::new(&f.0), u64::MAX) { by_all.entry(h).or_default().push(f); }
                prog.done.fetch_add(size, Ordering::Relaxed);
            }
            for (h, mut files) in by_all.into_iter().filter(|(_, v)| v.len() > 1 && v.iter().any(|f| !f.2)) {
                // shared ones first (they're kept), then oldest first: likely the original
                files.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
                out.push(Group { id: h[..8].iter().map(|b| format!("{b:02x}")).collect(), size, files });
            }
        }
    }
    out.sort_by_key(|g| std::cmp::Reverse(extra(g)));
    out.truncate(MAX_GROUPS);
    out
}

/// Bytes that could go: every unshared copy but the first, which is the one kept (a shared one sorts first)
pub fn extra(g: &Group) -> u64 { g.files.iter().skip(1).filter(|f| !f.2).map(|f| f.3).sum() }

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_same_bytes_only_and_skips_links_projects_and_library() {
        let t = std::env::temp_dir().join(format!("hunt-dupes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let h = t.join("home");
        for d in ["Downloads", "Movies/old", ".git", "myapp", "Library/Caches/x", ".hidden", "code/app", "Photos.photoslibrary"] { fs::create_dir_all(h.join(d)).unwrap(); }
        let a = vec![7u8; 2 << 20];
        let mut b = a.clone(); *b.last_mut().unwrap() = 8; // same size and head, differs at the end
        fs::write(h.join("Downloads/a.mov"), &a).unwrap();
        fs::write(h.join("Movies/old/a copy.mov"), &a).unwrap();
        fs::write(h.join("Movies/b.mov"), &b).unwrap();
        fs::hard_link(h.join("Downloads/a.mov"), h.join("Movies/link.mov")).unwrap();
        for d in ["Library/Caches/x", ".hidden", "code/app", "Photos.photoslibrary"] { fs::write(h.join(d).join("a.mov"), &a).unwrap(); }
        fs::write(h.join("code/app/package.json"), "{}").unwrap();
        fs::write(h.join("myapp/package.json"), "{}").unwrap();
        fs::write(h.join("myapp/a.mov"), &a).unwrap();
        fs::create_dir_all(h.join("bench/caches")).unwrap();
        fs::write(h.join("bench/caches/a.mov"), &a).unwrap();
        fs::write(h.join("Downloads/23c993cc883d900ef1aa"), &a).unwrap(); // a content store's name
        assert!(!hashed("1187365328745226240.jpg") && hashed("23c993cc883d900ef1aa") && !hashed("IMG_1.jpg"));
        fs::write(h.join("Downloads/requirements.txt"), "x").unwrap(); // not a project: Downloads is still yours
        // an APFS clone of the copy shares its blocks: trashing either frees nothing (skipped off APFS)
        fs::create_dir_all(h.join("Pictures")).unwrap();
        fs::write(h.join("Movies/c.mov"), &a).unwrap();
        let _ = std::process::Command::new("cp").arg("-c").arg(h.join("Movies/old/a copy.mov")).arg(h.join("Pictures/clone.mov")).status();
        let tree = crate::walk::walk(t.to_str().unwrap(), &[], &Default::default());
        let c = candidates(&tree, h.to_str().unwrap());
        assert!(c.iter().map(|x| &x.0).all(|p| !p.contains("/Library/") && !p.contains("/.hidden/") && !p.contains("/code/") && !p.contains("/myapp/") && !p.contains("/caches/") && !p.contains("23c993") && !p.contains(".photoslibrary")), "{c:?}");
        let g = find(c, &Prog::default());
        // a.mov has another name, and the copy's clone shares its blocks: trashing any of those
        // frees nothing, so only plain copies are offered (the copy too where cp -c can't clone)
        let cloned = crate::walk::shared_clone(h.join("Pictures/clone.mov").to_str().unwrap()).is_some();
        assert_eq!(g.len(), 1, "{g:?}");
        let mut free: Vec<&str> = g[0].files.iter().filter(|f| !f.2).map(|f| f.0.rsplit('/').next().unwrap()).collect();
        free.sort();
        assert_eq!(free, if cloned { vec!["c.mov"] } else { vec!["a copy.mov", "c.mov"] });
        assert!(g[0].files[0].2 && extra(&g[0]) == free.len() as u64 * (2 << 20), "a shared one is the copy kept: {:?}", g[0].files);
        assert_eq!(g[0].files.len(), free.len() + 1 + 2 * cloned as usize, "a.mov once for both its names: {:?}", g[0].files);
        // a copy with holes takes less than its length: that's all trashing it gives back
        use std::os::unix::fs::FileExt;
        for f in ["Movies/disk.raw", "Pictures/disk.raw"] { let f = fs::File::create(h.join(f)).unwrap(); f.set_len(64 << 20).unwrap(); f.write_all_at(&a, 32 << 20).unwrap(); }
        let g = find(["Movies/disk.raw", "Pictures/disk.raw"].map(|f| (h.join(f).to_string_lossy().into_owned(), None)).into(), &Prog::default());
        assert_eq!((g.len(), g[0].size), (1, 64 << 20));
        assert_eq!(extra(&g[0]), fs::metadata(h.join("Movies/disk.raw")).unwrap().blocks() * 512);
        assert!((2 << 20..8 << 20).contains(&extra(&g[0])), "{}", extra(&g[0]));
        assert!(same_bytes(&h.join("Downloads/a.mov"), &h.join("Movies/old/a copy.mov")));
        assert!(!same_bytes(&h.join("Downloads/a.mov"), &h.join("Movies/b.mov")), "same size and head, one byte apart");
        assert!(!same_bytes(&h.join("Downloads/a.mov"), &h.join("code/app/package.json")));
        fs::remove_dir_all(&t).unwrap();
    }
}
