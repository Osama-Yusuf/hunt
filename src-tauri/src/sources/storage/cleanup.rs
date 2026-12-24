//! Runs cleanup operations and accounts for recovered bytes in the storage log.
use crate::sources::action_body::{CleanStep, ThinningRequest, TrashSelection};
use super::applications::running;
use super::findings::{How, cache_folder, docker_size, open_app};
use super::hidden::Snapshots;
use super::remove::{delete_around, histories, project_still_there, safe, trash};
use super::state::Storage;
use super::tool;
use super::volumes::free_bytes;
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, find_bin, now_ms, run};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub(super) const LOG: &str = "storage-log.jsonl";

/// What the bin and Duplicates may take: `safe`, and never a file or a folder out of an app, a photo library or a project
pub(super) fn movable(path: &str, data: &Path) -> ApiResult<PathBuf> {
    match super::large::locked(path, data) { Some(why) => Err(ApiErr::bad(why)), None => Ok(path.into()) }
}

impl Storage {
    /// the bin asks before it takes something: the same rules a trash runs by, nothing moved
    pub(super) async fn check_trash(&self, c: &Ctx, p: TrashSelection) -> ApiResult<Value> {
        let path = p.path;
        if !self.tree(c).await.is_some_and(|t| t.size(&path).is_some()) { return Err(ApiErr::gone("That isn't in the last scan")); }
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        movable(&path, &c.data)?;
        Ok(json!({ "size": self.size_of(&path) }))
    }

    pub(super) async fn trash_or_reveal(&self, c: &Ctx, name: &str, p: TrashSelection) -> ApiResult<Value> {
        let path = p.path;
        if name == "trash" && !matches!(p.volume.as_str(), "" | "/") { return Err(ApiErr::bad("Only on the startup disk")); }
        let known = self.map_for(c, &p.volume).await.is_some_and(|t| t.size(&path).is_some());
        if !known { return Err(ApiErr::gone("That isn't in the last scan")); }
        if name == "reveal" {
            if !Path::new(&path).exists() { return Err(ApiErr::gone("It's gone")); }
            run("/usr/bin/open", &["-R", &path], Duration::from_secs(10)).await;
            return Ok(json!({}));
        }
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        let _map = self.hold(c).await;
        let p = movable(&path, &c.data)?;
        let size = self.size_of(&path);
        let to = trash(&p).map_err(|e| ApiErr::new(500, e))?;
        log(c, json!({ "do": "trash", "path": path, "size": size, "to": to }));
        self.forget(&path, size);
        Ok(json!({ "size": size }))
    }

    pub(super) async fn thin_snapshots(&self, c: &Ctx, p: ThinningRequest) -> ApiResult<Value> {
        const BYTES: u64 = 1_000_000_000;
        if c.demo || cfg!(test) || crate::migration::var_os("HUNT_STORAGE_ROOT").is_some() {
            return Err(ApiErr::bad("Snapshot thinning is unavailable on this disk"));
        }
        if p.confirmed != Some(true) || p.bytes != Some(BYTES) {
            return Err(ApiErr::bad("Confirm the amount to request first"));
        }
        let _lock = self.snapshot_lock.try_lock().map_err(|_| ApiErr::bad("A snapshot operation is already running"))?;
        if self.st.lock().unwrap().snapshots.count.unwrap_or(0) == 0 {
            return Err(ApiErr::gone("No Time Machine snapshots in the scan"));
        }
        let result = run_thinning(c, run("/usr/bin/tmutil", &["thinlocalsnapshots", "/", &BYTES.to_string(), "4"], Duration::from_secs(120)), free_bytes).await;
        let snapshots = Snapshots::read().await;
        let mut st = self.st.lock().unwrap();
        st.snapshots = snapshots;
        st.disk = None;
        result
    }

    pub(super) async fn run_step(&self, c: &Ctx, request: CleanStep) -> ApiResult<Value> {
        self.run(c, &request.id, &request.step).await
    }

    pub(super) fn stop_step(&self, request: CleanStep) -> ApiResult<Value> {
        Ok(json!({ "active": self.tools.stop(&request.step) }))
    }

    pub(super) async fn run(&self, c: &Ctx, id: &str, step: &str) -> ApiResult<Value> {
        let result = self.clean_item(c, id, step, free_bytes).await;
        match &result {
            Err(e) => log(c, json!({ "do": id, "status": "failed", "error": e.msg })),
            Ok(r) if r["stopped"] == true => log(c, json!({ "do": id, "status": "stopped" })),
            _ => {}
        }
        result
    }

    pub(super) async fn clean_item(&self, c: &Ctx, id: &str, step: &str, mut available: impl FnMut() -> Option<u64>) -> ApiResult<Value> {
        let _map = self.hold(c).await; // a clean takes its folder off the map, which must be here to save it
        let item = self.st.lock().unwrap().items.iter().find(|i| i.id == id).cloned().ok_or_else(|| ApiErr::gone("That isn't in the list any more"))?;
        if let Some(b) = &item.blocked { return Err(ApiErr::bad(b.clone())); }
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        // the app may have opened since the scan
        if let Some(folder) = cache_folder(id) { if let Some(b) = open_app(folder, &running(c).await) { return Err(ApiErr::bad(b)); } }
        let _clean = self.cleans.start();
        let finished = self.thinnings.finishes.load(Ordering::SeqCst);
        let before = available();
        let mut gone: Vec<PathBuf> = item.path.iter().map(PathBuf::from).collect();
        let measured = match &item.how {
            How::Command(argv) => {
                let bin = find_bin(&argv[0]).ok_or_else(|| ApiErr::gone(format!("Hunt couldn't find {} on its PATH", argv[0])))?;
                match self.tools.run(&bin, argv, step, tool::OVERALL_LIMIT).await? {
                    tool::Outcome::Completed { reclaimed } => reclaimed,
                    tool::Outcome::NeverStarted => return Ok(json!({ "stopped": true })),
                    tool::Outcome::TimedOut(reason) => {
                        self.mark_for_rescan(&c.data, id)?;
                        return Err(ApiErr::new(500, reason));
                    }
                    tool::Outcome::Stopped => {
                        self.mark_for_rescan(&c.data, id)?;
                        return Ok(json!({ "stopped": true }));
                    }
                }
            }
            How::Delete | How::Trash => {
                let path = item.path.clone().unwrap_or_default();
                let p = safe(&path, &c.data).map_err(ApiErr::bad)?;
                // the folder must still be what the list described: a build folder still sits in its project
                if item.group == "builds" && !project_still_there(&p) { return Err(ApiErr::gone("Its project changed; scan again")); }
                if item.how == How::Trash { trash(&p).map_err(|e| ApiErr::new(500, e))?; Some(0) } // nothing until the Trash is emptied
                else {
                    // what it holds now, which may not be what the scan saw; the disk's free space moves with everything else running
                    let history = cache_folder(id).is_some();
                    let (went, held) = tokio::task::spawn_blocking(move || {
                        use crate::sources::uninstall::size;
                        let mut went = vec![];
                        let held = if history { histories(&p) } else { Ok(vec![]) }.and_then(|kept| {
                            let held = size(&p).saturating_sub(kept.iter().map(|k| size(k)).sum());
                            delete_around(&p, &kept, &mut went).map(|()| held)
                        });
                        (went, held)
                    }).await.unwrap_or_else(|e| (vec![], Err(std::io::Error::other(e))));
                    gone = went;
                    match held {
                        Ok(held) => Some(held.saturating_sub(item.shared)),
                        // what went before it stopped is off the map all the same
                        Err(e) => { for p in &gone { let p = p.to_string_lossy(); self.forget(&p, self.size_of(&p)); } return Err(ApiErr::new(500, format!("Couldn't delete it: {e}"))); }
                    }
                }
            }
        };
        let after = available();
        let (docker, command) = (id.starts_with("docker:"), matches!(item.how, How::Command(_)));
        let unattributed = command && !docker && self.thinnings.starts.load(Ordering::SeqCst) != finished;
        let freed = if docker || !command { measured.unwrap_or(item.size) }
            else if unattributed { 0 } else { recovered_bytes(before, after) };
        let how = match item.how { How::Delete => "delete", How::Trash => "trash", How::Command(_) => "command" };
        let size = if item.how == How::Delete { freed } else { item.size };
        log(c, json!({ "do": id, "title": item.title, "size": size, "freed": freed, "unattributed": unattributed, "how": how, "status": "done" }));
        for p in &gone { let p = p.to_string_lossy(); self.forget(&p, if item.path.as_deref() == Some(&*p) { item.size } else { self.size_of(&p) }); }
        self.st.lock().unwrap().items.retain(|i| i.id != id);
        Ok(json!({ "freed": freed, "size": size }))
    }
}

pub(super) fn docker_reclaimed(line: &[u8]) -> Option<u64> {
    let size = line.strip_prefix(b"Total reclaimed space:").or_else(|| line.strip_prefix(b"Total:\t"))?;
    Some(docker_size(std::str::from_utf8(size).ok()?.trim()))
}

/// Every clean that freed space, as [when, bytes], and when this session began. Trash doesn't count:
/// the space comes back only when the Trash is emptied.
pub(super) fn freed_log(c: &Ctx, since: i64) -> Value {
    let text = std::fs::read_to_string(c.data.join(LOG)).unwrap_or_default();
    let log: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["status"] != "failed" && v["status"] != "stopped" && v["do"] != "trash" && v["how"] != "trash" && v["do"] != "xcode:xcarchives" && v["t"].is_i64())
        .map(|v| {
            let freed = v["freed"].as_u64().unwrap_or(0);
            let size = v["size"].as_u64().unwrap_or(0);
            let bytes = if v["how"] == "command" && v["freed"].is_u64() {
                freed
            } else { freed.max(size) };
            json!([v["t"], bytes])
        }).collect();
    json!({ "since": since, "log": log })
}

pub(super) fn log(c: &Ctx, mut v: Value) {
    use std::io::Write;
    v["t"] = json!(now_ms());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(c.data.join(LOG)) { let _ = f.write_all(format!("{v}\n").as_bytes()); }
}

fn recovered_bytes(before: Option<u64>, after: Option<u64>) -> u64 {
    before.zip(after).map_or(0, |(b, a)| a.saturating_sub(b))
}

pub(super) async fn run_thinning(c: &Ctx, command: impl Future<Output = crate::util::Out>, mut available: impl FnMut() -> Option<u64>) -> ApiResult<Value> {
    let storage = &c.sources.storage;
    let _thinning = storage.thinnings.start();
    let finished = storage.cleans.finishes.load(Ordering::SeqCst);
    let before = available();
    let out = command.await;
    let after = available();
    let uncontested = storage.cleans.starts.load(Ordering::SeqCst) == finished;
    let freed = if uncontested { recovered_bytes(before, after) } else { 0 };
    if out.code != 0 {
        let message = if out.stderr.trim().is_empty() { out.stdout.trim() } else { out.stderr.trim() };
        let err = ApiErr::bad(format!("Time Machine could not thin snapshots (exit {}): {message}", out.code));
        log(c, json!({ "do": "thinSnapshots", "status": "failed", "error": err.msg }));
        return Err(err);
    }
    log(c, json!({ "do": "thinSnapshots", "how": "command", "status": "done", "freed": freed, "unattributed": !uncontested }));
    Ok(json!({ "freed": freed }))
}
