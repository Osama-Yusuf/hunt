//! Compresses media from the largest files list. The work is done by native/hunt-media.swift with
//! macOS's own encoders, or by an ffmpeg you have for video macOS can't open (MKV, WebM, AVI).
//! A result is made in Hunt's data folder, checked against the original, then put beside it. The
//! original only ever moves to the Trash, and only when you choose Replace.
use super::large::{dataless, package};
use super::remove::{rename_exclusive, safe, trash};
use super::state::Storage;
use super::volumes::free_bytes;
use crate::sources::action_body::{CompressChoice, CompressRequest, CompressTry};
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult, Get, find_bin, now_ms, run, search_path, secs};
use crate::walk::{Kind, shared_clone};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
use tokio::sync::watch;

pub const PRESETS: [&str; 4] = ["same", "smaller", "smallest", "share"];
/// Less than this isn't worth a second generation of loss
const WORTH: f64 = 0.10;

/// Samples take turns: four at once would each take four times as long
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
pub(super) struct Compress {
    jobs: Mutex<Vec<Job>>,
    next: AtomicU64,
    /// one worker takes jobs in turn: the Mac has one media engine
    working: Mutex<bool>,
    /// samples being made, by the sheet that asked: a Stop ends them all
    tries: Mutex<HashMap<String, watch::Sender<bool>>>,
}

/// The file as it was when chosen: a replace or a finish acts only on that same file
#[derive(Clone, PartialEq)]
struct Sig { dev: u64, ino: u64, len: u64, mtime: (i64, i64) }
impl Sig {
    fn of(p: &Path) -> Option<Sig> {
        let m = std::fs::symlink_metadata(p).ok().filter(|m| m.is_file())?;
        Some(Sig { dev: m.dev(), ino: m.ino(), len: m.len(), mtime: (m.mtime(), m.mtime_nsec()) })
    }
}

#[derive(Clone)]
struct Job {
    id: u64, path: PathBuf, sig: Sig, preset: String, estimate: u64,
    /// waiting, working, checking, done, then kept or replaced; or skipped, failed, cancelled
    state: &'static str,
    progress: f64, started: i64,
    out: Option<(PathBuf, Sig)>,
    lost: Vec<String>, note: String,
    /// once replaced: what emptying the Trash gives back
    freed: u64,
    stop: watch::Sender<bool>,
}
impl Job {
    fn json(&self) -> Value {
        let took = (now_ms() - self.started) as f64;
        json!({ "id": self.id, "path": self.path, "name": self.path.file_name().map(|n| n.to_string_lossy()), "preset": self.preset, "state": self.state, "progress": self.progress, "size": self.sig.len,
            "left": (self.state == "working" && self.progress > 0.03).then(|| (took / self.progress * (1.0 - self.progress)) as i64 / 1000),
            "out": self.out.as_ref().map(|o| &o.0), "made": self.out.as_ref().map(|o| o.1.len), "lost": self.lost, "note": self.note, "freed": self.freed })
    }
    fn over(&self) -> bool { !matches!(self.state, "waiting" | "working" | "checking") }
}

pub(super) enum Stop { Cancelled, Failed(String) }
impl From<String> for Stop { fn from(s: String) -> Self { Stop::Failed(s) } }
impl From<&str> for Stop { fn from(s: &str) -> Self { Stop::Failed(s.into()) } }

/// Comes back once `stop` turns true, or nobody is left to turn it: a cancel too
async fn stopped(stop: &mut watch::Receiver<bool>) { let _ = stop.wait_for(|s| *s).await; }

/// Runs a program in a process group of its own, a line at a time, until it ends or `stop` turns true
async fn stream(bin: &str, args: &[String], stop: &mut watch::Receiver<bool>, mut line: impl FnMut(&str)) -> Result<(), Stop> {
    let mut child = tokio::process::Command::new(bin).args(args).env("PATH", search_path()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .process_group(0).kill_on_drop(true).spawn().map_err(|e| format!("Couldn't start {}: {e}", bin.rsplit('/').next().unwrap_or(bin)))?;
    let group = child.id().unwrap_or(0) as i32;
    // whatever way this ends, nothing it started outlives it
    struct Group(i32);
    impl Drop for Group { fn drop(&mut self) { if self.0 > 0 { unsafe { libc::kill(-self.0, libc::SIGKILL); } } } }
    let mut guard = Group(group);
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut stderr = child.stderr.take().unwrap();
    // the last of what it complained about, read as it goes so a full pipe never blocks it
    let errors = tokio::spawn(async move {
        let (mut kept, mut buf) = (vec![], [0u8; 2048]);
        while let Ok(n) = stderr.read(&mut buf).await { if n == 0 { break; } kept.extend_from_slice(&buf[..n]); let cut = kept.len().saturating_sub(2048); kept.drain(..cut); }
        String::from_utf8_lossy(&kept).into_owned()
    });
    loop {
        tokio::select! {
            biased;
            _ = stopped(stop) => {
                // gone before the caller sweeps up, so it can't write one more file after
                unsafe { libc::kill(-group, libc::SIGKILL); }
                let _ = child.wait().await;
                guard.0 = 0;
                return Err(Stop::Cancelled);
            }
            l = lines.next_line() => match l { Ok(Some(l)) => line(&l), _ => break },
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    guard.0 = 0; // reaped: the number may be someone else's now
    if status.success() { return Ok(()); }
    let errors = errors.await.unwrap_or_default();
    Err(Stop::Failed(errors.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("It stopped without saying why").trim().chars().take(240).collect()))
}

fn helper(c: &Ctx) -> String { c.res.join("native/hunt-media").to_string_lossy().into_owned() }
fn s(v: impl ToString) -> String { v.to_string() }
fn ps(p: &Path) -> String { p.to_string_lossy().into_owned() }

/// hunt-media's answer: its last line, or the error it gave in one
async fn media(c: &Ctx, args: &[String], stop: &mut watch::Receiver<bool>, mut line: impl FnMut(&Value)) -> Result<Value, Stop> {
    let mut last = Value::Null;
    let r = stream(&helper(c), args, stop, |l| if let Ok(v) = serde_json::from_str::<Value>(l) { line(&v); last = v; }).await;
    match r {
        Err(Stop::Cancelled) => Err(Stop::Cancelled),
        _ if last["error"].is_string() => Err(last.str_of("error").into()),
        Err(_) => Err("macOS's encoder stopped on this file. The original is untouched".into()),
        Ok(()) => Ok(last),
    }
}

fn ext(p: &Path) -> String { p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default() }
/// what macOS has no reader for, and ffmpeg does
fn by_ffmpeg(p: &Path) -> bool { crate::walk::foreign(&p.to_string_lossy()) }

/// Why this file must be left as it is, before anything reads it
fn blocked(p: &Path, data: &Path) -> Option<String> {
    let path = p.to_string_lossy();
    if !matches!(Kind::of(&path), Kind::Video | Kind::Audio | Kind::Image) { return Some("Hunt compresses video, audio and pictures".into()); }
    if let Some(b) = package(&path) { return Some(format!("It's part of {b}, which expects this exact file")); }
    if let Err(e) = safe(&path, data) { return Some(e); }
    let Ok(m) = std::fs::symlink_metadata(p) else { return Some("It's gone".into()) };
    if !m.is_file() { return Some("It isn't a file".into()); }
    if dataless(&m) { return Some("It's in iCloud, not on this Mac".into()); }
    if m.nlink() > 1 { return Some("It has another name elsewhere (a hard link), so compressing it frees nothing".into()); }
    if shared_clone(&path).is_some() { return Some("Another copy shares its space, so compressing one frees nothing".into()); }
    None
}

fn in_use(p: &Path) -> bool {
    libproc::processes::pids_by_path(p, false, false).is_ok_and(|pids| pids.iter().any(|pid| *pid != std::process::id()))
}

fn folder(c: &Ctx) -> PathBuf { c.data.join("compress") }
/// Only its owner's: what is made inside shows a file that may be private
fn private_dir(p: &Path) -> std::io::Result<()> { use std::os::unix::fs::DirBuilderExt; std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p) }

/// Takes away what a crash or a quit left. A name starts with the pid of the Hunt that made it
pub(super) fn reclaim(data: &Path) {
    for e in std::fs::read_dir(data.join("compress")).into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_string_lossy().split('-').next().and_then(|p| p.parse::<i32>().ok()).filter(|p| *p > 0) else { continue };
        if pid == std::process::id() as i32 {
            // pictures of a sheet whose window went away without closing it
            let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > secs(3600)));
            if old && !e.file_name().to_string_lossy().contains("-job") { drop(Temp(e.path())); }
            continue;
        }
        if unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) { continue; }
        let _ = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
    }
}

/// Removes a folder of ours when it goes out of scope
struct Temp(PathBuf);
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

/// "Talk.mov" → "Talk (compressed).mov", then "Talk (compressed 2).mov"
fn beside(original: &Path, ext: &str, n: u32) -> PathBuf {
    let stem = original.file_stem().unwrap_or_default().to_string_lossy();
    original.with_file_name(format!("{stem} (compressed{}).{ext}", if n < 2 { String::new() } else { format!(" {n}") }))
}

/// The new file's extension: MKV holds everything these formats can, MP4 plays everywhere
async fn out_ext(c: &Ctx, p: &Path, preset: &str, stop: &mut watch::Receiver<bool>) -> Result<String, Stop> {
    let v = if by_ffmpeg(p) { ff::probe(p).await? } else { media(c, &[s("probe"), ps(p)], stop, |_| {}).await? };
    let v = &v["presets"][preset];
    if v["refuse"].is_string() { return Err(format!("skip:{}", v.str_of("refuse")).into()); }
    Ok(v.str_of("ext").to_string())
}

fn on_disk(p: &Path) -> u64 { std::fs::metadata(p).map(|m| m.blocks() * 512).unwrap_or(0) }
fn worth(was: u64, now: u64) -> bool { now as f64 <= was as f64 * (1.0 - WORTH) }

impl Storage {
    pub(super) fn compressing(&self) -> Value { json!(self.compress.jobs.lock().unwrap().iter().map(Job::json).collect::<Vec<_>>()) }

    /// What the file is and what each preset would do to it, warnings and all
    pub(super) async fn media_info(&self, c: &Ctx, path: &str) -> ApiResult<Value> {
        let path = self.listed_file(c, path).await.ok_or_else(|| ApiErr::gone("It's gone, or not on this Mac"))?;
        let p = PathBuf::from(&path);
        if let Some(why) = blocked(&p, &c.data) { return Ok(json!({ "refuse": why })); }
        let (_keep, mut stop) = watch::channel(false);
        let look = async { if by_ffmpeg(&p) { ff::probe(&p).await } else { media(c, &[s("probe"), path], &mut stop, |_| {}).await } };
        match tokio::time::timeout(secs(30), look).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(Stop::Failed(e))) if e == ff::MISSING => Ok(json!({ "refuse": e, "needs": "ffmpeg" })),
            Ok(Err(Stop::Failed(e))) => Ok(json!({ "refuse": e })),
            _ => Ok(json!({ "refuse": "Reading it took too long" })),
        }
    }

    /// Compresses a few seconds of it, for an honest size and a before and after to look at
    pub(super) async fn media_try(&self, c: &Ctx, p: CompressTry) -> ApiResult<Value> {
        let path = self.listed_file(c, &p.path).await.ok_or_else(|| ApiErr::gone("It's gone, or not on this Mac"))?;
        let from = PathBuf::from(&path);
        if !PRESETS.contains(&&*p.preset) { return Err(ApiErr::bad("Unknown preset")); }
        if p.sheet.is_empty() || p.sheet.len() > 40 || !p.sheet.bytes().all(|b| b.is_ascii_alphanumeric()) { return Err(ApiErr::bad("Invalid sheet")); }
        if let Some(why) = blocked(&from, &c.data) { return Err(ApiErr::bad(why)); }
        let mut stop = self.compress.tries.lock().unwrap().entry(p.sheet.clone()).or_insert_with(|| watch::channel(false).0).subscribe();
        let _turn = tokio::select! { t = TURN.lock() => t, _ = stopped(&mut stop) => return Err(ApiErr::bad("Stopped")) };
        reclaim(&c.data);
        let name = format!("{}-{}-{}", std::process::id(), p.sheet, self.compress.next.fetch_add(1, Ordering::Relaxed));
        let dir = folder(c).join(&name);
        private_dir(&dir).map_err(|e| ApiErr::new(500, format!("Couldn't make room for a sample: {e}")))?;
        let made = async { if by_ffmpeg(&from) { ff::sample(c, &from, &p.preset, &dir, &mut stop).await } else { media(c, &[s("try"), path, p.preset.clone(), ps(&dir)], &mut stop, |_| {}).await } }.await;
        match made {
            Ok(mut v) => {
                for k in ["before", "after"] { if v[k].is_string() { v[k] = json!(format!("/api/compress-frame/{name}/{k}.jpg")); } }
                let was = std::fs::metadata(&from).map(|m| m.len()).unwrap_or(0);
                v["worth"] = json!(worth(was, v["size"].as_u64().unwrap_or(u64::MAX)));
                Ok(v)
            }
            Err(e) => { drop(Temp(dir)); Err(match e { Stop::Cancelled => ApiErr::bad("Stopped"), Stop::Failed(e) => ApiErr::new(500, e) }) }
        }
    }

    /// The sheet closed: its samples stop, and their pictures go
    pub(super) fn media_done(&self, c: &Ctx, sheet: &str) -> ApiResult<Value> {
        if let Some(stop) = self.compress.tries.lock().unwrap().remove(sheet) { let _ = stop.send(true); }
        if sheet.is_empty() { return Ok(json!({})); }
        let mine = format!("{}-{sheet}-", std::process::id());
        for e in std::fs::read_dir(folder(c)).into_iter().flatten().flatten() { if e.file_name().to_string_lossy().starts_with(&mine) { drop(Temp(e.path())); } }
        Ok(json!({}))
    }

    /// A before or after picture of a sample, by the name media_try gave
    pub fn frame(&self, c: &Ctx, name: &str, which: &str) -> Option<PathBuf> {
        let ok = name.starts_with(&format!("{}-", std::process::id())) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && ["before.jpg", "after.jpg"].contains(&which);
        ok.then(|| folder(c).join(name).join(which)).filter(|p| p.is_file())
    }

    pub(super) async fn compress(&self, c: &Ctx, req: CompressRequest) -> ApiResult<Value> {
        if req.items.is_empty() || req.items.len() > 500 { return Err(ApiErr::bad("Pick up to 500 files")); }
        let (mut added, mut refused) = (vec![], vec![]);
        for i in req.items {
            let p = PathBuf::from(&i.path);
            let why = if !PRESETS.contains(&&*i.preset) { Some("Unknown preset".into()) }
                // the startup disk's own map: a folder or another disk opened to look at is only that
                else if self.tree(c).await.is_none_or(|t| !t.lists(&i.path)) { Some("It's gone, or not on this Mac".into()) }
                else { blocked(&p, &c.data) };
            let mut jobs = self.compress.jobs.lock().unwrap();
            let why = why.or_else(|| jobs.iter().any(|j| j.path == p && !j.over()).then(|| "It's already in the queue".into()));
            match (why, Sig::of(&p)) {
                (None, Some(sig)) => {
                    let id = self.compress.next.fetch_add(1, Ordering::Relaxed) + 1;
                    jobs.push(Job { id, path: p, sig, preset: i.preset, estimate: i.estimate, state: "waiting", progress: 0.0, started: now_ms(), out: None, lost: vec![], note: String::new(), freed: 0, stop: watch::channel(false).0 });
                    added.push(id);
                }
                (why, _) => refused.push(json!({ "path": i.path, "error": why.unwrap_or_else(|| "It's gone".into()) })),
            }
        }
        let start = { let mut w = self.compress.working.lock().unwrap(); !std::mem::replace(&mut *w, true) };
        if start { let c = crate::state::ctx(); tokio::spawn(c.sources.storage.work(c)); }
        Ok(json!({ "added": added, "refused": refused }))
    }

    async fn work(&'static self, c: &'static Ctx) {
        reclaim(&c.data);
        loop {
            let job = {
                let mut jobs = self.compress.jobs.lock().unwrap();
                let next = jobs.iter_mut().find(|j| j.state == "waiting").map(|j| { (j.state, j.started) = ("working", now_ms()); j.clone() });
                // under the jobs lock, so a job added now either is seen here or starts a worker
                if next.is_none() { *self.compress.working.lock().unwrap() = false; }
                next
            };
            let Some(job) = job else { c.sources.poke("storage"); return };
            c.sources.poke("storage");
            // on its own task: a panic fails the job, never the queue
            let id = job.id;
            let r = tokio::spawn(async move { self.one(c, job).await }).await.unwrap_or_else(|_| Err("Hunt hit a bug on this file. The original is untouched".into()));
            self.set(id, |j| match r {
                Ok((out, lost)) => (j.state, j.progress, j.lost, j.out) = ("done", 1.0, lost, Some(out)),
                Err(Stop::Cancelled) => j.state = "cancelled",
                Err(Stop::Failed(e)) => { let (state, note) = e.strip_prefix("skip:").map_or(("failed", &*e), |n| ("skipped", n)); (j.state, j.note) = (state, note.into()); }
            });
        }
    }

    fn set(&self, id: u64, f: impl FnOnce(&mut Job)) { if let Some(j) = self.compress.jobs.lock().unwrap().iter_mut().find(|j| j.id == id) { f(j); } }

    async fn one(&self, c: &'static Ctx, job: Job) -> Result<((PathBuf, Sig), Vec<String>), Stop> {
        let (from, mut stop) = (job.path.clone(), job.stop.subscribe());
        if *stop.borrow() { return Err(Stop::Cancelled); }
        if let Some(why) = blocked(&from, &c.data) { return Err(format!("skip:{why}").into()); }
        if Sig::of(&from).as_ref() != Some(&job.sig) { return Err("skip:It changed since you picked it".into()); }
        {
            // Hunt's own sample may be reading it: let that end first, and a passing reader (Spotlight) too
            let _turn = tokio::select! { t = TURN.lock() => t, _ = stopped(&mut stop) => return Err(Stop::Cancelled) };
            for n in 0.. {
                if !in_use(&from) { break; }
                if n == 4 { return Err("skip:An app has it open. Close it and try again".into()); }
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
        }
        // a folder of its own: macOS's writer keeps a second file beside the one it makes
        let dir = folder(c).join(format!("{}-job{}", std::process::id(), job.id));
        let _sweep = Temp(dir.clone());
        private_dir(&dir).map_err(|e| format!("Couldn't write in Hunt's data folder: {e}"))?;
        if std::fs::metadata(&dir).map(|m| m.dev()).ok() != Some(job.sig.dev) { return Err("It's on another disk than Hunt's data folder".into()); }
        // the size we expect and a little over, or all of it when nothing was measured
        let need = if job.estimate > 0 { job.estimate + job.estimate / 5 } else { job.sig.len } + 500_000_000;
        let free = free_bytes().unwrap_or(0);
        if free < need { return Err(format!("It needs about {} free and the disk has {}. Free some space and try again", gb(need), gb(free)).into()); }
        let ext = out_ext(c, &from, &job.preset, &mut stop).await?;
        let tmp = dir.join(format!("new.{ext}"));
        let last = std::sync::atomic::AtomicI64::new(0);
        let tick = |k: f64| {
            self.set(job.id, |j| j.progress = k.clamp(0.0, 1.0));
            if now_ms() - last.load(Ordering::Relaxed) > 900 { last.store(now_ms(), Ordering::Relaxed); c.sources.poke("storage"); }
        };
        let lost = if by_ffmpeg(&from) { ff::compress(c, &from, &tmp, &job.preset, &mut stop, &tick).await? } else {
            let args = [s("compress"), ps(&from), ps(&tmp), job.preset.clone()];
            let v = media(c, &args, &mut stop, |v| {
                if let Some(k) = v["progress"].as_f64() { tick(k); }
                if v["checking"] == true { self.set(job.id, |j| j.state = "checking"); c.sources.poke("storage"); }
            }).await?;
            v["lost"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
        };
        let made = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        if made == 0 { return Err("The new file came out empty, so Hunt threw it away".into()); }
        if !worth(job.sig.len, made) {
            let k = 100.0 - made as f64 / job.sig.len as f64 * 100.0;
            return Err(if k < 1.0 { "skip:It wouldn't get any smaller. It's already well compressed".into() } else { format!("skip:Only {k:.0}% smaller, not worth another round of compression").into() });
        }
        if Sig::of(&from).as_ref() != Some(&job.sig) { return Err("The original changed meanwhile, so Hunt threw the new file away".into()); }
        std::fs::File::open(&tmp).and_then(|f| f.sync_all()).map_err(|e| format!("Couldn't save it: {e}"))?;
        // one with holes, or already squeezed by the disk, takes less space than its length says
        if !worth(on_disk(&from), on_disk(&tmp)) { return Err("skip:The original already takes little space on disk, so this wouldn't free any".into()); }
        // last chance to cancel: from here the file is there, whole
        if *stop.borrow() { return Err(Stop::Cancelled); }
        for n in 1..100 {
            let to = beside(&from, &ext, n);
            match rename_exclusive(&tmp, &to) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Couldn't put it beside the original: {e}").into()),
                Ok(()) => { let sig = Sig::of(&to).ok_or("The new file went missing")?; return Ok(((to, sig), lost)); }
            }
        }
        Err("There are too many compressed copies beside it already".into())
    }

    pub(super) async fn compress_choose(&self, c: &Ctx, p: CompressChoice) -> ApiResult<Value> {
        // one choice at a time: a second click finds the first one's result
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = ONE.lock().await;
        if p.choice == "clear" { self.compress.jobs.lock().unwrap().retain(|j| !j.over() || if p.id == 0 { j.state == "done" } else { j.id != p.id }); return Ok(json!({})); }
        let job = self.compress.jobs.lock().unwrap().iter().find(|j| j.id == p.id).cloned().ok_or_else(|| ApiErr::gone("That's no longer in the list"))?;
        if p.choice == "cancel" {
            job.stop.send_replace(true); // kept even when the worker isn't listening yet
            self.set(job.id, |j| if j.state == "waiting" { j.state = "cancelled"; });
            return Ok(json!({}));
        }
        let (out, sig) = job.out.clone().filter(|_| job.state == "done").ok_or_else(|| ApiErr::bad("It isn't finished, or you've already chosen"))?;
        if p.choice == "keep" { self.set(job.id, |j| j.state = "kept"); return Ok(json!({ "path": out })); }
        // both files must be the very ones Hunt read and wrote
        if Sig::of(&out).as_ref() != Some(&sig) { return Err(ApiErr::gone("The compressed file moved or changed, so Hunt left both alone")); }
        match &*p.choice {
            "discard" => {
                let _map = self.hold(c).await; // may load the map, so the file is looked at again
                if Sig::of(&out).as_ref() != Some(&sig) { return Err(ApiErr::gone("The compressed file moved or changed, so Hunt left both alone")); }
                safe(&ps(&out), &c.data).map_err(ApiErr::bad)?;
                trash(&out).map_err(|e| ApiErr::new(500, e))?;
                self.forget(&ps(&out), self.size_of(&ps(&out))); // a scan since may have it
                self.set(job.id, |j| { j.state = "cancelled"; j.note = "You kept the original".into(); });
                Ok(json!({}))
            }
            "replace" => {
                let _map = self.hold(c).await; // may load the map, so before the last look at both files
                if Sig::of(&out).as_ref() != Some(&sig) { return Err(ApiErr::gone("The compressed file moved or changed, so Hunt left both alone")); }
                if Sig::of(&job.path).as_ref() != Some(&job.sig) { return Err(ApiErr::gone("The original moved or changed since, so Hunt left both alone")); }
                if in_use(&job.path) { return Err(ApiErr::bad("An app has the original open. Close it and try again")); }
                let from = safe(&ps(&job.path), &c.data).map_err(ApiErr::bad)?;
                // permissions, tags and dates as they are now, not as they were when it was compressed
                let (_keep, mut stop) = watch::channel(false);
                if let Err(Stop::Failed(e)) = media(c, &[s("finish"), ps(&from), ps(&out)], &mut stop, |_| {}).await { return Err(ApiErr::new(500, e)); }
                // that took a moment: an editor may have saved over either one
                let same = |p: &Path, was: &Sig| Sig::of(p).is_some_and(|n| (n.dev, n.ino, n.len) == (was.dev, was.ino, was.len));
                if Sig::of(&from).as_ref() != Some(&job.sig) || !same(&out, &sig) { return Err(ApiErr::gone("One of the files changed just now, so Hunt left both alone")); }
                let freed = on_disk(&from).saturating_sub(on_disk(&out));
                let to = trash(&from).map_err(|e| ApiErr::new(500, e))?;
                // the original's own name, unless its new type's is taken: then it stays "(compressed)"
                let same = ext(&out) == ext(&from);
                let home = if same { from.clone() } else { from.with_extension(out.extension().unwrap_or_default()) };
                let now = match rename_exclusive(&out, &home) {
                    Ok(()) => home,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => out.clone(),
                    Err(e) => return Err(ApiErr::new(500, match rename_exclusive(Path::new(&to), &from) {
                        Ok(()) => format!("Couldn't rename the compressed file, so Hunt put the original back: {e}"),
                        Err(_) => format!("Couldn't rename the compressed file. The original is in the Trash: {e}"),
                    })),
                };
                let sig = Sig::of(&now).unwrap_or(sig);
                // a scan since then may have the copy under its first name
                for gone in [&from, &out] { let gone = ps(gone); self.forget(&gone, self.size_of(&gone)); }
                if let Ok(m) = std::fs::metadata(&now) { self.remember(&ps(&now), m.blocks() * 512, m.mtime()); }
                self.set(job.id, |j| { (j.state, j.freed) = ("replaced", freed); j.out = Some((now.clone(), sig)); });
                super::cleanup::log(c, json!({ "do": "trash", "path": from, "size": job.sig.len, "to": to, "for": "compress" }));
                Ok(json!({ "path": now }))
            }
            _ => Err(ApiErr::bad("Unknown choice")),
        }
    }

    /// The original and the new file in one Quick Look, to flip between
    pub(super) fn compress_look(&self, id: u64) -> ApiResult<Value> {
        let both = self.compress.jobs.lock().unwrap().iter().find(|j| j.id == id).and_then(|j| Some([ps(&j.path), ps(&j.out.as_ref()?.0)]));
        super::applications::quick_look(&both.filter(|b| b.iter().all(|p| Path::new(p).exists())).ok_or_else(|| ApiErr::gone("One of them is gone"))?)
    }

    /// Finder on the compressed file: it isn't in the scan
    pub(super) async fn compress_reveal(&self, id: u64) -> ApiResult<Value> {
        let out = self.compress.jobs.lock().unwrap().iter().find(|j| j.id == id).map(|j| j.out.as_ref().map_or(j.path.clone(), |o| o.0.clone())).filter(|p| p.exists()).ok_or_else(|| ApiErr::gone("It's gone"))?;
        run("/usr/bin/open", &["-R", &ps(&out)], secs(10)).await;
        Ok(json!({}))
    }
}

fn gb(n: u64) -> String { if n >= 1_000_000_000 { format!("{:.1} GB", n as f64 / 1e9) } else { format!("{:.0} MB", n as f64 / 1e6) } }

/// Video macOS can't open, through the ffmpeg on this Mac: the picture goes to the same hardware
/// encoder, everything else is copied untouched
mod ff {
    use super::*;
    pub const MISSING: &str = "macOS can't open this kind of video, but ffmpeg can";

    fn find() -> Result<(String, String), Stop> { find_bin("ffmpeg").zip(find_bin("ffprobe")).ok_or(MISSING.into()) }

    /// Bytes of the packets shown in the two seconds from `from`; "time,size" lines. One without a time counts
    fn sizes(out: &str, from: f64) -> u64 {
        out.lines().filter_map(|l| {
            let mut v = l.split(',');
            let (at, size) = (v.next()?, v.next()?.parse::<u64>().ok()?);
            at.parse::<f64>().map_or(true, |t| t >= from - 0.001 && t < from + 2.0).then_some(size)
        }).sum()
    }
    #[test]
    fn a_sample_counts_only_its_own_two_seconds() {
        assert_eq!(sizes("8.0,900000\n10.0,50\n11.96,7\nN/A,3\n12.0,800000\n", 10.0), 60);
    }

    struct Info { seconds: f64, start: f64, bytes: u64, width: u32, height: u32, video: u64, streams: Vec<Value>, fps: f64 }
    impl Info {
        fn count(&self, kind: &str) -> usize { self.streams.iter().filter(|x| x["codec_type"] == kind && x["disposition"]["attached_pic"] != 1).count() }
        fn main(&self) -> &Value { self.streams.iter().find(|x| x["index"] == self.video).unwrap_or(&Value::Null) }
        /// What has no place in the new file. Cover art is a video stream here, or an attachment
        fn drops(&self, share: bool) -> Vec<String> {
            let art = self.streams.iter().any(|x| x["disposition"]["attached_pic"] == 1);
            [(art, "the cover picture"), (share && self.count("subtitle") > 0, "subtitles"), (share && self.count("attachment") > 0, "attachments, such as fonts"), (self.count("data") > 0, "a data track")].iter().filter(|x| x.0).map(|x| s(x.1)).collect()
        }
        fn refuse(&self) -> Option<&'static str> {
            let v = self.main();
            if self.count("video") > 1 { return Some("It has more than one video track, and Hunt would keep only one"); }
            if ["smpte2084", "arib-std-b67"].contains(&v.str_of("color_transfer")) { return Some("It's HDR, and ffmpeg can't promise to keep that here"); }
            if !matches!(v.str_of("field_order"), "" | "progressive" | "unknown") { return Some("It's interlaced video, which compressing would blur"); }
            if ["yuva", "gbrap", "rgba", "bgra", "argb", "abgr", "ya8", "ya16", "pal8"].iter().any(|x| v.str_of("pix_fmt").contains(x)) || v["tags"]["alpha_mode"] == "1" { return Some("It can hold transparency, which compressing would drop"); }
            None
        }
    }

    async fn look(bin: &str, p: &Path) -> Result<Info, Stop> {
        let o = run(bin, &["-v", "error", "-of", "json", "-show_format", "-show_streams", "-i", &format!("file:{}", ps(p))], secs(20)).await;
        let v: Value = serde_json::from_str(&o.stdout).unwrap_or_default();
        let streams = v["streams"].as_array().cloned().unwrap_or_default();
        let main = streams.iter().find(|x| x["codec_type"] == "video" && x["disposition"]["attached_pic"] != 1).ok_or("ffmpeg can't read this video")?;
        let num = |k: &str| v["format"].str_of(k).parse::<f64>().unwrap_or(0.0);
        let fps = main.str_of("avg_frame_rate").split_once('/').and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|f| f.is_finite()).unwrap_or(0.0);
        let side = |k: &str| main[k].as_u64().unwrap_or(0) as u32;
        // as shown: ffmpeg turns a rotated picture upright when it encodes
        let turned = main["side_data_list"].as_array().into_iter().flatten().any(|x| x["rotation"].as_i64().is_some_and(|r| r % 180 != 0));
        let (w, h) = if turned { ("height", "width") } else { ("width", "height") };
        let i = Info { seconds: num("duration"), start: num("start_time"), bytes: num("size") as u64, width: side(w), height: side(h), video: main["index"].as_u64().unwrap_or(0), fps, streams: streams.clone() };
        if i.seconds <= 0.0 || i.width == 0 { return Err("ffmpeg can't tell how long this video is".into()); }
        Ok(i)
    }

    fn quality(preset: &str) -> u32 { match preset { "same" => 62, "smallest" => 45, _ => 55 } }
    fn target(i: &Info, preset: &str) -> (u32, u32) {
        let k = if matches!(preset, "smallest" | "share") { (1920.0 / i.width.max(i.height) as f64).min(1.0) } else { 1.0 };
        let even = |n: u32| (n as f64 * k / 2.0).round() as u32 * 2;
        (even(i.width), even(i.height))
    }
    fn picture(i: &Info, preset: &str) -> Vec<String> {
        let (w, h) = target(i, preset);
        let mut a: Vec<String> = if preset == "share" { ["-c:v:0", "h264_videotoolbox", "-pix_fmt", "yuv420p", "-profile:v:0", "high"].map(s).into() } else { ["-c:v:0", "hevc_videotoolbox", "-pix_fmt", "p010le", "-profile:v:0", "main10"].map(s).into() };
        a.extend([s("-q:v:0"), s(quality(preset)), s("-g:v:0"), s((i.fps * 5.0).round().max(1.0))]);
        if (w, h) != (i.width, i.height) { a.extend([s("-filter:v:0"), format!("scale={w}:{h}:flags=lanczos")]); }
        a
    }
    fn input(p: &Path) -> [String; 2] { [s("-i"), format!("file:{}", ps(p))] }
    const QUIET: [&str; 5] = ["-hide_banner", "-nostdin", "-v", "error", "-y"];

    pub async fn probe(p: &Path) -> Result<Value, Stop> {
        let (_, ffprobe) = find()?;
        let i = look(&ffprobe, p).await?;
        let (refuse, subs) = (i.refuse(), i.count("subtitle"));
        let presets: serde_json::Map<String, Value> = PRESETS.iter().map(|id| {
            let share = *id == "share";
            let mut warn = vec![];
            if target(&i, id).0 + 2 < i.width { let t = target(&i, id); warn.push(format!("The picture shrinks to {} × {}", t.0, t.1)); }
            let drops = i.drops(share);
            if !drops.is_empty() { warn.push(format!("Not carried over: {}", drops.join(", "))); }
            if !share && ext(p) != "mkv" { warn.push("The format changes to MKV, which QuickTime can't open".into()); }
            (id.to_string(), json!({ "refuse": refuse, "warn": warn, "ext": if share { "mp4" } else { "mkv" } }))
        }).collect();
        let codec = |v: &Value| match v.str_of("codec_name") { "h264" => s("H.264"), "hevc" => s("HEVC"), "mpeg4" => s("MPEG-4"), x => x.to_uppercase() };
        Ok(json!({ "kind": "video", "engine": "ffmpeg", "width": i.width, "height": i.height, "duration": i.seconds, "fps": i.fps, "codec": codec(i.main()), "audio": i.count("audio"), "subtitles": subs,
            "audioCodec": i.streams.iter().find(|x| x["codec_type"] == "audio").map(codec), "bitrate": i.bytes as f64 * 8.0 / i.seconds, "presets": presets }))
    }

    pub async fn sample(c: &Ctx, p: &Path, preset: &str, dir: &Path, stop: &mut watch::Receiver<bool>) -> Result<Value, Stop> {
        let (ffmpeg, ffprobe) = find()?;
        let i = look(&ffprobe, p).await?;
        if let Some(r) = i.refuse() { return Err(r.into()); }
        let part = dir.join("sample.mkv");
        let (mut was, mut now) = (0u64, 0u64);
        // reading starts at the keyframe before, so only what's inside the two seconds counts
        let packets = async |f: &Path, stream: &str, from: f64| -> u64 {
            let o = run(&ffprobe, &["-v", "error", "-select_streams", stream, "-read_intervals", &format!("{from}%{}", from + 3.0), "-show_entries", "packet=pts_time,size", "-of", "csv=p=0", &format!("file:{}", ps(f))], secs(30)).await;
            sizes(&o.stdout, from)
        };
        let go = async |args: Vec<String>, stop: &mut watch::Receiver<bool>| {
            let all: Vec<String> = [s("run"), ps(&part), ffmpeg.clone()].into_iter().chain(QUIET.map(s)).chain(args).collect();
            stream(&helper(c), &all, stop, |_| {}).await
        };
        let main = i.video.to_string();
        for (n, k) in [0.2, 0.5, 0.8].into_iter().enumerate() {
            let at = if i.seconds < 8.0 { 0.0 } else { i.seconds * k };
            let mut a = vec![s("-ss"), s(at)];
            a.extend(input(p));
            a.extend([s("-t"), s("2"), s("-map"), format!("0:{main}")]);
            a.extend(picture(&i, preset));
            a.push(ps(&part));
            go(a, stop).await?;
            was += packets(p, &main, i.start + at).await;
            now += packets(&part, "v:0", 0.0).await;
            if n == 1 || i.seconds < 8.0 {
                let mid = 1.0f64.min(i.seconds / 2.0);
                for (f, t, out) in [(p, at + mid, "before.jpg"), (&*part, mid, "after.jpg")] {
                    let mut a = vec![s("-ss"), s(t)];
                    a.extend(input(f));
                    a.extend([s("-frames:v"), s("1"), s("-vf"), format!("scale={}:{},crop='min(iw,1200)':'min(ih,750)'", i.width, i.height), s("-q:v"), s("2"), s("-update"), s("1"), ps(&dir.join(out))]);
                    go(a, stop).await?;
                }
            }
            if i.seconds < 8.0 { break; }
        }
        let _ = std::fs::remove_file(&part);
        if was == 0 || now == 0 { return Err("ffmpeg can't read this video".into()); }
        // containers like these rarely say how big each stream is: the sound's bitrate, or a guess at it
        let sound: f64 = i.streams.iter().filter(|x| x["codec_type"] == "audio").map(|x| x.str_of("bit_rate").parse::<f64>().unwrap_or(160_000.0)).sum::<f64>() / 8.0 * i.seconds;
        let video = (i.bytes as f64 - sound).max(i.bytes as f64 * 0.3);
        // made to share, the sound is encoded again too
        let rest = if preset == "share" { i.count("audio") as f64 * 24_000.0 * i.seconds } else { i.bytes as f64 - video };
        Ok(json!({ "size": (rest + video * now as f64 / was as f64) as u64, "exact": false, "before": "before", "after": "after" }))
    }

    pub async fn compress(c: &Ctx, p: &Path, out: &Path, preset: &str, stop: &mut watch::Receiver<bool>, tick: &(dyn Fn(f64) + Sync)) -> Result<Vec<String>, Stop> {
        let (ffmpeg, ffprobe) = find()?;
        let i = look(&ffprobe, p).await?;
        if let Some(r) = i.refuse() { return Err(r.into()); }
        let share = preset == "share";
        let mut a: Vec<String> = [s("run"), ps(out), ffmpeg.clone()].into_iter().chain(QUIET.map(s)).chain(input(p)).collect();
        a.extend([s("-map"), format!("0:{}", i.video), s("-map"), s("0:a?")]);
        // cover art is a video stream too, and data streams have no place in an MKV
        if share { a.extend(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(s)); }
        else { a.extend(["-map", "0:s?", "-map", "0:t?", "-c", "copy"].map(s)); }
        a.extend(["-map_metadata", "0", "-map_chapters", "0"].map(s));
        a.extend(picture(&i, preset));
        a.extend([s("-progress"), s("pipe:1"), ps(out)]);
        stream(&helper(c), &a, stop, |l| if let Some(us) = l.strip_prefix("out_time_us=").and_then(|x| x.parse::<f64>().ok()) { tick(us / 1e6 / i.seconds); }).await?;
        let n = look(&ffprobe, out).await.map_err(|e| match e { Stop::Cancelled => e, _ => "The new video doesn't open, so Hunt threw it away".into() })?;
        if (n.seconds - i.seconds).abs() > 0.5 { return Err(format!("The new video came out {:.1} seconds long instead of {:.1}, so Hunt threw it away", n.seconds, i.seconds).into()); }
        if (n.width, n.height) != target(&i, preset) { return Err("The new video has another shape, so Hunt threw it away".into()); }
        if n.count("audio") != i.count("audio") || !share && n.count("subtitle") != i.count("subtitle") { return Err("The new video is missing sound or subtitles, so Hunt threw it away".into()); }
        // the same moments of both, as pictures
        let shots = Temp(out.with_extension("frames"));
        std::fs::create_dir_all(&shots.0).map_err(|e| e.to_string())?;
        let mut seen = 0;
        for k in [0.05, 0.5, 0.9] {
            let mut pair = vec![];
            for (n, f) in [p, out].into_iter().enumerate() {
                let to = shots.0.join(format!("{k}-{n}.png"));
                let mut a: Vec<String> = [s("run"), ps(&to), ffmpeg.clone()].into_iter().chain(QUIET.map(s)).chain([s("-ss"), s(i.seconds * k)]).chain(input(f)).collect();
                a.extend([s("-frames:v"), s("1"), s("-vf"), s("scale=320:-2"), s("-update"), s("1"), ps(&to)]);
                stream(&helper(c), &a, stop, |_| {}).await?;
                if to.is_file() { pair.push(ps(&to)); }
            }
            // sound that runs on after the picture ends: neither has a frame there
            if pair.is_empty() { continue; }
            if pair.len() < 2 { return Err("The new video is missing part of the picture, so Hunt threw it away".into()); }
            seen += 1;
            media(c, &[s("check"), pair[0].clone(), pair[1].clone()], stop, |_| {}).await.map_err(|e| match e { Stop::Cancelled => e, _ => Stop::from("The new video doesn't look like the original, so Hunt threw it away") })?;
        }
        if seen == 0 { return Err("Hunt couldn't compare the new video with the original, so it threw it away".into()); }
        let tags = media(c, &[s("finish"), ps(p), ps(out)], stop, |_| {}).await?;
        Ok(i.drops(share).into_iter().chain(tags["lost"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(s))).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_worth() {
        let p = Path::new("/h/My.Talk.mov");
        assert_eq!(beside(p, "mov", 1), Path::new("/h/My.Talk (compressed).mov"));
        assert_eq!(beside(p, "mp4", 3), Path::new("/h/My.Talk (compressed 3).mp4"));
        assert!(worth(100, 90) && !worth(100, 91) && !worth(100, 140));
    }

    #[tokio::test]
    async fn a_cancel_ends_the_whole_group() {
        let (tx, mut rx) = watch::channel(false);
        let t = tempfile::tempdir().unwrap();
        let mark = t.path().join("late");
        // a grandchild that would write after the cancel
        let args = [s("-c"), format!("(/bin/sleep 2; /usr/bin/touch '{}') & echo up; wait", mark.display())];
        let r = stream("/bin/sh", &args, &mut rx, |l| if l == "up" { let _ = tx.send(true); }).await;
        assert!(matches!(r, Err(Stop::Cancelled)));
        tokio::time::sleep(std::time::Duration::from_millis(2600)).await;
        assert!(!mark.exists());
        let (_tx, mut rx) = watch::channel(false);
        let r = stream("/bin/sh", &[s("-c"), s("echo first >&2; echo last >&2; exit 3")], &mut rx, |_| {}).await;
        assert!(matches!(r, Err(Stop::Failed(e)) if e == "last"));
    }
}
