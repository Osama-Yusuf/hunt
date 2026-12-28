//! Characterizes storage scans, map views, clean findings and mounted volumes.
use super::findings::{DAY, How, Item, docker_size, findings, open_app, settle, sims_free};
use super::map::{demo_tree, view};
use super::remove::safe;
use super::scan::{low_now, weekly};
use super::state::Storage;
use super::volumes::{
    DATA, Da, Device, Mount, browsable, cached_parts, candidate, disk_pick, host_of, listed,
    macos_total, parts_pending, vol_of,
};
use crate::util::{Get, home, now_ms};
use crate::walk::{self, Progress, Tree};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[test]
fn demo_refuses_side_effects() {
    for a in ["reveal", "trash", "run", "uninstall", "dupesTrash", "fda", "thinSnapshots"] { assert!(super::demo_refuses(a), "{a}"); }
    for a in ["tree", "clean", "volumes", "scan", "stop"] { assert!(!super::demo_refuses(a), "{a}"); }
}

/// The server sends only objects on: a bare list never reached the disk picker
#[tokio::test]
async fn the_disk_list_reaches_the_page() {
    let t = tempfile::tempdir().unwrap();
    let (c, s) = (crate::state::test_ctx(t.path()), Storage::default());
    let disks = vec![json!({ "path": "/", "name": "Macintosh HD" }), json!({ "path": "/Volumes/Backup", "name": "Backup" })];
    s.vols.lock().await.0 = Some((now_ms(), disks.clone()));
    assert_eq!(s.action(&c, "volumes", &json!({})).await.unwrap(), json!({ "list": disks }));
}

#[test]
fn demo_storage_adds_up() {
    let t = demo_tree(crate::demo::get("storageTree"));
    let home = crate::util::home().to_string_lossy().into_owned();
    // every folder holds at least what's listed under it
    for n in &t.nodes {
        let listed: u64 = n.kids.iter().map(|k| t.nodes[*k as usize].size).sum::<u64>() + n.big.iter().map(|b| b.1).sum::<u64>();
        assert!(listed <= n.size, "{}", n.name);
    }
    // the real view() answers it: depth 1 lists the kids with nothing under them
    let code = t.find(&format!("{home}/code")).unwrap();
    let v = view(&t, code, 1);
    assert_eq!(v["path"], format!("{home}/code"));
    assert!(v["kids"].as_array().unwrap().iter().all(|k| k.get("kids").is_none_or(|k| k.as_array().unwrap().is_empty())));
    // Clean and the map describe the same folders, and the totals add up
    let items = crate::demo::get_frozen("storageClean");
    for i in items.as_array().unwrap().iter().filter(|i| i["path"].is_string()) {
        assert_eq!(t.size(i.str_of("path")), i["size"].as_u64(), "{}", i.str_of("path"));
    }
    let sum = |pick: bool| items.as_array().unwrap().iter().filter(|i| !pick || i["pick"] == true && i["blocked"].is_null()).map(|i| i["size"].as_u64().unwrap()).sum::<u64>();
    let s = crate::demo::get_frozen("storage");
    assert_eq!(s["found"].as_u64(), Some(sum(false)));
    assert_eq!(s["clean"].as_u64(), Some(sum(true)));
    assert_eq!(s["scan"]["at"], crate::demo::get_frozen("storage")["scan"]["at"], "the scan time holds still");
}

use std::fs;

#[test]
fn parts_cache_ttl_runs_from_the_refresh_not_the_reads() {
    let cache = Some((0, json!([1])));
    assert_eq!(cached_parts(&cache, 20_000), (json!([1]), false));
    assert_eq!(cached_parts(&cache, 29_999).1, false);
    assert_eq!(cached_parts(&cache, 30_000), (json!([1]), true), "earlier hits did not extend it");
    assert_eq!(cached_parts(&None, 0), (Value::Null, true));
    assert!(parts_pending(true, true, true), "first read in flight");
    assert!(!parts_pending(true, true, false), "no read running (one panicked)");
    assert!(!parts_pending(true, false, true), "a test root never reads volumes");
    assert!(!parts_pending(false, true, true), "a cached read, even a failed one, is not pending");
    let vols = json!([{ "dev": "disk3s1", "bytes": 10 }, { "dev": "disk3s3", "bytes": 4 }, { "dev": "disk3s2", "bytes": 5 }]);
    let devs = ["/dev/disk3s1s1".to_string(), "/dev/disk3s2".into(), "/dev/disk3s10".into()];
    assert_eq!(macos_total(20, &vols, &devs), (24, 5), "only Recovery (disk3s3) was unmounted");
}

#[test]
fn disk_pick_only_listed_mounts() {
    let some = |p: &str| Ok(Some(p.to_string()));
    assert_eq!(disk_pick("/Volumes/USB", true, false), some("/Volumes/USB"));
    assert_eq!(disk_pick(DATA, false, false), some("/"));
    assert_eq!(disk_pick("/", false, false), some("/"));
    assert_eq!(disk_pick("/Users/me/OrbStack", false, false), Ok(None), "unlisted mount maps as a folder");
    assert!(disk_pick("/Volumes/Installer", false, true).is_err(), "a .dmg is refused");
}

#[test]
fn a_map_nobody_looked_at_goes_at_the_next_check() {
    let s = Storage::default();
    let map = || Arc::new(Tree { nodes: vec![crate::walk::Node { size: 7, ..Default::default() }], show: "/".into(), denied: None, files: None });
    let data = home().join("empty-data");
    assert!(s.restored(&data, map(), vec![], 1, 2)); // what launch reads back
    s.let_go();
    assert!(s.st.lock().unwrap().tree.is_none());
    assert_eq!(s.st.lock().unwrap().scanned, Some(7)); // the total stays for the page
    assert!(!s.restored(&data, map(), vec![], 1, 2)); // not over a scan already in place
    s.st.lock().unwrap().tree = Some(map());
    s.used.store(now_ms(), Ordering::Relaxed); // the page asked for it
    s.let_go();
    assert!(s.st.lock().unwrap().tree.is_some());
}

/// pnpm: every project's node_modules hard-links the store. Deleting one frees nothing, but
/// each is still listed (as before shared blocks were placed honestly), with what it frees
#[test]
fn shared_packages_stay_listed_with_what_they_free() {
    let t = std::env::temp_dir().join(format!("hunt-pnpm-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    let h = t.join("home");
    let store = h.join("Library/pnpm/store/v3/files");
    fs::create_dir_all(&store).unwrap();
    for i in 0..5 { fs::write(store.join(format!("{i}")), vec![i as u8; 5 << 20]).unwrap(); }
    let projects = ["code/a", "code/b", "work/c"];
    for p in projects {
        let nm = h.join(p).join("node_modules/.pnpm/pkg");
        fs::create_dir_all(&nm).unwrap();
        fs::create_dir_all(h.join(p).join(".git")).unwrap();
        fs::write(h.join(p).join("package.json"), "{}").unwrap();
        for i in 0..5 { fs::hard_link(store.join(format!("{i}")), nm.join(format!("f{i}"))).unwrap(); }
    }
    let tree = walk::walk(&t.to_string_lossy(), &[], &Progress::default());
    let hs = h.to_string_lossy().into_owned();
    let mut items = findings(&tree, &hs, now_ms(), &[], |_| true);
    settle(&mut items);
    let ids: std::collections::BTreeSet<String> = items.iter().map(|i| i.id.clone()).collect();
    // every item any thread order could have listed before: the store and each node_modules
    let want: std::collections::BTreeSet<String> = projects.iter().map(|p| format!("{hs}/{p}/node_modules")).chain(["cache:pnpm".to_string()]).collect();
    assert_eq!(ids, want);
    for i in &items { assert_eq!((i.size, i.shared), (0, 25 << 20), "{}: held elsewhere too, frees nothing", i.id); }
    // listed, never picked: cleaning them frees nothing
    assert!(items.iter().all(|i| !i.pick), "{items:?}");
    fs::remove_dir_all(&t).unwrap();
}

/// Every level of the map adds up to its folder, and "smaller items" counts the files too small to keep
#[test]
fn what_a_folder_lists_adds_up_to_it() {
    let t = std::env::temp_dir().join(format!("hunt-adds-up-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    for d in ["both/below", "apart/x", "apart/y", "many"] { fs::create_dir_all(t.join(d)).unwrap(); }
    // one name in the folder itself and one below it: the file is listed, not pooled as well
    fs::write(t.join("both/a"), vec![1u8; 3 << 20]).unwrap();
    fs::hard_link(t.join("both/a"), t.join("both/below/b")).unwrap();
    fs::write(t.join("apart/x/a"), vec![1u8; 2 << 20]).unwrap();
    fs::hard_link(t.join("apart/x/a"), t.join("apart/y/b")).unwrap();
    for i in 0..30 { fs::write(t.join(format!("many/{i}")), vec![1u8; if i < 2 { 2 << 20 } else { 5000 }]).unwrap(); }
    let tree = walk::walk(&t.to_string_lossy(), &[], &Progress::default());
    let at = |p: &str| view(&tree, tree.find(&t.join(p).to_string_lossy()).unwrap(), 1);
    let names = |v: &Value| v["kids"].as_array().unwrap().iter().map(|k| k["n"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    for i in 0..tree.nodes.len() as u32 {
        let v = view(&tree, i, 1);
        let listed: u64 = v["kids"].as_array().unwrap().iter().map(|k| k["s"].as_u64().unwrap()).sum();
        assert_eq!(v["s"], listed, "{}", tree.path(i));
    }
    assert_eq!(names(&at("both")), ["a"]);
    assert_eq!(names(&at("apart")), ["Shared by folders in here"]);
    assert_eq!(at("many")["kids"].as_array().unwrap().iter().find(|k| k["n"] == "Smaller items").unwrap()["rest"], 28);
    fs::remove_dir_all(&t).unwrap();
}

/// A build folder with a project of its own inside goes as one: its bytes count once in the total
#[test]
fn a_build_folder_inside_another_counts_once() {
    let t = std::env::temp_dir().join(format!("hunt-nested-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    let inner = t.join("app/build/web");
    fs::create_dir_all(t.join("app/.git")).unwrap();
    fs::create_dir_all(inner.join("node_modules")).unwrap();
    fs::write(t.join("app/build.gradle"), "").unwrap();
    fs::write(inner.join("package.json"), "{}").unwrap();
    fs::write(inner.join("node_modules/blob"), vec![1u8; 25 << 20]).unwrap();
    let h = t.to_string_lossy().into_owned();
    let tree = walk::walk(&h, &[], &Progress::default());
    let mut items = findings(&tree, &h, now_ms(), &[], |_| true);
    settle(&mut items);
    assert_eq!(items.iter().map(|i| i.id.clone()).collect::<Vec<_>>(), [format!("{h}/app/build")]);
    assert_eq!(Some(items[0].size), tree.size(&format!("{h}/app/build")));
    // what an interrupted clean left in there is to be inspected: still listed, and its parent not picked for you
    let leftover = inner.join(".node_modules.hunt-deleting");
    fs::rename(inner.join("node_modules"), &leftover).unwrap();
    let tree = walk::walk(&h, &[], &Progress::default());
    let mut items = findings(&tree, &h, now_ms() + 400 * 86_400_000, &[], |_| true);
    assert!(items.iter().any(|i| i.group == "builds" && i.pick), "old enough to be picked: {items:?}");
    settle(&mut items);
    let mut got: Vec<_> = items.iter().map(|i| (i.group, i.pick, i.path.clone().unwrap())).collect();
    got.sort();
    assert_eq!(got, [("builds", false, format!("{h}/app/build")), ("leftovers", false, leftover.to_string_lossy().into_owned())]);
    fs::remove_dir_all(&t).unwrap();
}

/// A project inside a package cache (a module Gradle or Go downloaded) is the cache's: never
/// also a build folder, so its bytes count once
#[test]
fn a_project_inside_a_cache_is_not_a_build_folder() {
    let t = std::env::temp_dir().join(format!("hunt-cachebuild-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    let p = t.join(".gradle/caches/mod");
    fs::create_dir_all(p.join(".git")).unwrap();
    fs::create_dir_all(p.join("node_modules")).unwrap();
    fs::write(p.join("package.json"), "{}").unwrap();
    fs::write(p.join("node_modules/blob"), vec![1u8; 25 << 20]).unwrap();
    let h = t.to_string_lossy().into_owned();
    // the quick look walks the cache by itself; the full scan from home
    for tree in [walk::walk_partial(&format!("{h}/.gradle/caches"), &Progress::default(), 2), walk::walk(&h, &[], &Progress::default())] {
        let items = findings(&tree, &h, now_ms(), &[], |_| true);
        assert!(!items.iter().any(|i| i.group == "builds"), "{:?}", items.iter().map(|i| &i.id).collect::<Vec<_>>());
    }
    fs::remove_dir_all(&t).unwrap();
}

/// Unavailable simulators deleted together free what they share with each other, not what
/// they share with a device that stays
#[tokio::test]
async fn simulators_free_what_they_share_only_with_each_other() {
    let t = std::env::temp_dir().join(format!("hunt-sims-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    let h = t.join("home");
    let d = h.join("Library/Developer/CoreSimulator/Devices");
    for u in ["OLD1", "OLD2", "KEEP"] { fs::create_dir_all(d.join(u).join("data")).unwrap(); }
    let mb = 1u64 << 20;
    fs::write(d.join("OLD1/data/own"), vec![1u8; 3 << 20]).unwrap();
    fs::write(d.join("OLD1/data/pair"), vec![2u8; 5 << 20]).unwrap();
    fs::hard_link(d.join("OLD1/data/pair"), d.join("OLD2/data/pair")).unwrap();
    fs::write(d.join("OLD2/data/kept"), vec![3u8; 7 << 20]).unwrap();
    fs::hard_link(d.join("OLD2/data/kept"), d.join("KEEP/data/kept")).unwrap();
    let tree = walk::walk(&t.to_string_lossy(), &[], &Progress::default());
    let hs = h.to_string_lossy().into_owned();
    let (frees, shared) = sims_free(&tree, &hs, &["OLD1".into(), "OLD2".into()], Default::default()).await;
    let near = |x: u64, want: u64| (want..want + 64 * 1024).contains(&x);
    assert!(near(frees, 8 * mb), "own + the pair both hold: {frees}");
    assert!(near(shared, 7 * mb), "kept by a device that stays: {shared}");
    fs::remove_dir_all(&t).unwrap();
}

#[test]
fn clean_list_finds_stale_builds_caches_and_open_apps() {
    let t = std::env::temp_dir().join(format!("hunt-storage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    let h = t.join("home");
    let big = |p: PathBuf| { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, vec![1u8; 25 << 20]).unwrap(); };
    fs::create_dir_all(h.join("code/web/.git")).unwrap();
    fs::create_dir_all(h.join(".config/tool")).unwrap();
    fs::write(h.join(".config/tool/package.json"), "{}").unwrap();
    big(h.join(".config/tool/node_modules/dep/a.js")); // a tool's own packages: not a project
    fs::write(h.join("code/web/package.json"), "{}").unwrap();
    big(h.join("code/web/node_modules/react/index.js"));
    big(h.join("code/web/node_modules/dep/node_modules/x.js")); // nested: one item, the outer folder
    big(h.join(".npm/_cacache/content/a"));
    big(h.join("Library/Caches/com.tinyspeck.slackmacgap/Cache.db"));
    fs::write(h.join("Library/Caches/com.tinyspeck.slackmacgap/more"), vec![1u8; 90 << 20]).unwrap();
    big(h.join("Library/Caches/Homebrew/x.tar.gz"));
    big(h.join("Library/Caches/ms-playwright/chromium-1255/chrome"));
    for p in ["mcp-chrome-profile/Default/Cookies", "daemon/profile/Cookies", "chromium-old/mine"] { big(h.join("Library/Caches/ms-playwright").join(p)); } // sign-ins, and a name that isn't Playwright's
    for v in ["16.1 (20B)", "17.0 (21A)", "17.2 (21C)"] { big(h.join(format!("Library/Developer/Xcode/iOS DeviceSupport/{v}/Symbols/a"))); std::thread::sleep(Duration::from_millis(1100)); }
    let mut tree = walk::walk(&t.to_string_lossy(), &[], &Progress::default());
    tree.show = t.to_string_lossy().into_owned();
    let hs = h.to_string_lossy().into_owned();
    let now = now_ms();
    let running = vec![("Slack".to_string(), "com.tinyspeck.slackmacgap".to_string())];
    let items = findings(&tree, &hs, now, &running, |b| b == "npm");
    let get = |id: &str| items.iter().find(|i| i.id.ends_with(id)).unwrap_or_else(|| panic!("{id} in {items:#?}"));

    let nm = get("web/node_modules");
    assert_eq!(nm.group, "builds");
    assert!(nm.size >= 50 << 20, "both files, nested folder included");
    assert_eq!(nm.title, "web/node_modules");
    assert!(!nm.pick, "touched just now: offered, not picked");
    assert_eq!(items.iter().filter(|i| i.group == "builds").count(), 1, "not ~/.config/tool: no repo");
    // a month later it's picked
    assert!(findings(&tree, &hs, now + 31 * DAY, &running, |_| false).iter().any(|i| i.id.ends_with("web/node_modules") && i.pick));

    assert_eq!(get("cache:npm").how, How::Command(vec!["npm".into(), "cache".into(), "clean".into(), "--force".into()]));
    assert!(!items.iter().any(|i| i.id == "cache:brew"), "no brew here: its folder isn't offered");
    let pw: Vec<_> = items.iter().filter(|i| i.path.as_deref().is_some_and(|p| p.contains("ms-playwright"))).map(|i| (i.id.as_str(), i.pick)).collect();
    assert_eq!(pw, [("cache:playwright/chromium-1255", false)], "the browser only, never the sign-ins beside it");
    assert_eq!(get("com.tinyspeck.slackmacgap").blocked.as_deref(), Some("Quit Slack first"));
    assert!(!get("com.tinyspeck.slackmacgap").pick, "app caches are offered, not picked");
    let ds: Vec<&Item> = items.iter().filter(|i| i.id.starts_with("devsupport:")).collect();
    assert_eq!(ds.len(), 1, "the two newest versions stay");
    assert!(ds[0].title.starts_with("iOS 16.1"), "{}", ds[0].title);
    fs::remove_dir_all(&t).unwrap();
}

#[test]
fn an_open_app_blocks_its_own_cache_only() {
    let running = vec![("Ollama".to_string(), "com.electron.ollama".to_string()), ("Google Chrome".to_string(), "com.google.Chrome".to_string())];
    assert_eq!(open_app("ollama", &running).as_deref(), Some("Quit Ollama first"));
    assert_eq!(open_app("electron", &running), None, "Ollama's bundle id names electron, its cache isn't Ollama's");
    assert_eq!(open_app("Google", &running).as_deref(), Some("Quit Google Chrome first"));
    assert_eq!(open_app("com.google.Chrome", &running).as_deref(), Some("Quit Google Chrome first"));
    let mut jetbrains = vec![("JetBrains Toolbox".to_string(), "com.jetbrains.toolbox".to_string())];
    assert_eq!(open_app("jetbrains", &jetbrains), None, "in the menu bar all day");
    jetbrains.push(("GoLand".into(), "com.jetbrains.goland".into()));
    assert_eq!(open_app("jetbrains", &jetbrains).as_deref(), Some("Quit GoLand first"));
    let studio = vec![("Android Studio".to_string(), "com.google.android.studio".to_string())];
    assert_eq!(open_app("Google", &studio).as_deref(), Some("Quit Android Studio first"), "a vendor folder is held by any of its apps");
}

#[test]
fn only_plain_paths_inside_home_and_never_the_folders_macos_needs() {
    let h = home().to_string_lossy().into_owned();
    let data = PathBuf::from("/nonexistent-hunt-data");
    for p in ["/etc/hosts", "/Users", &h, &format!("{h}/Library"), &format!("{h}/library/caches"), &format!("{h}/LIBRARY/Keychains"), &format!("{h}/Documents"), &format!("{h}/.ssh"), &format!("{h}/Library/Caches"),
              &format!("{h}/Library/../.ssh"), &format!("{h}/Library/Keychains/login.keychain-db"), "relative/path"] {
        assert!(safe(p, &data).is_err(), "{p} must be refused");
    }
    let t = home().join(format!(".hunt-safe-test-{}", std::process::id()));
    fs::create_dir_all(t.join("real/inner")).unwrap();
    std::os::unix::fs::symlink(t.join("real"), t.join("link")).unwrap();
    assert!(safe(&t.join("real/inner").to_string_lossy(), &data).is_ok());
    assert!(safe(&t.join("link/inner").to_string_lossy(), &data).is_err(), "a symlinked folder on the way is refused");
    assert!(safe(&t.join("real").to_string_lossy(), &t).is_err(), "Hunt's own data is refused");
    fs::remove_dir_all(&t).unwrap();
}

#[test]
fn weekly_takes_picked_download_caches_only() {
    let it = |id: &str, group, pick, blocked: Option<&str>| Item { id: id.into(), group, title: id.into(), path: None, size: 1, shared: 0, how: How::Delete,
        after: String::new(), pick, age: None, blocked: blocked.map(String::from) };
    let items = [it("cache:npm", "caches", true, None), it("cache:go", "caches", false, None), it("cache:jetbrains", "caches", true, None), it("cache:brew", "caches", true, None),
        it("appcache:Slack", "apps", true, None), it("x:builds", "builds", true, None), it("cache:yarn", "caches", true, Some("Quit Yarn first"))];
    assert_eq!(weekly(&items).map(|i| i.id.as_str()).collect::<Vec<_>>(), ["cache:npm"]);
}

#[test]
fn low_disk_banner_once_until_there_is_room_again() {
    assert_eq!(low_now(10.0, 15.0, false), Some(true));
    assert_eq!(low_now(9.0, 15.0, true), None, "once");
    assert_eq!(low_now(16.0, 15.0, true), None, "not on a wobble over the line");
    assert_eq!(low_now(19.0, 15.0, true), Some(false));
    assert_eq!(low_now(20.0, 15.0, false), None);
}

#[test]
fn volume_list_skips_what_macos_keeps_to_itself() {
    let (local, hide, ro) = (libc::MNT_LOCAL as u32, libc::MNT_DONTBROWSE as u32, libc::MNT_RDONLY as u32);
    let m = |path: &str, fs: &str, flags| Mount { path: path.into(), fs: fs.into(), flags };
    let all = [m("/", "apfs", local), m("/System/Volumes/Data", "apfs", local | hide), m("/System/Volumes/VM", "apfs", local | hide),
        m("/System/Volumes/Preboot", "apfs", local), m("/System/Volumes/Update", "apfs", local), m("/Volumes/Recovery", "apfs", local | hide),
        m("/dev", "devfs", local | hide), m("/System/Volumes/Data/home", "autofs", 0), m("/Volumes/Backup", "apfs", local),
        m("/Volumes/USB", "msdos", local), m("/Users/me/OrbStack", "nfs", 0), m("/Volumes/Prizm", "apfs", local | ro),
        m("/Volumes/dmg.AbC123", "apfs", local | ro | hide), m("/private/var/run/com.apple.security.cryptexd/mnt/x", "apfs", local | ro),
        m("/Library/Developer/CoreSimulator/Volumes/iOS", "apfs", local | ro | hide), m("/Volumes/NTFS", "ntfs", local | ro),
        m("/Users/me/Library/Developer/CoreDevice/DeviceFS", "devicefs", local | hide)];
    assert!(browsable(&m("/", "apfs", local | ro)), "the sealed startup disk is read-only too");
    let kept: Vec<&str> = all.iter().filter(|x| browsable(x)).map(|x| x.path.as_str()).collect();
    assert_eq!(kept, ["/", "/Volumes/Backup", "/Volumes/USB", "/Users/me/OrbStack", "/Volumes/Prizm", "/Volumes/NTFS"], "read-only images and NFS stay, nobrowse and cryptexes go");
    // the picker: nobrowse physical disks under /Volumes come back; images, Time Machine and nobrowse network mounts never do
    let (none, usb, image) = (Device::default(), Device::from_da("", "USB", Some(false)), Device::from_da("Disk Image", "", Some(false)));
    assert!(Device::from_da("", "Virtual Interface", Some(false)).image && Device::from_da("", "Disk Image", None).image);
    assert!(Device::from_da("", "PCI-Express", Some(false)).external, "a Thunderbolt NVMe enclosure is external");
    assert!(!Device::from_da("", "SATA", Some(true)).external && !Device::from_da("", "USB", None).external);
    assert!(!listed(&m("/Volumes/Work", "apfs", local), "/dev/disk7s1", image), "a writable dmg or sparsebundle is an image");
    assert!(!candidate(&m("/System/Volumes/Data", "apfs", local), ""), "never asked outside /Volumes");
    let dev = |x: &Mount| if x.path == "/Volumes/Prizm" || x.path.starts_with("/Volumes/dmg.") { image } else { none };
    let picked: Vec<&str> = all.iter().filter(|x| listed(x, "", dev(x))).map(|x| x.path.as_str()).collect();
    assert_eq!(picked, ["/", "/Volumes/Backup", "/Volumes/USB", "/Users/me/OrbStack", "/Volumes/NTFS"]);
    assert!(listed(&m("/Volumes/Card", "exfat", local | hide), "/dev/disk5s1", usb), "a nobrowse USB disk shows");
    assert!(!listed(&m("/Volumes/Card", "exfat", local | hide), "/dev/disk5s1", Device::from_da("", "SATA", Some(true))), "a nobrowse internal disk doesn't");
    assert!(!listed(&m("/Volumes/Share", "smbfs", hide), "//nas/share", usb), "nobrowse network never");
    assert!(!listed(&m("/Volumes/.timemachine/x/2024.backup", "apfs", local), "/dev/disk6s1", usb));
    assert!(!listed(&m("/Volumes/Backups of Mac", "apfs", local), "com.apple.TimeMachine.2024@/dev/disk6s1", usb));
    assert!(!Da::default().device("/dev/no-such-disk").image);
    assert_eq!(vol_of(&json!({ "volume": "/" })), "");
    assert_eq!(vol_of(&json!({})), "");
    assert_eq!(host_of("/").unwrap().path, "/");
    assert_eq!(host_of("/usr/bin").unwrap().path, "/", "a folder lives on the disk mounted above it");
    assert!(host_of("/System/Volumes/Data/Users").unwrap().path.starts_with("/System/Volumes/Data"));
}

#[test]
fn another_disk_maps_from_its_mount_path_only() {
    let t = std::env::temp_dir().join(format!("hunt-vol-{}", std::process::id()));
    let _ = fs::remove_dir_all(&t);
    fs::create_dir_all(t.join("Photos/2024")).unwrap();
    fs::write(t.join("Photos/2024/a.jpg"), vec![1u8; 1 << 20]).unwrap();
    let root = t.canonicalize().unwrap().to_string_lossy().into_owned();
    let s = Storage::default();
    fs::write(t.join("big.iso"), vec![1u8; 1 << 20]).unwrap();
    let tree = |vol: &str, at: &str, depth| s.vol_map(vol).map(|t| view(&t, if at == "/" { 0 } else { t.find(at).unwrap() }, depth));
    assert!(s.vol_map(&root).is_none(), "nothing before a scan");
    s.scan_volume(&root);
    let v = tree(&root, "/", 4).unwrap();
    assert_eq!(v["path"], root.as_str());
    assert!(v["kids"].as_array().unwrap().iter().any(|k| k["n"] == "Photos"));
    assert!(s.vol_map(&root).unwrap().size(&format!("{root}/big.iso")).is_some(), "a big file can be revealed, not just folders");
    assert!(v["s"].as_u64().unwrap() >= 1 << 20);
    assert_eq!(tree(&root, &format!("{root}/Photos"), 2).unwrap()["kids"][0]["n"], "2024");
    assert!(s.vol_map("/Volumes/Other").is_none(), "another disk's map is never served for this one");
    s.scan_volume(&root); // a rescan replaces the map with the new one
    assert!(s.vol_map(&root).is_some());
    // unused for a while: let go
    s.vol_let_go(now_ms() + 1);
    assert!(s.vol_map(&root).is_none());
    s.scan_volume(&root);
    assert_eq!(s.vol_json()["scan"]["running"], false);
    // a scan under way: the same disk is a no-op, another one a clear error, and a Stop right away holds
    assert_eq!(s.begin_volume(&root, &root), Ok(true));
    assert_eq!(s.begin_volume(&root, &root), Ok(false));
    assert!(s.begin_volume("/Volumes/Other", "/Volumes/Other").is_err());
    s.vprog.stop.store(true, Ordering::Relaxed);
    s.walk_volume(&root);
    assert!(s.vol_map(&root).is_some(), "a stopped rescan keeps the last map");
    s.vol.lock().unwrap().used = 0;
    s.scan_volume(&root);
    assert!(s.vol.lock().unwrap().used > 0, "a finished scan counts as looked at");
    assert!(s.st.lock().unwrap().tree.is_none(), "the startup disk's map is untouched");
    // the disk goes away mid-scan: no map kept
    fs::remove_dir_all(&t).unwrap();
    s.scan_volume(&root);
    assert!(s.vol_map(&root).is_none());
}

#[test]
fn docker_sizes() {
    assert_eq!(docker_size("1.5GB"), 1_500_000_000);
    assert_eq!(docker_size("512kB"), 512_000);
    assert_eq!(docker_size("0B"), 0);
}
