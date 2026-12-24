//! Lists installed apps and duplicate files and handles their removal.
use super::cleanup::{log, movable};
use super::remove::{safe, trash};
use super::state::Storage;
use super::volumes::full_disk_access;
use crate::sources::{dupes, uninstall};
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, home, now_ms, run};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use std::sync::Mutex;
use std::sync::atomic::Ordering;

/// The pid of an app that's open right now, by bundle id
async fn open_pid(c: &Ctx, bid: &str) -> Option<Value> {
    c.sources.poll(c, "apps").await;
    c.sources.apps.last().into_iter().find(|a| a.str_of("bundleId") == bid).map(|a| a["pid"].clone())
}

/// Every app open right now, macOS's own included
pub(super) async fn running(c: &Ctx) -> Vec<(String, String)> {
    c.sources.poll(c, "apps").await;
    c.sources.apps.last().iter().map(|a| (a.str_of("name").to_string(), a.str_of("bundleId").to_string())).collect()
}

impl Storage {
    pub(super) async fn app_open(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let bid = self.apps.lock().unwrap().0.iter().find(|a| a.id == p.str_of("id")).map(|a| a.bid.clone()).ok_or_else(|| ApiErr::gone("List the apps again"))?;
        Ok(json!({ "pid": open_pid(c, &bid).await }))
    }

    pub(super) async fn duplicates(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        if p["start"] == true { self.tree(c).await; self.find_dupes()?; }
        let (running, at, groups) = &*self.dupes.lock().unwrap();
        Ok(json!({ "running": running, "at": at, "done": self.dprog.done.load(Ordering::Relaxed), "total": self.dprog.total.load(Ordering::Relaxed),
            "groups": groups.iter().map(|g| json!({ "id": g.id, "size": g.size, "files": g.files.iter().map(|f| json!({ "path": f.0, "mtime": f.1, "shared": f.2, "size": f.3 })).collect::<Vec<_>>() })).collect::<Vec<_>>() }))
    }

    pub(super) async fn reveal_duplicate(&self, p: &Value) -> ApiResult<Value> {
        let path = p.str_of("path");
        if !self.dupes.lock().unwrap().2.iter().any(|g| g.files.iter().any(|f| f.0 == path)) { return Err(ApiErr::gone("Find duplicates again")); }
        if !Path::new(path).exists() { return Err(ApiErr::gone("It's gone")); }
        run("/usr/bin/open", &["-R", path], Duration::from_secs(10)).await;
        Ok(json!({}))
    }

    /// every copy side by side in Quick Look (arrows or the grid button flip between them)
    pub(super) fn preview_duplicates(&self, p: &Value) -> ApiResult<Value> {
        let paths: Vec<String> = self.dupes.lock().unwrap().2.iter().find(|g| g.id == p.str_of("id")).map(|g| g.files.iter().map(|f| f.0.clone()).filter(|f| Path::new(f).exists()).collect()).ok_or_else(|| ApiErr::gone("Find duplicates again"))?;
        quick_look(&paths)
    }

    /// Quick Look on one file of the largest files list
    pub(super) async fn look(&self, c: &Ctx, p: crate::sources::action_body::TrashSelection) -> ApiResult<Value> {
        let path = self.listed_file(c, &p.path).await.ok_or_else(|| ApiErr::gone("It's gone, or not on this Mac"))?;
        quick_look(&[path])
    }

    /// Every installed app, its size, last use and leftovers (sized), apps you have open marked
    pub(super) async fn apps(&self, c: &Ctx) -> ApiResult<Value> {
        c.sources.poll(c, "apps").await;
        let open = c.sources.apps.last();
        let sizes = std::mem::take(&mut self.apps.lock().unwrap().1);
        let (list, sizes, out) = tokio::task::spawn_blocking(move || {
            let mut sizes = sizes;
            let list: Vec<uninstall::App> = uninstall::bundles(&uninstall::app_dirs()).iter().filter_map(|p| uninstall::info(p))
                .filter(|a| !matches!(a.bid.as_str(), "com.hunt.desktop" | crate::migration::OLD_ID)).collect();
            let used = uninstall::last_used(&list.iter().map(|a| a.path.clone()).collect::<Vec<_>>());
            let lib = uninstall::library();
            let sandbox = full_disk_access();
            let out: Vec<Value> = list.iter().map(|a| {
                let mt = uninstall::changed(Path::new(&a.path));
                let size = match sizes.get(&a.path) { Some((m, s)) if *m == mt => *s, _ => { let s = uninstall::size(Path::new(&a.path)); sizes.insert(a.path.clone(), (mt, s)); s } };
                let others: Vec<uninstall::App> = list.iter().filter(|o| o.path != a.path).cloned().collect();
                let left: Vec<Value> = lib.as_ref().map(|lib| uninstall::leftovers(lib, a, &others, sandbox)).unwrap_or_default().iter().map(|l| uninstall::left_json(l, uninstall::size(&l.path))).collect();
                json!({ "id": a.id, "path": a.path, "name": a.name, "bid": a.bid, "version": a.version, "icon": a.icon.is_some(), "size": size, "admin": uninstall::needs_admin(Path::new(&a.path)), "protected": uninstall::protected(Path::new(&a.path)),
                        "used": used.get(&a.path), "left": left })
            }).collect();
            (list, sizes, out)
        }).await.map_err(|e| ApiErr::new(500, e.to_string()))?;
        let out: Vec<Value> = out.into_iter().map(|mut a| { a["pid"] = open.iter().find(|x| x.str_of("bundleId") == a.str_of("bid")).map(|x| x["pid"].clone()).unwrap_or(Value::Null); a }).collect();
        *self.apps.lock().unwrap() = (list, sizes);
        Ok(json!({ "apps": out, "sandbox": full_disk_access() }))
    }

    /// A group's first copy still there, for its thumbnail
    pub fn dupe_file(&self, id: &str) -> Option<String> {
        self.dupes.lock().unwrap().2.iter().find(|g| g.id == id)?.files.iter().map(|f| f.0.clone()).find(|f| Path::new(f).is_file())
    }

    pub fn app_icon(&self, id: &str) -> Option<String> {
        self.apps.lock().unwrap().0.iter().find(|a| a.id == id).and_then(|a| a.icon.clone())
    }

    /// The app to the Trash first (if macOS won't, nothing else is touched), then each picked
    /// leftover that is still one of its leftovers right now
    pub(super) async fn uninstall(&self, c: &Ctx, p: crate::sources::action_body::UninstallSelection) -> ApiResult<Value> {
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        let (id, keep, picks) = (p.id, p.keep_app, p.picks);
        let (app, others) = tokio::task::spawn_blocking(move || {
            let list: Vec<uninstall::App> = uninstall::bundles(&uninstall::app_dirs()).iter().filter_map(|p| uninstall::info(p)).collect();
            let app = list.iter().find(|a| a.id == id && !matches!(a.bid.as_str(), "com.hunt.desktop" | crate::migration::OLD_ID)).cloned();
            (app, list)
        }).await.map_err(|e| ApiErr::new(500, e.to_string()))?;
        let app = app.ok_or_else(|| ApiErr::gone("That app isn't installed any more"))?;
        if !keep && uninstall::protected(Path::new(&app.path)) { return Err(ApiErr::bad(format!("macOS protects {}: it can't be removed", app.name))); }
        if open_pid(c, &app.bid).await.is_some() { return Err(ApiErr::bad(format!("Quit {} first", app.name))); }
        let others: Vec<uninstall::App> = others.into_iter().filter(|o| o.path != app.path).collect();
        if !keep { super::volumes::mounted_inside(Path::new(&app.path)).map_err(ApiErr::bad)?; }
        let path = app.path.clone();
        // walking and moving take seconds for a big app: off the async workers
        let out = tokio::task::spawn_blocking(move || -> ApiResult<Value> {
            let c = crate::state::ctx();
            let now = uninstall::library().map(|lib| uninstall::leftovers(&lib, &app, &others, full_disk_access())).unwrap_or_default();
            let size = if keep { 0 } else { uninstall::size(Path::new(&app.path)) };
            if !keep {
            // an app owned by another user (App Store, system installs): Finder moves it and asks for your password
            let to = trash(Path::new(&app.path)).or_else(|e| if uninstall::needs_admin(Path::new(&app.path)) {
                uninstall::finder_trash(Path::new(&app.path)).map(|_| "Trash, via Finder".to_string())
            } else { Err(e) }).map_err(|e| ApiErr::bad(if e == "Cancelled" { "Left where it was: the password was cancelled".to_string() } else { format!("{e}. Drag it to the Trash in Finder instead") }))?;
            log(c, json!({ "do": "uninstall", "path": app.path, "bid": app.bid, "size": size, "to": to }));
            }
            let (mut moved, mut failed) = (vec![], vec![]);
            for l in now.iter().filter(|l| picks.iter().any(|x| Path::new(x) == l.path)) {
                let path = l.path.to_string_lossy().into_owned();
                let s = uninstall::size(&l.path);
                match safe(&path, &c.data).and_then(|p| trash(&p)) {
                    Ok(to) => { log(c, json!({ "do": "trash", "path": path, "size": s, "to": to, "of": app.bid })); moved.push(json!({ "path": path, "size": s })); }
                    Err(e) => failed.push(json!({ "path": path, "error": e })),
                }
            }
            Ok(json!({ "size": size, "moved": moved, "failed": failed }))
        }).await.map_err(|e| ApiErr::new(500, e.to_string()))??;
        if !keep { self.apps.lock().unwrap().0.retain(|a| a.path != path); }
        Ok(out)
    }

    /// Off the async workers: reads every candidate's bytes
    fn find_dupes(&self) -> ApiResult<()> {
        let tree = self.st.lock().unwrap().tree.clone().ok_or_else(|| ApiErr::gone("Scan the map first"))?;
        if std::mem::replace(&mut self.dupes.lock().unwrap().0, true) { return Ok(()); }
        self.dprog.done.store(0, Ordering::Relaxed);
        self.dprog.total.store(0, Ordering::Relaxed);
        let prog = self.dprog.clone();
        tokio::task::spawn_blocking(move || {
            // a panic still ends the run, so "Comparing" never sticks
            let groups = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dupes::find(dupes::candidates(&tree, &home().to_string_lossy()), &prog))).unwrap_or_default();
            let c = crate::state::ctx();
            *c.sources.storage.dupes.lock().unwrap() = (false, now_ms(), groups);
        });
        Ok(())
    }

    /// Picked copies to the Trash. Never a group's last copy, and only while the copy kept and the
    /// one going still hold the bytes the search found (a file edited since isn't a duplicate)
    pub(super) async fn trash_dupes(&self, c: &Ctx, p: crate::sources::action_body::DuplicateSelection) -> ApiResult<Value> {
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        let _map = self.hold(c).await;
        let picks = p.paths;
        let groups = self.dupes.lock().unwrap().2.clone();
        let out = tokio::task::spawn_blocking(move || {
            // one run at a time: two at once could each count the other's pick as the copy kept
            static ONE: Mutex<()> = Mutex::new(());
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let c = crate::state::ctx();
            // the copy that stays still hashes as found; the one going matches it byte for byte
            let same = |f: &str, g: &dupes::Group| std::fs::symlink_metadata(f).is_ok_and(|m| m.is_file() && m.len() == g.size)
                && dupes::hash(Path::new(f), u64::MAX).is_some_and(|h| h[..8].iter().map(|b| format!("{b:02x}")).collect::<String>() == g.id);
            let twin = |f: &str, k: &str, g: &dupes::Group| std::fs::symlink_metadata(f).is_ok_and(|m| m.is_file() && m.len() == g.size) && dupes::same_bytes(Path::new(f), Path::new(k));
            let (mut moved, mut failed) = (vec![], vec![]);
            for path in &picks {
                let Some(g) = groups.iter().find(|g| g.files.iter().any(|f| &f.0 == path)) else { failed.push(json!({ "path": path, "error": "Not in the last search" })); continue };
                // a folder swapped for a link since the search can make the two paths one file
                let file = |f: &str| std::fs::symlink_metadata(f).ok().map(|m| (std::os::unix::fs::MetadataExt::dev(&m), std::os::unix::fs::MetadataExt::ino(&m)));
                let keep = g.files.iter().find(|f| !picks.contains(&f.0) && file(&f.0) != file(path) && same(&f.0, g));
                // another name or clone of it would keep its blocks: trashing it frees nothing
                let shared = g.files.iter().any(|f| &f.0 == path && f.2) || std::fs::symlink_metadata(path).is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) > 1)
                    || crate::walk::shared_clone(path).is_some();
                let r = if shared { Err("Another copy shares its space on disk, so trashing it frees nothing".to_string()) }
                    else if keep.is_none() { Err("Its other copies are gone or changed: this is the last one".to_string()) }
                    else if !twin(path, &keep.unwrap().0, g) { Err("Not the same bytes as the copy that stays: it changed since the search".to_string()) }
                    else { movable(path, &c.data).map_err(|e| e.msg).and_then(|p| trash(&p)) };
                let size = g.files.iter().find(|f| &f.0 == path).map_or(0, |f| f.3);
                match r {
                    Ok(to) => { log(c, json!({ "do": "trash", "path": path, "size": size, "to": to, "of": "duplicate", "kept": keep.map(|k| &k.0) })); moved.push(json!({ "path": path, "size": size })); }
                    Err(e) => failed.push(json!({ "path": path, "error": e })),
                }
            }
            (moved, failed)
        }).await.map_err(|e| ApiErr::new(500, e.to_string()))?;
        let gone: Vec<&str> = out.0.iter().filter_map(|m| m["path"].as_str()).collect();
        {
            let mut d = self.dupes.lock().unwrap();
            for g in d.2.iter_mut() { g.files.retain(|f| !gone.contains(&f.0.as_str())); }
            d.2.retain(|g| g.files.len() > 1);
        }
        for m in &out.0 { self.forget(m["path"].as_str().unwrap_or_default(), m["size"].as_u64().unwrap_or(0)); }
        Ok(json!({ "moved": out.0, "failed": out.1 }))
    }
}

// one panel at a time: a new Preview closes the last; each is reaped when it closes
pub(super) fn quick_look(paths: &[String]) -> ApiResult<Value> {
    static LOOK: Mutex<Option<tokio::sync::oneshot::Sender<()>>> = Mutex::new(None);
    let mut child = tokio::process::Command::new("/usr/bin/qlmanage").arg("-p").args(paths)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map_err(|e| ApiErr::new(500, e.to_string()))?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    drop(LOOK.lock().unwrap_or_else(|e| e.into_inner()).replace(tx)); // the last one's rx fires: it closes
    tokio::spawn(async move { tokio::select! { _ = child.wait() => {}, _ = rx => { let _ = child.kill().await; } } });
    Ok(json!({}))
}
