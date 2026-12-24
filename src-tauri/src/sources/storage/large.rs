//! Large files: the biggest files of each kind, from the scan the map already has (walk.rs keeps
//! them), never a second walk. Only the page of rows shown is looked at again on disk.
use super::remove::safe;
use super::state::Storage;
use super::volumes::vol_of;
use crate::sources::action_body::LargeQuery;
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, home};
use crate::walk::{Kind, Tree};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const PAGE: usize = 100;

#[derive(Clone)]
pub(super) struct Row { pub path: String, pub size: u64, pub mtime: i64, pub shared: bool }
impl Row {
    fn name(&self) -> &str { self.path.rsplit('/').next().unwrap_or("") }
    fn kind(&self) -> Kind { Kind::of(self.name()) }
}

impl Storage {
    pub(super) async fn large(&self, c: &Ctx, q: LargeQuery) -> ApiResult<Value> {
        if c.demo { return Ok(answer(if vol_of(&json!({ "volume": q.volume })).is_empty() { demo_rows(c) } else { vec![] }, &q, &home().to_string_lossy(), None)); }
        let t = self.map_for(c, vol_of(&json!({ "volume": q.volume }))).await.ok_or_else(|| ApiErr::gone("Scan first"))?;
        let (data, boot) = (c.data.clone(), matches!(q.volume.as_str(), "" | "/"));
        tokio::task::spawn_blocking(move || {
            let old = t.files.is_none();
            let lock = |p: &str| if boot { locked(p, &data) } else { Some("Hunt only moves files on the startup disk".into()) };
            let mut v = answer(rows(&t), &q, &home().to_string_lossy(), Some(&lock));
            if old { v["partial"] = json!(true); }
            v
        }).await.map_err(|e| ApiErr::new(500, e.to_string()))
    }

    /// A file the list has, still on disk and on this Mac: what a preview may open
    pub async fn listed_file(&self, c: &Ctx, path: &str) -> Option<String> {
        if c.demo { return None; }
        let boot = self.tree(c).await.is_some_and(|t| t.lists(path));
        // another disk's map, whichever is open
        if !boot && !self.vol.lock().unwrap().tree.as_ref().is_some_and(|t| t.lists(path)) { return None; }
        let path = path.to_string();
        // off the server's own threads: a share that stopped answering holds whoever asks
        tokio::task::spawn_blocking(move || {
            // a folder on the way swapped for a link leads somewhere never scanned
            let dir = Path::new(&path).parent()?;
            if dir.canonicalize().ok().as_deref() != Some(dir) { return None; }
            std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !dataless(&m)).then_some(path)
        }).await.ok()?
    }
}

/// An iCloud or File Provider file that isn't on this Mac: opening it would download it
pub(super) fn dataless(m: &std::fs::Metadata) -> bool {
    const SF_DATALESS: u32 = 0x40000000;
    std::os::macos::fs::MetadataExt::st_flags(m) & SF_DATALESS != 0
}

/// The biggest files. A map saved before Hunt kept them has only each folder's biggest: close
/// enough until the next scan
fn rows(t: &Tree) -> Vec<Row> {
    // files share few folders: each path is put together once
    let mut dirs: HashMap<u32, String> = HashMap::new();
    let mut at = |i: u32, name: &str| { let d = dirs.entry(i).or_insert_with(|| t.path(i)); if d == "/" { format!("/{name}") } else { format!("{d}/{name}") } };
    if let Some(files) = &t.files {
        return files.iter().map(|b| Row { path: at(b.folder, &b.name), size: b.size, mtime: b.mtime, shared: b.shared }).collect();
    }
    let mut all: Vec<(u32, &str, u64, bool)> = t.nodes.iter().enumerate().filter(|(_, n)| !n.folded)
        .flat_map(|(i, n)| n.big.iter().map(move |(name, s)| (i as u32, &**name, *s, n.linked.iter().any(|l| l.0 == *name)))).collect();
    all.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(b.1)));
    all.truncate(crate::walk::KEEP_KIND);
    all.into_iter().map(|(i, name, size, shared)| {
        let path = at(i, name);
        let mtime = std::fs::symlink_metadata(&path).map(|m| m.mtime()).unwrap_or(0);
        Row { path, size, mtime, shared }
    }).collect()
}

fn demo_rows(c: &Ctx) -> Vec<Row> {
    c.demo_data.get("storageLarge").as_array().into_iter().flatten().map(|v| Row {
        path: v["path"].as_str().unwrap_or("").into(), size: v["size"].as_u64().unwrap_or(0), mtime: v["mtime"].as_i64().unwrap_or(0) / 1000, shared: false,
    }).collect()
}

/// The folder a file is grouped under: ~/Movies, ~/Library/Containers, else the disk's top folder
fn group<'a>(path: &'a str, home: &'a str) -> &'a str {
    let nth = |n: usize| path.match_indices('/').nth(n).map(|x| &path[..x.0]);
    let depth = home.matches('/').count();
    match path.strip_prefix(home).filter(|r| r.starts_with('/')) {
        Some(r) => nth(if r.starts_with("/Library/") { depth + 2 } else { depth + 1 }).unwrap_or(home),
        None => nth(1).filter(|p| *p != "/Volumes").or_else(|| nth(2)).unwrap_or("/"),
    }
}

fn under(path: &str, folder: &str) -> bool {
    folder.is_empty() || folder == "/" || path.strip_prefix(folder).is_some_and(|r| r.starts_with('/'))
}

/// Filters, sorts and pages the rows. Counts per kind ignore the kind picked, counts per folder
/// the folder picked, so every choice shows what it would give. `lock` says why a file can't be
/// moved; without one (the demo) the disk isn't asked either
fn answer(all: Vec<Row>, q: &LargeQuery, home: &str, lock: Option<&dyn Fn(&str) -> Option<String>>) -> Value {
    let now = crate::util::now_ms() / 1000;
    let find = q.q.trim().to_lowercase();
    let fits = |r: &Row| r.size >= q.min && (q.age == 0 || now - r.mtime >= q.age as i64 * 86_400)
        && (find.is_empty() || r.path.to_lowercase().contains(&find));
    let kind_ok = |r: &Row| q.kind.is_empty() || r.kind().id() == q.kind;
    let mut kinds: HashMap<&str, (u64, u64)> = HashMap::new();
    let (mut folders, mut of_kind): (HashMap<String, (u64, u64)>, Vec<(String, u64)>) = Default::default();
    let mut rows = vec![];
    for r in all.into_iter().filter(fits) {
        let (here, kind) = (under(&r.path, &q.folder), kind_ok(&r));
        if here { let k = kinds.entry(r.kind().id()).or_default(); k.0 += 1; k.1 += r.size; }
        if kind { folders.entry(group(&r.path, home).into()).or_default(); of_kind.push((r.path.clone(), r.size)); }
        if here && kind { rows.push(r); }
    }
    match q.sort.as_str() {
        "old" => rows.sort_by(|a, b| a.mtime.cmp(&b.mtime).then(b.size.cmp(&a.size))),
        "new" => rows.sort_by(|a, b| b.mtime.cmp(&a.mtime).then(b.size.cmp(&a.size))),
        "name" => rows.sort_by_key(|r| r.name().to_lowercase()),
        _ => rows.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path))),
    }
    let (count, bytes) = (rows.len(), rows.iter().map(|r| r.size).sum::<u64>());
    // the same rule as picking it: the home folder holds what's in Movies too
    for (f, n) in &mut folders { for (_, size) in of_kind.iter().filter(|r| under(&r.0, f)) { n.0 += 1; n.1 += size; } }
    let mut folders: Vec<_> = folders.into_iter().collect();
    folders.sort_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
    folders.truncate(20);
    let list: Vec<Value> = rows.iter().take(q.limit.clamp(PAGE, 6 * crate::walk::KEEP_KIND)).filter_map(|r| {
        // gone since the scan, or offloaded to iCloud: not here to act on
        let m = if lock.is_none() { None } else { Some(std::fs::symlink_metadata(&r.path).ok().filter(|m| m.is_file() && !dataless(m))?) };
        let kind = r.kind();
        Some(json!({ "path": r.path, "name": r.name(), "kind": kind.id(), "shared": r.shared,
            "size": m.as_ref().map_or(r.size, |m| m.blocks() * 512), "mtime": m.as_ref().map_or(r.mtime, |m| m.mtime()) * 1000, "lock": lock.and_then(|f| f(&r.path)) }))
    }).collect();
    json!({
        "files": list, "count": count, "bytes": bytes, "limit": q.limit.max(PAGE),
        "kinds": Kind::ALL.iter().map(|k| { let (n, b) = kinds.get(k.id()).copied().unwrap_or_default(); (k.id().to_string(), json!({ "count": n, "bytes": b })) }).collect::<serde_json::Map<_, _>>(),
        "folders": folders.into_iter().map(|(p, (n, b))| json!({ "path": p, "count": n, "bytes": b })).collect::<Vec<_>>(),
    })
}

/// Why Hunt won't move this file, if it won't
pub(super) fn locked(path: &str, data: &Path) -> Option<String> {
    if let Some(p) = package(path) { return Some(format!("Part of {p}: remove it in its own app")); }
    safe(path, data).err()
}

/// The app, library or project bundle a file is inside. Taking one file out breaks the whole
pub(super) fn package(path: &str) -> Option<&str> {
    let mut parts = path.split('/').collect::<Vec<_>>();
    parts.pop();
    parts.into_iter().find(|d| is_package(d))
}

/// A folder macOS and apps treat as one document
pub(in crate::sources) fn is_package(name: &str) -> bool {
    const EXT: [&str; 34] = ["app", "bundle", "framework", "plugin", "xcarchive", "photoslibrary", "photolibrary", "aplibrary", "migratedphotolibrary", "photoboothlibrary",
        "imovielibrary", "fcpbundle", "theater", "musiclibrary", "tvlibrary", "band", "logicx", "lrdata", "lrlibrary", "utm", "pvm", "vmwarevm", "sparsebundle", "backupbundle",
        "key", "pages", "numbers", "rtfd", "screenflow", "download", "cocatalog", "dvdmedia", "kext", "pkg"];
    name.rsplit_once('.').is_some_and(|(stem, x)| !stem.is_empty() && EXT.contains(&x.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, size: u64, days: i64) -> Row { Row { path: path.into(), size, mtime: crate::util::now_ms() / 1000 - days * 86_400, shared: false } }

    #[test]
    fn groups_and_packages() {
        let h = "/Users/me";
        assert_eq!(group("/Users/me/Movies/a/b.mov", h), "/Users/me/Movies");
        assert_eq!(group("/Users/me/b.mov", h), "/Users/me");
        assert_eq!(group("/Users/me/Library/Containers/x/y.raw", h), "/Users/me/Library/Containers");
        assert_eq!(group("/Users/meg/x.mov", h), "/Users");
        assert_eq!(group("/private/var/vm/sleepimage", h), "/private");
        assert_eq!(group("/Volumes/Ext/x/y.mov", h), "/Volumes/Ext");
        assert_eq!(package("/Users/me/Pictures/Photos Library.photoslibrary/originals/1.mov"), Some("Photos Library.photoslibrary"));
        assert_eq!(package("/Users/me/Movies/Trip.FCPBUNDLE/a.mov"), Some("Trip.FCPBUNDLE"));
        assert_eq!(package("/Users/me/my.app"), None, "the file itself isn't its own package");
        assert_eq!(package("/Users/me/.app/x.mov"), None);
        assert!(crate::walk::foreign("/a/Film.MKV") && !crate::walk::foreign("/a/mkv") && !crate::walk::foreign("/a.mkv/b.mov"));
    }

    #[test]
    fn a_scan_keeps_the_biggest_of_each_kind_and_the_list_filters_them() {
        use std::fs;
        if super::super::clean_tests::in_fixture("large::tests::a_scan_keeps_the_biggest_of_each_kind_and_the_list_filters_them").is_none() { return; }
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        for d in ["Movies", "App.app/Contents", "Docs"] { fs::create_dir_all(root.join(d)).unwrap(); }
        // more big files in one folder than the map keeps by name
        for i in 0..40u64 { fs::write(root.join(format!("Movies/clip{i:02}.mov")), vec![1u8; (1 << 20) + i as usize * 8192]).unwrap(); }
        fs::write(root.join("Docs/a.zip"), vec![1u8; 3 << 20]).unwrap();
        fs::write(root.join("Docs/small.zip"), b"x").unwrap();
        fs::write(root.join("App.app/Contents/movie.mov"), vec![1u8; 5 << 20]).unwrap();
        fs::write(root.join("Docs/l1.bin"), vec![1u8; 2 << 20]).unwrap();
        fs::hard_link(root.join("Docs/l1.bin"), root.join("Movies/l2.bin")).unwrap();
        let r = root.to_string_lossy().into_owned();
        let tree = crate::walk::walk(&r, &[], &Default::default());
        let all = rows(&tree);
        assert_eq!(all.len(), 42, "40 clips, one zip, one file with two names listed once");
        assert_eq!(all.iter().filter(|x| x.shared).count(), 1);
        assert!(all.windows(2).all(|w| w[0].size >= w[1].size));
        // a file past the map's 24 per folder is still one Hunt knows the size of
        assert!(tree.size(&format!("{r}/Movies/clip00.mov")).unwrap() >= 1 << 20);
        // saved and read back the same; a map from before has each folder's biggest until a rescan
        let f = root.join("map.bin");
        tree.save(&f, [1, 2, 3]).unwrap();
        assert_eq!(Tree::load(&f).unwrap().0.files, tree.files);
        let mut old = tree.clone(); old.files = None;
        assert_eq!(rows(&old).iter().filter(|x| x.name().ends_with(".mov")).count(), 24);

        let list = |rows: Vec<Row>, q: LargeQuery| answer(rows, &q, &r, Some(&|_| None));
        let q = || LargeQuery { kind: "video".into(), ..Default::default() };
        let v = list(all.clone(), q());
        assert_eq!((v["count"].as_u64(), v["files"].as_array().unwrap().len()), (Some(40), 40));
        assert_eq!(v["kinds"]["archive"]["count"], 1, "other kinds still counted");
        fs::remove_file(root.join("Movies/clip39.mov")).unwrap();
        assert_eq!(list(all, q())["files"][0]["name"], "clip38.mov", "one gone since the scan isn't listed");
    }

    #[test]
    fn age_size_folder_and_sort() {
        // paths that don't exist: count and order come before the disk is asked
        let all = || vec![row("/h/Movies/new.mov", 9 << 30, 1), row("/h/Movies/old.mov", 3 << 30, 400), row("/h/Downloads/old.iso", 5 << 30, 800)];
        let count = |q: LargeQuery| { let v = answer(all(), &q, "/h", None); (v["count"].as_u64().unwrap(), v["bytes"].as_u64().unwrap() >> 30) };
        assert_eq!(count(LargeQuery { age: 365, ..Default::default() }), (2, 8));
        assert_eq!(count(LargeQuery { min: 4 << 30, ..Default::default() }), (2, 14));
        assert_eq!(count(LargeQuery { folder: "/h/Movies".into(), ..Default::default() }), (2, 12));
        assert_eq!(count(LargeQuery { folder: "/h/Mov".into(), ..Default::default() }), (0, 0));
        assert_eq!(count(LargeQuery { q: "ISO".into(), ..Default::default() }), (1, 5));
        let v = answer(all(), &LargeQuery { folder: "/h/Movies".into(), kind: "disk".into(), ..Default::default() }, "/h", None);
        assert_eq!((v["count"].as_u64(), v["kinds"]["video"]["count"].as_u64(), v["folders"][0]["path"].as_str()), (Some(0), Some(2), Some("/h/Downloads")));
        let mut v = all(); v.push(row("/h/top.mov", 1 << 30, 1));
        let v = answer(v, &LargeQuery::default(), "/h", None);
        assert_eq!((v["folders"][0]["path"].as_str(), v["folders"][0]["bytes"].as_u64()), (Some("/h"), Some(18 << 30)), "a folder's total is what picking it gives");
    }
}
