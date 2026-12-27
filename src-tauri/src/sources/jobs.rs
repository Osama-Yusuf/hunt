//! Scheduled jobs: launchd agents and daemons (their plists, plus `launchctl list` for what's loaded)
//! and the user's crontab. Schedules go out raw; the page words them (js/views/jobs.js).
//! Writes (create, save, toggle, delete, run) touch only the user's own LaunchAgents and crontab:
//! every plist write goes through `Jobs::write`, which refuses anything else. Each edit or delete
//! backs up first to <data>/jobs-backup/.
// On Linux the schedulers are systemd and cron: ../linux/jobs.rs takes the place of what talks to launchd here
#![cfg_attr(target_os = "linux", allow(dead_code, unreachable_code, unused_imports, unused_variables))]
#[cfg(target_os = "macos")]
use super::uninstall::{app_dirs, bundle_ids, plist_json, short_hash};
#[cfg(target_os = "linux")]
use systemd::short_hash;
use crate::state::Ctx;
use crate::util::{find_bin, home, run, shq, ApiErr, ApiResult, Out};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

mod recipes;
#[cfg(target_os = "linux")]
#[path = "../linux/jobs.rs"]
mod systemd;
#[cfg(target_os = "linux")]
pub use systemd::clean_dir;
#[cfg(target_os = "linux")]
pub(crate) use systemd::exited;
#[cfg(target_os = "linux")]
use systemd::{dry_args, find_cmd};

const T: Duration = Duration::from_secs(5);
const KEYS: [&str; 11] = ["Label", "WorkingDirectory", "EnvironmentVariables", "Program", "ProgramArguments", "StandardOutPath", "StandardErrorPath", "StartInterval", "StartCalendarInterval", "RunAtLoad", "KeepAlive"];
/// plist path -> (mtime, plist as JSON): plutil runs again only when the file changes
type Cache = HashMap<String, (Option<std::time::SystemTime>, Value)>;

/// Runs a command (program, args, stdin). Injected so tests never reach the real launchctl or crontab
pub type Runner = Box<dyn Fn(&str, &[&str], Option<&str>) -> Out + Send + Sync>;
pub type Tryer = std::sync::Arc<dyn Fn(&str, u64) -> Out + Send + Sync>;

/// The process group of the running Run once now, for Stop
static TRY: Mutex<Try> = Mutex::new(Try { id: String::new(), pg: None, stopped: vec![] });
/// `id`: the page's own name for its run. `stopped`: runs told to stop, even before they began
struct Try { id: String, pg: Option<i32>, stopped: Vec<String> }

/// Stop that run and no other: another window's keeps going, one still waiting its turn never starts
fn stop_try(id: &str) {
    if id.is_empty() { return; }
    let mut t = TRY.lock().unwrap();
    if let Some(pg) = t.pg.filter(|_| t.id == id) { unsafe { libc::killpg(pg, libc::SIGKILL); } }
    if t.stopped.len() >= 64 { t.stopped.remove(0); }
    t.stopped.push(id.into());
}

/// `run`, unless `id` was stopped while it waited
fn run_try(id: &str, run: impl FnOnce() -> Out) -> Out {
    { let mut t = TRY.lock().unwrap(); if t.stopped.iter().any(|s| s == id) { return Out { code: -1, stdout: String::new(), stderr: "Stopped".into() }; } t.id = id.into(); }
    let o = run();
    TRY.lock().unwrap().id.clear();
    o
}
/// One at a time, so Stop can only ever mean this one
static TRY_ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(target_os = "macos")]
/// `/bin/sh -c script` in its own process group. At the timeout the whole group is killed; after a normal
/// exit too, so a backgrounded child holding the pipes can't keep us waiting
/// Whether it exited, without reaping it (WNOWAIT): the zombie keeps the group id ours until the group is killed
pub(crate) fn exited(pid: i32) -> bool {
    let mut i: libc::siginfo_t = unsafe { std::mem::zeroed() };
    unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut i, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) == 0 && i.si_pid != 0 }
}

fn real_try(script: &str, secs: u64) -> Out {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    #[cfg(target_os = "linux")]
    use crate::desktop::Command;
    #[cfg(not(target_os = "linux"))]
    use std::process::Command;
    let child = Command::new("/bin/sh").args(["-c", script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn();
    let mut child = match child { Ok(c) => c, Err(e) => return Out { code: -1, stdout: String::new(), stderr: e.to_string() } };
    let pg = child.id() as i32;
    {
        let mut t = TRY.lock().unwrap();
        t.pg = Some(pg);
        if t.stopped.contains(&t.id) { unsafe { libc::killpg(pg, libc::SIGKILL); } } // stopped just before it had a group
    }
    // each pipe drains to the end so the command never gets SIGPIPE; past 1 MiB the rest is dropped
    let read = |r: Option<Box<dyn std::io::Read + Send>>| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut b, mut cut, mut buf) = (Vec::new(), false, [0u8; 8192]);
            if let Some(mut r) = r { while let Ok(n) = r.read(&mut buf) { if n == 0 { break; } if b.len() < 1 << 20 { b.extend_from_slice(&buf[..n]); } else { cut = true; } } }
            let _ = tx.send(format!("{}{}", String::from_utf8_lossy(&b), if cut { "\n… (output truncated at 1 MiB)" } else { "" }));
        });
        rx
    };
    let (o, e) = (read(child.stdout.take().map(|x| Box::new(x) as _)), read(child.stderr.take().map(|x| Box::new(x) as _)));
    let end = std::time::Instant::now() + Duration::from_secs(secs);
    let late = loop {
        if exited(pg) { break false; }
        if std::time::Instant::now() >= end { break true; }
        std::thread::sleep(Duration::from_millis(20));
    };
    unsafe { libc::killpg(pg, libc::SIGKILL); }
    let code = if late { -1 } else { child.wait().ok().and_then(|s| s.code()).unwrap_or(-1) };
    if late { let _ = child.wait(); }
    TRY.lock().unwrap().pg = None;
    // a grandchild that left the group could still hold a pipe: wait at most 2s, then give up on it
    let wait = |rx: std::sync::mpsc::Receiver<String>| rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    let stderr = wait(e);
    Out { code, stdout: wait(o), stderr: if late { format!("timed out after {secs}s, stopped\n{stderr}") } else { stderr } }
}

pub struct Jobs { last: Mutex<Vec<Value>>, plists: Mutex<Cache>, names: Mutex<Cache>,
 pub runner: Runner, pub home: PathBuf,
    /// Run once now: (script for /bin/sh -c, timeout seconds). Injected like `runner`
    pub tryer: Tryer,
    /// Tests only: where the cleaners' tools are looked up instead of the search path (stubs)
    #[cfg(test)]
    pub bins: Option<PathBuf>,
    /// held across every crontab read-modify-write so two edits can't drop each other's line
    cron_lock: Mutex<()>,
    /// labels told to stop that launchd hasn't let go of yet: they look loaded, but won't be
    stopping: Mutex<HashSet<String>>,
    /// held across every change to the list of jobs recipes made
    recipe_lock: Mutex<()> }

impl Default for Jobs {
    fn default() -> Self { Jobs { last: Default::default(), plists: Default::default(), names: Default::default(), runner: Box::new(real_run), tryer: std::sync::Arc::new(real_try), #[cfg(test)] bins: None, home: home(), cron_lock: Default::default(), stopping: Default::default(), recipe_lock: Default::default() } }
}

fn real_run(file: &str, args: &[&str], stdin: Option<&str>) -> Out {
    use std::io::Write;
    use std::process::Stdio;
    #[cfg(target_os = "linux")]
    use crate::desktop::Command;
    #[cfg(not(target_os = "linux"))]
    use std::process::Command;
    let child = Command::new(file).args(args).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut child = match child { Ok(c) => c, Err(e) => return Out { code: -1, stdout: String::new(), stderr: e.to_string() } };
    // stdin on its own thread: a command that doesn't read it can't block us past the timeout
    if let (Some(text), Some(mut w)) = (stdin.map(String::from), child.stdin.take()) { std::thread::spawn(move || { let _ = w.write_all(text.as_bytes()); }); }
    // read both pipes off-thread so a chatty command can't block; like util::run, a timeout kills it and reads as -1
    let read = |r: Option<Box<dyn std::io::Read + Send>>| std::thread::spawn(move || { let mut b = vec![]; r.map_or(Ok(0), |mut r| r.read_to_end(&mut b)).map(|_| b) });
    let (o, e) = (read(child.stdout.take().map(|x| Box::new(x) as _)), read(child.stderr.take().map(|x| Box::new(x) as _)));
    let end = std::time::Instant::now() + Duration::from_secs(10);
    let (code, late) = loop {
        match child.try_wait() {
            Ok(Some(st)) => break (st.code().unwrap_or(-1), false),
            Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
            _ => { let _ = child.kill(); let _ = child.wait(); break (-1, true); }
        }
    };
    let stderr = e.join().ok().and_then(Result::ok).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    if late { return Out { code, stdout: String::new(), stderr: format!("timed out after 10s {stderr}").trim().into() }; }
    // output that can't be read whole is a failure, never an empty answer
    match o.join() {
        Ok(Ok(b)) => match String::from_utf8(b) {
            Ok(stdout) => Out { code, stdout, stderr },
            Err(e) => Out { code: -1, stdout: String::from_utf8_lossy(e.as_bytes()).into_owned(), stderr: "it holds text that isn't UTF-8".into() },
        },
        _ => Out { code: -1, stdout: String::new(), stderr: "its output couldn't be read".into() },
    }
}

/// Prefix Hunt puts on a cron line it disables, so the row stays listed and can come back
#[cfg(target_os = "macos")]
use crate::migration::{OLD_JOB_PREFIX as OLD_PREFIX, OLD_CRON_OFF};
#[cfg(target_os = "linux")]
const OLD_PREFIX: &str = "dev.hunt."; // no earlier release here had another
#[cfg(target_os = "linux")]
const OLD_CRON_OFF: &str = OFF;
fn cron_off(line: &str) -> Option<&str> { line.strip_prefix(OFF).or_else(|| line.strip_prefix(OLD_CRON_OFF)) }
const OFF: &str = "#hunt-off# ";
const LAUNCHCTL: &str = "/bin/launchctl";
const CRONTAB: &str = "/usr/bin/crontab";
const PLUTIL: &str = "/usr/bin/plutil";
const KEEP: usize = 10;
/// How long a job may take to stop: launchd kills one that ignores it after 20s
const STOPS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 25 });

/// `launchctl list`: label -> (pid, last exit status)
pub fn parse_list(out: &str) -> HashMap<String, (Option<i64>, Option<i64>)> {
    out.lines().skip(1).filter_map(|l| {
        let mut f = l.split('\t');
        let (pid, st, label) = (f.next()?, f.next()?, f.next()?);
        Some((label.to_string(), (pid.parse().ok(), st.parse().ok())))
    }).collect()
}

/// One launchd plist (as JSON) as a row
pub fn launchd_job(d: &Value, path: &str, scope: &str, list: &HashMap<String, (Option<i64>, Option<i64>)>) -> Value {
    let stem = Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let label = d["Label"].as_str().unwrap_or(&stem).to_string();
    let args: Vec<&str> = d["ProgramArguments"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    // Program, when set, is what runs; ProgramArguments[0] is then only argv[0]
    let program = match d["Program"].as_str() {
        Some(p) => std::iter::once(p).chain(args.iter().skip(1).copied()).collect::<Vec<_>>().join(" "),
        None => args.join(" "),
    };
    // launchd reads a relative log path from WorkingDirectory, else /
    let log = |k: &str| d[k].as_str().map(|p| Path::new(d["WorkingDirectory"].as_str().unwrap_or("/")).join(p).to_string_lossy().into_owned());
    let mut schedule = json!({});
    if !d["StartCalendarInterval"].is_null() { schedule["calendar"] = d["StartCalendarInterval"].clone(); }
    if let Some(n) = d["StartInterval"].as_i64().or_else(|| d["StartInterval"].as_str().and_then(|s| s.parse().ok())) { schedule["interval"] = json!(n); }
    // plutil's per-key raw fallback (plists the crate rejects) gives scalars as strings
    let flag = |v: &Value| match v { Value::String(s) => Some(json!(s == "true")), Value::Null => None, v => Some(v.clone()) };
    if flag(&d["RunAtLoad"]) == Some(json!(true)) { schedule["runAtLoad"] = json!(true); }
    if let Some(k) = flag(&d["KeepAlive"]).filter(|k| *k != json!(false)) { schedule["keepAlive"] = k; }
    // `launchctl list` only sees the user's domain: daemons stay unknown
    let seen = (scope != "daemon").then(|| list.get(&label));
    json!({
        "id": short_hash(&format!("launchd:{path}")), "kind": "launchd", "scope": scope, "label": label, "path": path,
        "program": program, "args": d["ProgramArguments"].clone(), "hasProgram": !d["Program"].is_null(), "schedule": schedule,
        "loaded": seen.map(|s| s.is_some()), "pid": seen.flatten().and_then(|s| s.0), "lastExit": seen.flatten().and_then(|s| s.1),
        "stdout": log("StandardOutPath"), "stderr": log("StandardErrorPath"),
        "cwd": d["WorkingDirectory"].clone(), "env": d["EnvironmentVariables"].clone(),
    })
}

/// `crontab -l`: one row per job line; comments, blanks and VAR=value lines are skipped.
/// A line Hunt disabled (`OFF` prefix) is listed as not loaded
pub fn parse_crontab(text: &str) -> Vec<Value> {
    text.lines().enumerate().filter_map(|(i, l)| cron_row(i, l)).collect()
}

/// A crontab line (OFF prefix allowed) as (schedule fields, command text as written). The command keeps its spacing
fn cron_split(l: &str) -> (usize, &str) {
    let l = l.trim(); let l = cron_off(l).unwrap_or(l).trim();
    let n = if l.starts_with('@') { 1 } else { 5 };
    let mut rest = l;
    for _ in 0..n { rest = rest.trim_start(); rest = &rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..]; }
    (n, rest.trim())
}

fn cron_row(i: usize, l: &str) -> Option<Value> {
    let (l, on) = match cron_off(l.trim()) { Some(r) => (r.trim(), false), None => (l.trim(), true) };
    if l.is_empty() || l.starts_with('#') { return None; }
    let n = if l.starts_with('@') { 1 } else { 5 };
    let f: Vec<&str> = l.split_whitespace().collect();
    if f.len() <= n || f[0].contains('=') { return None; }
    let rest = cron_split(l).1;
    // cron turns a bare % into a newline: commands are stored with \% and shown without
    let (when, cmd) = (f[..n].join(" "), rest.trim().replace("\\%", "%"));
    let mut row = json!({
        "id": short_hash(&format!("cron:{i}:{l}")), "kind": "cron", "scope": "user", "label": cmd, "name": cmd, "origin": "You", "path": null,
        "program": cmd, "schedule": { "cron": when }, "loaded": on, "pid": null, "lastExit": null, "stdout": null, "stderr": null,
    });
    if bare_percent(rest) { row["barePercent"] = json!(true); }
    Some(row)
}

/// A % cron reads as a newline: what follows the first one is the command's input
fn bare_percent(cmd: &str) -> bool {
    let mut esc = false;
    cmd.chars().any(|c| { let bare = c == '%' && !esc; esc = c == '\\' && !esc; bare })
}

/// A user LaunchAgent an app installed (helpers, updaters), not one of your own: it runs from
/// under ~/Library (not LaunchAgents), /Library/Application Support or inside an .app, or its label
/// is an installed app's bundle ID or one under it (`<id>.helper`). A shell `-c` job (what Hunt writes) never is
pub fn is_app(d: &Value, home: &Path, ids: &HashSet<String>) -> bool {
    // only the exact forms Hunt writes are surely yours; any other wrapper still gets the label check
    if d["Program"].is_null() && d["ProgramArguments"].as_array().and_then(|a| sh_cmd(a)).is_some() { return false; }
    let (prog, shell) = runs(d);
    let (prog, lib) = (expand(home, &prog), home.join("Library"));
    // a shell -c line names no folder of its own: only its label can tell
    let shell_c = shell && d["ProgramArguments"][1] == "-c";
    if !shell_c && ((prog.starts_with(&lib) && !prog.starts_with(lib.join("LaunchAgents"))) || prog.starts_with("/Library/Application Support")
        || prog.to_string_lossy().contains(".app/Contents/")) { return true; }
    // the label and each of its dot-prefixes: com.x.app.helper, com.x.app, com.x
    let label = d["Label"].as_str().unwrap_or("").to_lowercase();
    let mut l = label.as_str();
    loop { if ids.contains(l) { return true; } match l.rfind('.') { Some(i) => l = &l[..i], None => return false } }
}

/// `~/x` under `home`; anything else as is
fn expand(home: &Path, p: &str) -> PathBuf { match p.strip_prefix("~/") { Some(r) => home.join(r), None => PathBuf::from(p) } }

/// A label's tail as words: com.google.keystone.agent -> "Keystone agent", sh.atuin.daemon -> "Atuin daemon"
/// (the reverse-DNS top level goes, the vendor too when more than two parts are left). Vendor: the part after the top level, title-cased
pub fn label_words(label: &str) -> (String, Option<String>) {
    let parts: Vec<&str> = label.split('.').filter(|p| !p.is_empty()).collect();
    let (rest, vendor) = match parts.len() {
        0 | 1 => (&parts[..], None),
        // two parts (atuin.daemon): both name it, the first is the vendor unless it's a local/user word
        2 => (&parts[..], Some(parts[0]).filter(|v| !["local", "user", "my", "me", "home", "personal", "localhost"].contains(&v.to_lowercase().as_str()))),
        3 => (&parts[1..], Some(parts[1])), _ => (&parts[2..], Some(parts[1])) };
    let name = cap(&rest.join(" ").replace(['-', '_'], " "));
    let name = if name.is_empty() { label.to_string() } else { name };
    let vendor = vendor.map(cap).filter(|v| !v.eq_ignore_ascii_case(&name));
    (name, vendor)
}

/// What the list will call a new job with this label (a shell job: derive_name's label-only paths)
pub fn label_name(label: &str) -> String {
    if let Some(r) = label.strip_prefix("dev.hunt.").or_else(|| label.strip_prefix(OLD_PREFIX)) { return label_words(r).0; }
    if let Some(f) = label.strip_prefix("homebrew.mxcl.") { return f.into(); }
    label_words(label).0
}

fn cap(s: &str) -> String { let mut c = s.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() }

/// (friendly name, who made it) from what's on disk, no processes. `Err` carries the fallback when only
/// the installing package (pkgutil) could still tell. `exe` is the program that runs (~/ allowed), `app` the row's is_app flag
pub fn derive_name(label: &str, exe: &str, home: &Path, user: bool, app: bool, shell: bool) -> Result<(String, String), (String, String)> {
    let (words, vendor) = label_words(label);
    let vendor = vendor.unwrap_or_default();
    if label.starts_with("dev.hunt.") || label.starts_with(OLD_PREFIX) { return Ok((label_name(label), "Hunt".into())); }
    if label.starts_with("homebrew.mxcl.") { return Ok((label_name(label), "Homebrew".into())); }
    // a shell job in your LaunchAgents is yours, whatever it calls
    let mine = user && !app;
    if shell { return Ok((label_name(label), if mine { "You".into() } else { vendor })); }
    let exe = expand(home, exe);
    let real = if exe.is_absolute() { std::fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone()) } else { exe.clone() };
    let rs = real.to_string_lossy();
    // the outermost bundle: a helper .app inside Foo.app is Foo's
    if let Some(i) = rs.find(".app/") {
        let n = Path::new(&rs[..i + 4]).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        return Ok((n.clone(), n));
    }
    // a Homebrew formula names the job only when the label ends in it: node running your script stays yours
    for pre in ["/opt/homebrew/", "/usr/local/Cellar/", "/usr/local/opt/"] {
        let Some(r) = rs.strip_prefix(pre) else { continue };
        let seg: Vec<&str> = r.split('/').collect();
        let f = if pre == "/opt/homebrew/" { seg.iter().position(|s| *s == "Cellar" || *s == "opt").and_then(|i| seg.get(i + 1)).copied() } else { seg.first().copied() };
        if f.is_some_and(|f| label.rsplit('.').next().is_some_and(|l| l.eq_ignore_ascii_case(f))) { return Ok((f.unwrap().into(), "Homebrew".into())); }
    }
    // an interpreter running a script: pkgutil would only name the interpreter's package
    let base = real.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if ["sh", "bash", "zsh", "env", "node", "ruby", "perl"].contains(&base.as_str()) || base.starts_with("python") {
        return Ok((words, if mine { "You".into() } else { vendor }));
    }
    if let Ok(r) = exe.strip_prefix(home).or_else(|_| real.strip_prefix(home)) {
        let top = r.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        // ~/.atuin/bin/atuin is atuin's; ~/Library/... is whoever's label it is; the rest is yours unless an app put it there
        if let Some(t) = top.strip_prefix('.').filter(|t| !t.is_empty() && label.to_lowercase().contains(&t.to_lowercase())) { return Ok((words, cap(t))); }
        return Ok((words, if top == "Library" || !mine { vendor } else { "You".into() }));
    }
    if real.is_absolute() && real.exists() { Err((words, vendor)) } else { Ok((words, vendor)) }
}

/// What a plist runs, and whether it's a shell job (sh/zsh/bash -c or a script, Hunt's perl timeout
/// wrapper included): then the program is the script or the command's first word
pub fn runs(d: &Value) -> (String, bool) {
    let a = d["ProgramArguments"].as_array().cloned().unwrap_or_default();
    let s: Vec<&str> = a.iter().filter_map(|x| x.as_str()).collect();
    if d["Program"].is_null() {
        if let Some((c, _)) = sh_cmd(&a) { return (first_word(&c).unwrap_or_default(), true); }
        if s.len() >= 2 && ["/bin/sh", "/bin/zsh", "/bin/bash"].contains(&s[0]) {
            return (if s[1] == "-c" { s.get(2).and_then(|c| first_word(c)).unwrap_or_default() } else { s[1].into() }, true);
        }
    }
    (d["Program"].as_str().or(s.first().copied()).unwrap_or("").into(), false)
}

/// A row waiting on pkgutil: (row index, cache key, program mtime, resolved program path)
type Pending = (usize, String, Option<std::time::SystemTime>, String);

/// Adds `name` and `origin` to launchd rows from their plists (`plists`, keyed by path). Cached per label,
/// program, its mtime and the app flag; rows only pkgutil can settle come back pending, holding the fallback
pub fn name_rows(rows: &mut [Value], plists: &Cache, home: &Path, names: &mut Cache) -> Vec<Pending> {
    let (mut seen, mut todo) = (HashSet::new(), vec![]);
    for (n, j) in rows.iter_mut().enumerate() {
        let Some((_, d)) = j["path"].as_str().and_then(|p| plists.get(p)) else { continue };
        let (exe, shell) = runs(d);
        let (label, app) = (j["label"].as_str().unwrap_or("").to_string(), j["app"] == true);
        let key = format!("{label}\0{exe}\0{app}");
        let full = expand(home, &exe);
        let mtime = std::fs::metadata(&full).and_then(|m| m.modified()).ok();
        seen.insert(key.clone());
        // a failed probe is cached with `retry`: tried again after it, so the next rows get their turn meanwhile
        if names.get(&key).is_none_or(|c| c.0 != mtime || c.1["retry"].as_i64().is_some_and(|t| crate::util::now_ms() >= t)) {
            match derive_name(&label, &exe, home, j["scope"] == "user", app, shell) {
                Ok((nm, o)) => { names.insert(key.clone(), (mtime, json!({ "name": nm, "origin": o }))); }
                Err((nm, o)) => { j["name"] = json!(nm); j["origin"] = json!(o);
                    todo.push((n, key, mtime, std::fs::canonicalize(&full).unwrap_or(full).to_string_lossy().into_owned())); continue }
            }
        }
        j["name"] = names[&key].1["name"].clone();
        j["origin"] = names[&key].1["origin"].clone();
    }
    names.retain(|k, _| seen.contains(k));
    todo
}

/// pkgutil for the pending rows, all at once, each capped at 1s by `probe`. An answer (exit 0, with or
/// without a pkgid) is cached; a failure keeps the fallback and is retried in 10 minutes
pub async fn probe_rows<F, Fut>(rows: &mut [Value], todo: Vec<Pending>, names: &mut Cache, probe: F)
where F: Fn(String) -> Fut, Fut: std::future::Future<Output = Out> {
    let mut todo = todo;
    todo.truncate(32); // ponytail: at most 32 pkgutil processes a scan; the rest settle on later scans
    let outs = futures_util::future::join_all(todo.iter().map(|t| probe(t.3.clone()))).await;
    for ((n, key, mtime, _), o) in todo.into_iter().zip(outs) {
        if o.code != 0 { names.insert(key, (mtime, json!({ "name": rows[n]["name"], "origin": rows[n]["origin"], "retry": crate::util::now_ms() + 600_000 }))); continue; }
        if let Some(id) = o.stdout.lines().find_map(|l| l.strip_prefix("pkgid: ")) { rows[n]["origin"] = json!(label_words(id.trim()).1.unwrap_or_else(|| id.trim().into())); }
        names.insert(key, (mtime, json!({ "name": rows[n]["name"], "origin": rows[n]["origin"] })));
    }
}

// A parked plist is shared by all backend data directories. The journal also
// covers interruptions before the old plist has been parked.
fn pending_handoff(dir: &Path, data: &Path, label: &str) -> std::io::Result<bool> {
    let Some(suffix) = label.strip_prefix("dev.hunt.").or_else(|| label.strip_prefix(OLD_PREFIX)) else { return Ok(false) };
    if !valid_label(label) { return Ok(false); }
    let old = format!("{OLD_PREFIX}{suffix}");
    Ok(dir.join(format!("{old}.handoff")).try_exists()? ||
        (data.join(format!(".handoff-{old}")).try_exists()? && dir.join(format!("{old}.plist")).try_exists()?))
}

fn handoff_labels<'a>(list: &'a str, old: &str, new: &str) -> ApiResult<(Option<&'a str>, bool)> {
    let mut lines = list.lines();
    if lines.next() != Some("PID\tStatus\tLabel") {
        return Err(ApiErr::bad("Could not determine launchd job state"));
    }
    let pid = |name: &str| lines.clone().find_map(|line| {
        let (pid, rest) = line.split_once('\t')?;
        let (_, job) = rest.split_once('\t')?;
        (job == name).then_some(pid)
    });
    Ok((pid(old), pid(new).is_some()))
}

fn write_handoff_intent(pending: &Path, intent: (bool, bool, bool), replace: bool) -> ApiResult<()> {
    let dir = pending.parent().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
    serde_json::to_writer(&mut file, &intent).map_err(|e| ApiErr::bad(e.to_string()))?;
    file.as_file().sync_all().map_err(io)?;
    if replace { file.persist(pending) } else { file.persist_noclobber(pending) }.map_err(|e| io(e.error))?;
    std::fs::File::open(dir).and_then(|f| f.sync_all()).map_err(io)
}

fn guard_handoff(dir: &Path, data: &Path, label: &str) -> ApiResult<()> {
    if pending_handoff(dir, data, label).map_err(io)? {
        return Err(ApiErr::new(409, "Job rename pending. Log out and reopen Hunt after signing in."));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
/// Every plist in the three launchd folders. `home` is passed in so tests can point it elsewhere
pub fn launchd_jobs(home: &Path, data: &Path, list: &HashMap<String, (Option<i64>, Option<i64>)>, cache: &mut Cache, ids: &HashSet<String>) -> Vec<Value> {
    let dirs = [(home.join("Library/LaunchAgents"), "user"), ("/Library/LaunchAgents".into(), "system-agent"), ("/Library/LaunchDaemons".into(), "daemon")];
    let (mut out, mut seen) = (vec![], HashSet::new());
    for (dir, scope) in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "plist")).collect();
        paths.sort();
        for p in paths {
            let (key, mtime) = (p.to_string_lossy().into_owned(), std::fs::metadata(&p).and_then(|m| m.modified()).ok());
            if cache.get(&key).is_none_or(|c| c.0 != mtime) { let d = plist_json(&p, &KEYS);
                cache.insert(key.clone(), (mtime, KEYS.iter().filter(|k| !d[**k].is_null()).map(|k| (k.to_string(), d[*k].clone())).collect())); }
            let mut row = launchd_job(&cache[&key].1, &key, scope, list);
            if scope == "user" {
                row["app"] = json!(is_app(&cache[&key].1, home, ids));
                if pending_handoff(&dir, data, row["label"].as_str().unwrap_or("")).unwrap_or(true) {
                    row["pendingHandoff"] = json!(true);
                }
            }
            out.push(row);
            seen.insert(key);
        }
    }
    cache.retain(|k, _| seen.contains(k));
    out
}

impl Jobs {
    #[cfg(target_os = "macos")]
    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        let jobs = if c.demo { c.demo_data.get("jobs")["jobs"].as_array().cloned().unwrap_or_default() } else {
            let (list, cron) = tokio::join!(run(LAUNCHCTL, &["list"], T), run(CRONTAB, &["-l"], T));
            let listed = list.code == 0;
            let list = parse_list(&list.stdout);
            let h = self.home.clone();
            let data = c.data.clone();
            let mut cache = std::mem::take(&mut *self.plists.lock().unwrap());
            let mut names = std::mem::take(&mut *self.names.lock().unwrap());
            let (mut jobs, cache, todo, mut names) = tokio::task::spawn_blocking(move || {
                let mut j = launchd_jobs(&h, &data, &list, &mut cache, &bundle_ids(&app_dirs()));
                let todo = name_rows(&mut j, &cache, &h, &mut names); (j, cache, todo, names) }).await.unwrap_or_default();
            probe_rows(&mut jobs, todo, &mut names, |p| async move { run("/usr/sbin/pkgutil", &["--file-info", &p], crate::util::SEC).await }).await;
            *self.names.lock().unwrap() = names;
            *self.plists.lock().unwrap() = cache;
            // launchctl failed: keep what the last scan knew rather than calling every job "not loaded"
            if !listed {
                let last = self.last.lock().unwrap();
                for j in jobs.iter_mut().filter(|j| j["scope"] != "daemon") {
                    let prev = last.iter().find(|x| x["id"] == j["id"]);
                    for k in ["loaded", "pid", "lastExit"] { j[k] = prev.map(|x| x[k].clone()).unwrap_or(Value::Null); }
                }
            }
            if cron.code == 0 { jobs.extend(parse_crontab(&cron.stdout)); }
            Self::mark_recipes(&c.data, &mut jobs);
            jobs
        };
        *self.last.lock().unwrap() = jobs.clone();
        // the schedulers a new job can use: launchd always, cron when crontab is installed
        let cron = Path::new(CRONTAB).is_file();
        Ok(json!({ "jobs": jobs, "schedulers": if cron { json!(["launchd", "cron"]) } else { json!(["launchd"]) } }))
    }

    pub(super) fn quiet(name: &str) -> bool {
        matches!(name, "detail" | "reveal" | "probe" | "which" | "complete" | "dryrun" | "pick" | "try" | "log" | "recipes" | "recipeCheck" | "recipeTry") || cfg!(target_os = "linux") && name == "preview"
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        let w: fn(&Self, &Path, &Value) -> ApiResult<Value> = source_action! { name;
            "detail" => return self.detail(c, p).await,
            "reveal" => return self.reveal(c, p).await,
            "probe" => return Ok(self.probe(c)),
            "which" => return Ok(self.which(p)),
            #[cfg(target_os = "linux")]
            "preview" => return if c.demo { Ok(json!({ "text": "" })) } else { self.preview(p) },
            "complete" => return Ok(if c.demo { json!({ "items": [] }) } else { self.complete(p) }),
            "name" => return Ok(json!({ "name": label_name(p["label"].as_str().unwrap_or("")) })),
            "dryrun" => return tokio::task::block_in_place(|| self.dryrun(p, c.demo)),
            "recipes" => return Ok(json!({ "missing": tokio::task::block_in_place(|| self.recipe_missing(c.demo)) })),
            "recipeCheck" => return tokio::task::block_in_place(|| self.recipe_check(p, c.demo)),
            "recipeTry" if c.demo => return Ok(recipes::demo_dry(p)),
            "pick" | "try" | "tryStop" | "log" if c.demo => return Err(ApiErr::new(403, "Disabled in demo mode")),
            "pick" => return self.pick(p).await,
            "log" => return self.open_log(p).await,
            "try" | "recipeTry" => {
                // off the async workers: a run can take minutes
                let (s, secs) = if name == "try" { self.try_script(p) } else { self.recipe_dry(p) }?;
                // a run just stopped needs a moment to end
                let Ok(one) = tokio::time::timeout(Duration::from_secs(3), TRY_ONE.lock()).await else { return Err(ApiErr::new(409, "Another test run is still going. Stop it or let it finish")) };
                let (t, id) = (self.tryer.clone(), p["run"].as_str().unwrap_or("").to_string());
                let o = tokio::task::spawn_blocking(move || { let _one = one; run_try(&id, || t(&s, secs)) }).await.unwrap_or_default();
                return Ok(json!({ "code": o.code, "stdout": o.stdout, "stderr": o.stderr }));
            }
            "tryStop" => { stop_try(p["run"].as_str().unwrap_or("")); return Ok(json!({})); }
            "create" => Self::create, "save" => Self::save, "toggle" => Self::toggle, "delete" => Self::delete, "run" => Self::run_now, "bulk" => Self::bulk,
        };
        // demo mode never gets here (server.rs refuses jobs writes), but say no twice
        if c.demo { return Err(ApiErr::new(403, "Disabled in demo mode")); }
        tokio::task::block_in_place(|| w(self, &c.data, p))
    }

    #[cfg(target_os = "macos")]
    /// Show the job's plist in Finder
    async fn reveal(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        let path = j["path"].as_str().filter(|x| x.ends_with(".plist")).ok_or_else(|| ApiErr::bad("No plist for this job"))?;
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        if !Path::new(path).exists() { return Err(ApiErr::gone("It's gone")); }
        let o = run("/usr/bin/open", &["-R", path], T).await;
        if o.code != 0 { return Err(ApiErr::new(500, format!("Couldn't show it in Finder: {}", o.stderr.trim()))); }
        Ok(json!({}))
    }

    #[cfg(target_os = "macos")]
    async fn detail(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        if j["kind"] != "launchd" { return Ok(json!({})); }
        if c.demo {
            let state = if j["pid"].is_null() { "not running" } else { "running" };
            return Ok(json!({ "print": format!("{} = {{\n\tstate = {state}\n}}", j["label"].as_str().unwrap_or("")), "stdout": "", "stderr": "" }));
        }
        let label = j["label"].as_str().unwrap_or("");
        let uid = unsafe { libc::getuid() };
        let mut out = run(LAUNCHCTL, &["print", &if j["scope"] == "daemon" { format!("system/{label}") } else { format!("gui/{uid}/{label}") }], T).await;
        // no GUI session (over SSH): the agent lives in the user domain
        if out.code != 0 && j["scope"] != "daemon" { out = run(LAUNCHCTL, &["print", &format!("user/{uid}/{label}")], T).await; }
        let (o, e) = (j["stdout"].as_str().map(String::from), j["stderr"].as_str().map(String::from));
        // a FIFO or device would block or never end: regular files only
        let log = |p: Option<String>| p.map(|p| match std::fs::metadata(&p) { Err(e) if e.kind() == std::io::ErrorKind::NotFound => "Not written yet".to_string(), m if !m.as_ref().is_ok_and(|m| m.is_file()) => format!("{p} is not a regular file"), _ => crate::server::tail(&p, 8192).map(|t| t.1).unwrap_or_else(|e| format!("Can't read {p}: {e}")) });
        let (stdout, stderr) = tokio::task::spawn_blocking(move || (log(o), log(e))).await.unwrap_or_default();
        Ok(json!({
            "print": if out.code == 0 { out.stdout } else { format!("Not loaded ({})", out.stderr.trim()) },
            "stdout": stdout, "stderr": stderr,
        }))
    }
}

fn io(e: std::io::Error) -> ApiErr { ApiErr::new(500, e.to_string()) }

pub fn valid_label(l: &str) -> bool { !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) }

/// A crontab line enabled (Hunt's OFF prefix removed) or disabled (prefixed); already so stays as is
fn cron_toggle_line(l: &str, on: bool) -> String {
    match cron_off(l.trim_start()) {
        Some(rest) if on => rest.to_string(),
        None if !on => format!("{OFF}{l}"),
        _ => l.to_string(),
    }
}

fn cron_cmd(c: &str) -> String { c.replace('%', "\\%") }

fn command(p: &Value) -> ApiResult<String> {
    let c = p["command"].as_str().unwrap_or("").trim();
    if c.is_empty() || c.contains(['\n', '\r']) { return Err(ApiErr::bad("Give it a one-line command")); }
    Ok(c.to_string())
}

/// The schedule keys a form can set on a plist, checked
fn launchd_schedule(s: &Value) -> ApiResult<serde_json::Map<String, Value>> {
    let bad = || ApiErr::bad("That schedule doesn't fit launchd");
    let mut out = serde_json::Map::new();
    for (k, v) in s.as_object().ok_or_else(bad)? {
        match k.as_str() {
            "StartInterval" => { out.insert(k.clone(), json!(v.as_u64().filter(|n| *n > 0).ok_or_else(bad)?)); }
            "RunAtLoad" | "KeepAlive" if *v == json!(true) => { out.insert(k.clone(), v.clone()); }
            "StartCalendarInterval" => {
                // one dict, or a list of them (weekly on several days, every N hours)
                let list = match v { Value::Array(a) if !a.is_empty() && a.len() <= 64 => a.clone(), Value::Object(_) => vec![v.clone()], _ => return Err(bad()) };
                for c in &list {
                    for (ck, cv) in c.as_object().ok_or_else(bad)? {
                        let max = match ck.as_str() { "Minute" => 59, "Hour" => 23, "Day" => 31, "Weekday" => 7, "Month" => 12, _ => return Err(bad()) };
                        if cv.as_u64().is_none_or(|n| n > max) { return Err(bad()); }
                    }
                }
                out.insert(k.clone(), v.clone());
            }
            _ => return Err(bad()),
        }
    }
    if out.is_empty() { Err(bad()) } else { Ok(out) }
}

fn cron_expr(s: &Value) -> ApiResult<String> {
    let e = s.as_str().unwrap_or("").trim();
    if e.is_empty() { return Err(ApiErr::bad("Enter a cron expression")); }
    let ok = if e.starts_with('@') { matches!(e, "@reboot" | "@hourly" | "@daily" | "@midnight" | "@weekly" | "@monthly" | "@yearly" | "@annually") }
        else { let f: Vec<_> = e.split_whitespace().collect(); f.len() == 5 && f.iter().all(|x| x.chars().all(|c| c.is_ascii_alphanumeric() || "*/,-".contains(c))) };
    if ok { Ok(e.split_whitespace().collect::<Vec<_>>().join(" ")) } else { Err(ApiErr::bad("That isn't a cron schedule")) }
}

const ALARM: &str = "alarm shift; exec @ARGV";

/// What a job runs: `/bin/sh -c cmd`, or with a timeout, perl's alarm in front of it (macOS has no timeout(1))
fn argv(cmd: &str, timeout: u64) -> Value {
    if timeout == 0 { json!(["/bin/sh", "-c", cmd]) } else { json!(["/usr/bin/perl", "-e", ALARM, timeout.to_string(), "/bin/sh", "-c", cmd]) }
}

/// The command and timeout back out of ProgramArguments that `argv` wrote; None for any other argv
pub fn sh_cmd(a: &[Value]) -> Option<(String, u64)> {
    let s: Vec<&str> = a.iter().map(|x| x.as_str()).collect::<Option<_>>()?;
    match s.as_slice() {
        ["/bin/sh", "-c", c] => Some((c.to_string(), 0)),
        ["/usr/bin/perl", "-e", ALARM, t, "/bin/sh", "-c", c] => Some((c.to_string(), t.parse().ok()?)),
        _ => None,
    }
}

/// Library folders a clean may reach into; the rest of ~/Library holds mail, messages, app data
const LIB_OK: [&str; 3] = ["Library/Caches", "Library/Logs", "Library/Developer/Xcode/DerivedData"];
/// Never cleaned, at any depth: your files, synced files and keys
const NEVER: [&str; 9] = ["Documents", "Desktop", "Pictures", "Movies", "Music", "Applications", ".ssh", ".gnupg", "Library"];

#[cfg(target_os = "macos")]
/// The one gate for a folder a clean job empties. Resolved first (symlinks and `..`), then: /tmp, or a
/// folder strictly inside home that isn't in Documents, Desktop, Pictures, Movies, Music, ~/.ssh, ~/.gnupg,
/// anything iCloud or CloudStorage, a .photoslibrary bundle, or ~/Library beyond Caches, Logs and DerivedData
pub fn clean_dir(home: &Path, dir: &str) -> ApiResult<PathBuf> {
    let refuse = |why: &str| ApiErr::new(403, format!("Hunt won't schedule a clean of that folder: {why}"));
    if dir.contains(['\n', '\r']) { return Err(refuse("one line only")); }
    let dir = dir.trim();
    if dir.is_empty() { return Err(refuse("pick a folder")); }
    let raw = match dir.strip_prefix("~/") { Some(r) => home.join(r), None if dir == "~" => home.to_path_buf(), None => PathBuf::from(dir) };
    if !raw.is_absolute() { return Err(refuse("give a full path")); }
    let real = raw.canonicalize().map_err(|_| refuse("it doesn't exist"))?;
    if !real.is_dir() { return Err(refuse("it isn't a folder")); }
    let tmp = Path::new("/tmp").canonicalize().unwrap_or_else(|_| "/private/tmp".into());
    if real.starts_with(&tmp) { return if real == tmp { Err(refuse("only folders inside /tmp, not /tmp itself")) } else { repo_ok(&real, &tmp).map(|_| real).map_err(|w| refuse(w)) }; }
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let rel = real.strip_prefix(&home).map_err(|_| refuse("only folders in your home or /tmp"))?;
    if rel.as_os_str().is_empty() { return Err(refuse("that's your whole home folder")); }
    let names: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if names.iter().any(|n| n.ends_with(".photoslibrary") || n == "CloudStorage" || n == "Mobile Documents") { return Err(refuse("it holds photos or synced files")); }
    if names[0].starts_with('.') && ![".cache", ".npm", ".pnpm-store"].contains(&names[0].as_str()) { return Err(refuse("dot-folders in your home hold settings and keys")); }
    if !LIB_OK.iter().any(|ok| rel.starts_with(ok)) && NEVER.contains(&names[0].as_str()) { return Err(refuse("it holds your own files")); }
    repo_ok(&real, &home).map_err(|w| refuse(w))?;
    Ok(real)
}

fn repo_ok(dir: &Path, top: &Path) -> Result<(), &'static str> {
    if in_repo(dir, top) { Err("it is or is inside a git repository") } else { Ok(()) }
}

/// A git repository at `dir`, above it (up to `top`) or anywhere below it. Symlinks aren't followed
/// `dir` is a git repository or inside one, below `top` (a dotfiles repo at ~ itself doesn't count).
/// Repos further down are left to the clean itself: its find prunes them
fn in_repo(dir: &Path, top: &Path) -> bool {
    dir.ancestors().take_while(|a| a.starts_with(top) && *a != top).any(|a| a.join(".git").exists())
}

/// The tools the Clean template offers, and what Backup can use: name -> where it is
const TOOLS: [&str; 11] = ["pnpm", "npm", "yarn", "brew", "go", "pip3", "docker", "rsync", "restic", "git", "ditto"];

/// Copy `bytes` to <data>/jobs-backup/<key>.<ns>.bak and keep the newest KEEP for that key
pub fn backup(data: &Path, key: &str, bytes: &[u8]) -> ApiResult<()> { backup_in(&data.join("jobs-backup"), key, bytes) }
pub fn backup_in(dir: &Path, key: &str, bytes: &[u8]) -> ApiResult<()> {
    std::fs::create_dir_all(dir).map_err(io)?;
    let mut ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let name = |ns: u128| dir.join(format!("{key}.{ns:020}.bak"));
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
    std::io::Write::write_all(&mut staged, bytes).map_err(io)?;
    staged.as_file().sync_all().map_err(io)?;
    if std::fs::read(staged.path()).map_err(io)? != bytes { return Err(ApiErr::bad("Could not verify the backup")); }
    loop {
        match staged.persist_noclobber(name(ns)) {
            Ok(_) => break,
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => { staged = e.file; ns += 1; }
            Err(e) => return Err(io(e.error)),
        }
    }
    std::fs::File::open(dir).and_then(|f| f.sync_all()).map_err(io)?;
    let mut old: Vec<_> = std::fs::read_dir(dir).map_err(io)?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(key)?.strip_prefix('.')?.strip_suffix(".bak"))
            .is_some_and(|t| t.len() == 20 && t.bytes().all(|b| b.is_ascii_digit()))).collect();
    old.sort();
    for p in &old[..old.len().saturating_sub(KEEP)] { let _ = std::fs::remove_file(p); }
    Ok(())
}

// Both naming schemes were used for migration backups. Ordinary job backups
// have their own namespace and retention policy.
fn migration_backups(data: &Path) -> ApiResult<Vec<(String, PathBuf)>> {
    let directory = data.join("jobs-backup");
    match directory.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(ApiErr::bad("Expected a job backup directory")),
        Err(e) => return Err(io(e)),
    }
    let mut result = Vec::new();
    for entry in std::fs::read_dir(directory).map_err(io)? {
        let entry = entry.map_err(io)?;
        if !entry.file_type().map_err(io)?.is_file() { continue; }
        let filename = entry.file_name();
        let Some((label, stamp)) = filename.to_str().and_then(|n|
            n.strip_prefix("migration.")?.strip_suffix(".bak")?.rsplit_once('.')) else { continue };
        let Some(suffix) = label.strip_prefix(OLD_PREFIX).or_else(|| label.strip_prefix("dev.hunt.")) else { continue };
        if valid_label(suffix) && stamp.len() == 20 && stamp.bytes().all(|b| b.is_ascii_digit()) {
            result.push((format!("{OLD_PREFIX}{suffix}"), entry.path()));
        }
    }
    Ok(result)
}

fn domain() -> String { format!("gui/{}", unsafe { libc::getuid() }) }

impl Jobs {
    fn job(&self, p: &Value) -> ApiResult<Value> {
        let id = p["id"].as_str().unwrap_or("");
        self.last.lock().unwrap().iter().find(|j| j["id"] == id).cloned().ok_or_else(|| super::gone("That job is gone"))
    }

    /// The one gate for a plist path: only a user job, only a file directly in <home>/Library/LaunchAgents
    /// once symlinks and `..` are resolved. Returns the resolved path
    fn guard(&self, scope: &str, path: &Path) -> ApiResult<PathBuf> {
        let refuse = || ApiErr::new(403, "Hunt only changes your own LaunchAgents");
        if scope != "user" { return Err(refuse()); }
        let root = self.home.join("Library/LaunchAgents").canonicalize().map_err(|_| refuse())?;
        let name = path.file_name().filter(|n| n.to_str().is_some_and(|n| n.ends_with(".plist"))).ok_or_else(refuse)?;
        let parent = path.parent().ok_or_else(refuse)?.canonicalize().map_err(|_| refuse())?;
        let real = if path.symlink_metadata().is_ok() { path.canonicalize().map_err(|_| refuse())? } else { parent.join(name) };
        if parent != root || real.parent() != Some(root.as_path()) { return Err(refuse()); }
        Ok(real)
    }

    /// The shared write: every plist write (Some) or removal (None) goes through here
    fn write(&self, scope: &str, path: &Path, bytes: Option<&[u8]>) -> ApiResult<()> {
        let real = self.guard(scope, path)?;
        let Some(b) = bytes else { return std::fs::remove_file(&real).map_err(io) };
        // whole or not at all: a full disk or a crash must not leave launchd half a job. The name keeps launchd from reading it
        let tmp = real.with_extension("plist.hunt-tmp");
        let mode = std::fs::metadata(&real).map_or_else(|_| std::os::unix::fs::PermissionsExt::from_mode(0o644), |m| m.permissions());
        crate::util::write_private(&tmp, b).and_then(|_| std::fs::set_permissions(&tmp, mode)).and_then(|_| std::fs::rename(&tmp, &real))
            .or_else(|e| {
                let _ = std::fs::remove_file(&tmp);
                // a folder that takes no new files, around a job that can still be changed
                if e.kind() == std::io::ErrorKind::PermissionDenied && real.exists() { std::fs::write(&real, b) } else { Err(e) }
            }).map_err(io)
    }

    /// A plist dict written as XML by `plutil -convert xml1`, through the same guard
    fn write_plist(&self, path: &Path, d: &serde_json::Map<String, Value>) -> ApiResult<()> {
        let text = serde_json::to_string(d).map_err(|e| ApiErr::new(500, e.to_string()))?;
        let xml = self.call(PLUTIL, &["-convert", "xml1", "-o", "-", "-"], Some(&text))?.stdout;
        if xml.is_empty() { return Err(ApiErr::new(500, "plutil gave no plist back")); }
        self.write("user", path, Some(xml.as_bytes()))
    }

    fn call(&self, file: &str, args: &[&str], stdin: Option<&str>) -> ApiResult<Out> { checked(file, args, (self.runner)(file, args, stdin)) }

    /// What launchd has under this label, None when nothing. Anything but its plain "Could not find
    /// service" (a timeout, output Hunt can't read) says nothing about the job, so it's an error
    fn printed(&self, label: &str) -> ApiResult<Option<String>> {
        let o = (self.runner)(LAUNCHCTL, &["print", &format!("{}/{label}", domain())], None);
        if o.code == 0 { return Ok(Some(o.stdout)); }
        if o.stderr.contains("Could not find service") { self.stopping.lock().unwrap().remove(label); return Ok(None); }
        Err(ApiErr::new(500, format!("Hunt couldn't tell whether the job is loaded: {}", if o.stderr.trim().is_empty() { "launchctl print failed" } else { o.stderr.trim() })))
    }

    /// Is the job in launchd right now (not what the last scan saw). launchd goes by label alone, so a
    /// copy with the same label can be the one that's loaded
    fn live(&self, label: &str, path: &Path) -> ApiResult<Live> {
        let Some(out) = self.printed(label)? else { return Ok(Live::Off) };
        // a plist that's gone (renamed since) can't be another job's
        let from = out.lines().find_map(|l| l.trim().strip_prefix("path = ")).and_then(|p| Path::new(p).canonicalize().ok());
        if let Some(from) = from.filter(|f| path.canonicalize().is_ok_and(|p| p != *f)) { return Ok(Live::Other(from)); }
        Ok(Live::On { running: out.contains("state = running") })
    }

    /// bootout, where a job that's already gone counts as done
    fn stop(&self, label: &str) -> ApiResult<()> {
        match self.unload(label) {
            Err(e) if ["No such process", "not found", "Could not find", "now in progress"].iter().any(|w| e.msg.contains(w)) => Ok(()),
            r => r,
        }
    }

    /// Wait for launchd to let go of a job after `stop`: until then it still looks loaded, and loading it again fails
    fn stopped(&self, label: &str) -> ApiResult<()> {
        self.stopping.lock().unwrap().insert(label.into());
        let end = std::time::Instant::now() + STOPS;
        loop {
            let now = self.printed(label);
            if matches!(now, Ok(None)) { return Ok(()); }
            if std::time::Instant::now() >= end { return Err(now.err().unwrap_or_else(|| ApiErr::new(500, "It was told to stop and still hasn't"))); }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// A job in launchd: `Other` is the plist loaded under its label instead
enum Live { Off, On { running: bool }, Other(PathBuf) }

fn other(from: &Path) -> ApiErr { ApiErr::new(409, format!("{} uses the same label and is the one that's loaded. Give one of them its own label first", from.display())) }

fn checked(file: &str, args: &[&str], o: Out) -> ApiResult<Out> {
    {
        if o.code == 0 { return Ok(o); }
        let why = if o.stderr.trim().is_empty() { o.stdout.trim() } else { o.stderr.trim() };
        Err(ApiErr::new(500, format!("{} {} failed: {why}", Path::new(file).file_name().unwrap_or_default().to_string_lossy(), args.first().unwrap_or(&""))))
    }
}

impl Jobs {

    #[cfg(target_os = "macos")]
    pub fn migrate(&self, data: &Path) {
        let done = data.join(".hunt-jobs-migrated");
        if done.is_file() {
            if std::fs::read(&done).is_ok_and(|version| version == b"2") { return; }
            self.finish_job_migration(data, &done);
            return;
        }
        let mut complete = true;
        if let Err(e) = self.migrate_cron(data) {
            complete = false;
            crate::migration::warn(format!("Could not migrate cron preferences: {}", e.msg));
        }
        let dir = self.home.join("Library/LaunchAgents");
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => Some(entries),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => { crate::migration::warn(format!("Could not read LaunchAgents: {e}")); return; }
        };
        for entry in entries.into_iter().flatten() {
            let entry = match entry { Ok(entry) => entry, Err(e) => { complete = false; crate::migration::warn(format!("Could not read LaunchAgent: {e}")); continue } };
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_file()) || path.extension().is_none_or(|x| x != "plist" && x != "handoff") { continue; }
            let Some(label) = path.file_stem().and_then(|x| x.to_str()) else { continue };
            if let Some(suffix) = label.strip_prefix(OLD_PREFIX) {
                match self.migrate_label(data, &path, label, &format!("dev.hunt.{suffix}")) {
                    Ok(finished) => complete &= finished,
                    Err(e) => { complete = false; crate::migration::warn(format!("Keeping {label} for a later migration: {}", e.msg)); }
                }
            }
        }
        if complete { self.finish_job_migration(data, &done); }
    }

    #[cfg(target_os = "macos")]
    fn finish_job_migration(&self, data: &Path, done: &Path) {
        let finish = || -> ApiResult<()> {
            for (old, backup) in migration_backups(data)? {
                let suffix = old.strip_prefix(OLD_PREFIX).unwrap();
                let new = format!("dev.hunt.{suffix}");
                let dir = self.home.join("Library/LaunchAgents");
                // The other app may have been reinstalled after this handoff.
                if dir.join(format!("{old}.plist")).symlink_metadata().is_ok() ||
                    dir.join(format!("{old}.handoff")).symlink_metadata().is_ok() { continue; }
                let dest = dir.join(format!("{new}.plist"));
                if !dest.symlink_metadata().is_ok_and(|m| m.is_file()) { continue; }
                let mut original = plist::Value::from_file(&backup).map_err(|e| ApiErr::bad(e.to_string()))?;
                let Some(dict) = original.as_dictionary_mut() else { continue };
                if dict.get("Label").and_then(plist::Value::as_string) != Some(&old) { continue; }
                dict.insert("Label".into(), new.clone().into());
                let installed = plist::Value::from_file(&dest).map_err(|e| ApiErr::bad(e.to_string()))?;
                if original != installed {
                    crate::migration::job_logs::JobLogs::rewrite(&self.home, original.as_dictionary_mut().unwrap());
                    if original != installed { continue; }
                }
                let list = self.call(LAUNCHCTL, &["list"], None)?;
                let mut rows = list.stdout.lines();
                if rows.next() != Some("PID\tStatus\tLabel") { return Err(ApiErr::bad("Could not determine launchd job state")); }
                if rows.any(|line| line.rsplit_once('\t').is_some_and(|(_, label)| label == old)) { continue; }
                self.call(LAUNCHCTL, &["enable", &format!("{}/{old}", domain())], None)?;
                let pending = data.join(format!(".handoff-{old}"));
                if pending.try_exists().map_err(io)? { std::fs::remove_file(pending).map_err(io)?; }
                std::fs::remove_file(backup).map_err(io)?;
            }
            std::fs::create_dir_all(data).and_then(|_| std::fs::write(done, b"2")).map_err(io)
        };
        if let Err(e) = finish() { crate::migration::warn(format!("Could not finish job migration: {}", e.msg)); }
    }

    #[cfg(target_os = "macos")]
    fn migrate_cron(&self, data: &Path) -> ApiResult<()> {
        let old = self.crontab()?;
        let new: String = old.split_inclusive('\n').map(|line| {
            let trimmed = line.trim_start_matches([' ', '\t']);
            match trimmed.strip_prefix(OLD_CRON_OFF) {
                Some(tail) => format!("{}{OFF}{tail}", &line[..line.len() - trimmed.len()]),
                None => line.to_string(),
            }
        }).collect();
        if old != new {
            if self.crontab()? != old { return Err(ApiErr::bad("The crontab changed during migration")); }
            backup(data, "migration.crontab", old.as_bytes())?;
            self.call(CRONTAB, &["-"], Some(&new))?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn migrate_label(&self, data: &Path, path: &Path, label: &str, new: &str) -> ApiResult<bool> {
        let path = path.canonicalize().map_err(io)?;
        let path = path.as_path();
        let original = self.guard("user", &path.with_extension("plist"))?;
        let parked = original.with_extension("handoff");
        let pending = data.join(format!(".handoff-{label}"));
        let resuming = pending.try_exists().map_err(io)?;
        if path == parked && (!resuming || original.try_exists().map_err(io)?) {
            return Err(ApiErr::bad("Conflicting handoff file"));
        }
        let original_bytes = std::fs::read(path).map_err(io)?;
        let mut doc = plist::Value::from_reader(std::io::Cursor::new(&original_bytes)).map_err(|e| ApiErr::bad(e.to_string()))?;
        let dict = doc.as_dictionary_mut().ok_or_else(|| ApiErr::bad("Expected a plist dictionary"))?;
        if !valid_label(label) { return Err(ApiErr::bad("Unsupported launchd label")); }
        if dict.get("Label").and_then(plist::Value::as_string) != Some(label) { return Err(ApiErr::bad("Label differs from the filename")); }
        let default_disabled = dict.get("Disabled").and_then(plist::Value::as_boolean).unwrap_or(false);
        // Only swap simple interval/calendar jobs live. Other launchd keys
        // (including RunAtLoad and dictionary-valued KeepAlive) can start work on load.
        let passive = dict.keys().all(|k| matches!(k.as_str(),
            "Label" | "Program" | "ProgramArguments" | "StartInterval" | "StartCalendarInterval" |
            "StandardErrorPath" | "StandardOutPath" | "WorkingDirectory" | "EnvironmentVariables" |
            "Disabled" | "ProcessType" | "Nice" | "LowPriorityIO" | "ThrottleInterval"));
        let logs = crate::migration::job_logs::JobLogs::rewrite(&self.home, dict);
        dict.insert("Label".into(), new.into());
        let dest = path.with_file_name(format!("{new}.plist"));
        if dest.symlink_metadata().is_ok_and(|m| m.is_symlink()) { return Err(ApiErr::bad("Destination is a symbolic link")); }
        let dest = self.guard("user", &dest)?;
        let staged_before = dest.try_exists().map_err(io)?;
        if staged_before && plist::Value::from_file(&dest).ok().as_ref() != Some(&doc) {
            return Err(ApiErr::bad("A different job already uses the new label"));
        }
        let overrides = self.call(LAUNCHCTL, &["print-disabled", &domain()], None)?;
        let disabled = |name: &str| -> ApiResult<bool> {
            let key = format!("\"{name}\"");
            match overrides.stdout.lines().filter_map(|l| l.trim().split_once(" => "))
                .find(|(k, _)| *k == key).map(|(_, v)| v.trim_end_matches([',', ';'])) {
                Some("disabled" | "true") => Ok(true),
                Some("enabled" | "false") => Ok(false),
                None => Ok(default_disabled),
                Some(_) => Err(ApiErr::bad("Unknown launchd override")),
            }
        };
        let list = self.call(LAUNCHCTL, &["list"], None)?;
        let (old_pid, new_loaded) = handoff_labels(&list.stdout, label, new)?;
        let check_owner = |name: &str, expected: &Path| -> ApiResult<()> {
            let job = self.call(LAUNCHCTL, &["print", &format!("{}/{name}", domain())], None)?;
            let source = job.stdout.lines().find_map(|l| l.trim().strip_prefix("path = "));
            if source.map(Path::new) != Some(expected) {
                return Err(ApiErr::bad(format!("A different plist owns the loaded label {name}")));
            }
            Ok(())
        };
        if old_pid.is_some() { check_owner(label, &original)?; }
        if new_loaded {
            check_owner(new, &dest)?;
            if !staged_before { return Err(ApiErr::bad("Loaded destination plist is missing")); }
        }

        logs.stage(old_pid.is_some()).map_err(io)?;
        let staged = if staged_before { None } else {
            let mut file = tempfile::NamedTempFile::new_in(dest.parent().unwrap()).map_err(io)?;
            doc.to_writer_xml(&mut file).map_err(|e| ApiErr::bad(e.to_string()))?;
            file.as_file().sync_all().map_err(io)?;
            Some(file)
        };
        if path != parked && parked.symlink_metadata().is_ok() { return Err(ApiErr::bad("Conflicting handoff file")); }
        // Record the intended override and whether bootstrap could run work twice.
        // Both survive logout and a crash between any of the manager calls.
        let (new_disabled, deferred, was_loaded): (bool, bool, bool) = if resuming {
            let bytes = std::fs::read(&pending).map_err(io)?;
            if bytes.is_empty() { (disabled(new)?, true, true) } // previous release's marker
            else { serde_json::from_slice(&bytes).or_else(|_| serde_json::from_slice::<(bool, bool)>(&bytes)
                .map(|(off, deferred)| (off, deferred, true))).map_err(|e| ApiErr::bad(e.to_string()))? }
        } else {
            let off = disabled(label)?;
            let intent = (off, !passive || off || old_pid.is_some_and(|p| p != "-"), old_pid.is_some());
            backup(data, &format!("migration.{new}"), &original_bytes)?;
            write_handoff_intent(&pending, intent, false)?;
            intent
        };
        let wait_for_login = was_loaded && deferred && (old_pid.is_some() || !(new_loaded || new_disabled));
        if path != parked {
            self.call(LAUNCHCTL, &["disable", &format!("{}/{label}", domain())], None)?;
            crate::migration::rename_exclusive(&original, &parked).map_err(io)?;
        }
        self.call(LAUNCHCTL, &[if new_disabled { "disable" } else { "enable" }, &format!("{}/{new}", domain())], None)?;
        if let Some(file) = staged {
            match file.persist_noclobber(&dest) {
                Ok(_) => {}
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists &&
                    plist::Value::from_file(&dest).ok().as_ref() == Some(&doc) => {}
                Err(e) => return Err(io(e.error)),
            }
        }
        std::fs::File::open(dest.parent().unwrap()).and_then(|f| f.sync_all()).map_err(io)?;
        if wait_for_login { return Ok(false); }
        if old_pid.is_some() {
            let current = self.call(LAUNCHCTL, &["list"], None)?;
            let (now, replacement_loaded) = handoff_labels(&current.stdout, label, new)?;
            if now.is_some_and(|pid| pid != "-") {
                // The schedule fired while its files were staged. Remember to wait for
                // login even if the process finishes before Hunt's next startup.
                write_handoff_intent(&pending, (new_disabled, true, was_loaded), true)?;
                return Ok(false);
            }
            if replacement_loaded != new_loaded { return Ok(false); }
            if now.is_some() { self.unload(label)?; }
        }
        if was_loaded && !new_disabled && !new_loaded { self.load(&dest)?; }
        if new_loaded || was_loaded && !new_disabled { check_owner(new, &dest)?; }
        if original.try_exists().map_err(io)? || std::fs::read(&parked).map_err(io)? != original_bytes ||
            plist::Value::from_file(&dest).ok().as_ref() != Some(&doc) {
            return Err(ApiErr::bad("Job changed during handoff. Keeping the migration backup"));
        }
        logs.retire(&parked).map_err(io)?;
        // The original plist is parked and its replacement has been verified.
        // Keep the parked file as a retry point if launchd cannot clear the override.
        self.call(LAUNCHCTL, &["enable", &format!("{}/{label}", domain())], None)?;
        std::fs::remove_file(parked).map_err(io)?;
        std::fs::remove_file(pending).map_err(io)?;
        for (owner, backup) in migration_backups(data)? {
            if owner == label && std::fs::read(&backup).map_err(io)? == original_bytes {
                std::fs::remove_file(backup).map_err(io)?;
            }
        }
        Ok(true)
    }

    fn lint(&self, path: &Path) -> ApiResult<()> { self.call(PLUTIL, &["-lint", &path.to_string_lossy()], None).map(|_| ()) }

    fn load(&self, path: &Path) -> ApiResult<()> {
        self.lint(path)?;
        self.call(LAUNCHCTL, &["bootstrap", &domain(), &path.to_string_lossy()], None).map(|_| ())
    }

    fn unload(&self, label: &str) -> ApiResult<()> { self.call(LAUNCHCTL, &["bootout", &format!("{}/{label}", domain())], None).map(|_| ()) }

    /// A launchd row Hunt may change: (label, plist path)
    fn user_job(&self, data: &Path, j: &Value) -> ApiResult<(String, PathBuf)> {
        #[cfg(target_os = "linux")]
        return self.own_unit(j);
        let label = j["label"].as_str().unwrap_or("");
        if j["kind"] != "launchd" || j["scope"] != "user" { return Err(ApiErr::new(403, "Hunt only changes your own LaunchAgents")); }
        if !valid_label(label) { return Err(ApiErr::bad("That label has characters Hunt won't pass to launchctl")); }
        guard_handoff(&self.home.join("Library/LaunchAgents"), data, label)?;
        // the file guard runs where a file is written (create, save, delete), not here
        Ok((label.to_string(), PathBuf::from(j["path"].as_str().unwrap_or(""))))
    }

    fn crontab(&self) -> ApiResult<String> {
        let o = (self.runner)(CRONTAB, &["-l"], None);
        // a user with no crontab yet: start from empty
        if o.code == 0 { return Ok(o.stdout); }
        if o.stderr.contains("no crontab") { return Ok(String::new()); }
        #[cfg(target_os = "linux")]
        if systemd::no_crontab(&o.stderr) { return Ok(String::new()); }
        // whatever is written would replace the lines that couldn't be read
        Err(ApiErr::new(500, format!("Hunt couldn't read your crontab, so it changed nothing: {}", if o.stderr.trim().is_empty() { "crontab -l failed" } else { o.stderr.trim() })))
    }

    fn set_crontab(&self, data: &Path, old: &str, new: &str) -> ApiResult<Value> {
        backup(data, "cron.crontab", old.as_bytes())?;
        self.call(CRONTAB, &["-"], Some(new)).map(|_| json!({}))
    }

    /// Rewrite the one crontab line behind row `id`; every other byte stays. `f` gets the line
    /// (without its newline) and returns its replacement; `drop` removes it instead
    fn edit_cron(&self, data: &Path, id: &str, f: impl FnOnce(&str) -> String, drop: bool) -> ApiResult<Value> {
        let f = std::cell::Cell::new(Some(f));
        self.edit_crons(data, &[id], |l| if drop { None } else { f.take().map(|g| g(l)) }).map(|_| json!({}))
    }

    pub fn create(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        #[cfg(target_os = "linux")]
        if !p["recipe"].is_null() { return Err(super::unknown()); } // written for the Mac
        let (q, entry) = self.with_recipe(p, None)?.map_or((p.clone(), None), |(q, e)| (q, Some(e)));
        let r = self.create_job(data, &q)?;
        Ok(self.remember(data, r, |e| e["kind"] == p["scheduler"] && e["label"] == p["label"], entry))
    }

    fn create_job(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        let cmd = match self.clean_cmd(p)? { Some(c) => c, None => command(p)? };
        match p["scheduler"].as_str() {
            #[cfg(target_os = "macos")]
            Some("launchd") => {
                let label = p["label"].as_str().unwrap_or("").trim();
                if !valid_label(label) { return Err(ApiErr::bad("A label takes letters, digits, dots, dashes and underscores")); }
                let mut d = serde_json::Map::new();
                d.insert("Label".into(), json!(label));
                d.insert("ProgramArguments".into(), argv(&cmd, p["advanced"]["timeout"].as_u64().unwrap_or(0)));
                d.extend(launchd_schedule(&p["schedule"])?);
                let mkdir = self.advanced(&mut d, &p["advanced"])?;
                let dir = self.home.join("Library/LaunchAgents");
                std::fs::create_dir_all(&dir).map_err(io)?;
                guard_handoff(&dir, data, label)?;
                let path = dir.join(format!("{label}.plist"));
                if path.symlink_metadata().is_ok() { return Err(ApiErr::bad("A job with that label exists")); }
                let made = make_dir(mkdir)?;
                let undo = || { if let Some(m) = &made { let _ = std::fs::remove_dir_all(m); } };
                if let Err(e) = self.write_plist(&path, &d) { undo(); return Err(e); }
                // clear a disabled override an old job with this label left behind
                let target = format!("{}/{label}", domain());
                // a plist launchd won't take is no use on disk
                if let Err(e) = self.call(LAUNCHCTL, &["enable", &target], None).and_then(|_| self.load(&path)) { let _ = self.write("user", &path, None); undo(); return Err(e); }
                self.stopping.lock().unwrap().remove(label);
                Ok(json!({}))
            }
            #[cfg(target_os = "linux")]
            Some("systemd") => self.create_unit(p, &cmd),
            Some("cron") => {
                let line = format!("{} {}\n", cron_expr(&p["schedule"])?, cron_cmd(&cmd));
                let _g = self.cron_lock.lock().unwrap();
                let old = self.crontab()?;
                if old.lines().any(|l| l.trim() == line.trim()) { return Ok(json!({ "message": "That line is already in your crontab" })); }
                let sep = if old.is_empty() || old.ends_with('\n') { "" } else { "\n" };
                self.set_crontab(data, &old, &format!("{old}{sep}{line}"))
            }
            _ => Err(ApiErr::bad("Pick launchd or cron")),
        }
    }

    /// Change a job's command and schedule (a null schedule keeps it). The label stays: it names the plist
    pub fn save(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        let Some((q, entry)) = self.with_recipe(p, Some(&j))? else { return self.save_job(data, p, &j) };
        let r = self.save_job(data, &q, &j)?;
        Ok(self.remember(data, r, |e| Self::made_by(e, &j), Some(entry)))
    }

    fn save_job(&self, data: &Path, p: &Value, j: &Value) -> ApiResult<Value> {
        if p["command"].is_null() && p["schedule"].is_null() && p["advanced"].is_null() { return Ok(json!({ "message": "Nothing changed" })); }
        if j["kind"] == "cron" {
            // no command sent: it didn't change, so its text stays byte for byte
            let cmd = if p["command"].is_null() || p["command"] == j["program"] { None } else { Some(cron_cmd(&command(p)?)) };
            if cmd.is_some() && j["barePercent"] == true { return Err(ApiErr::bad("This line has a % that cron reads as a new line, so Hunt can't edit its command. Edit it in the crontab itself (crontab -e)")); }
            let when = if p["schedule"].is_null() { j["schedule"]["cron"].as_str().unwrap_or("").to_string() } else { cron_expr(&p["schedule"])? };
            let off = if j["loaded"] == false { OFF } else { "" };
            return self.edit_cron(data, j["id"].as_str().unwrap_or(""), |l| format!("{off}{when} {}", cmd.unwrap_or_else(|| cron_split(l).1.to_string())), false);
        }
        #[cfg(target_os = "linux")]
        return self.save_unit(data, p, j);
        let (label, path) = self.user_job(data, j)?;
        let path = self.guard("user", &path)?;
        let cur = std::fs::read(&path).map_err(io)?;
        let conv = (self.runner)(PLUTIL, &["-convert", "json", "-o", "-", &path.to_string_lossy()], None);
        let mut d: serde_json::Map<String, Value> = serde_json::from_str(&conv.stdout).ok().filter(|_| conv.code == 0)
            .ok_or_else(|| ApiErr::bad("This plist holds dates or data Hunt can't edit"))?;
        // only a Hunt-made /bin/sh -c job takes a new command; any other argv stays as it is
        let timeout = p["advanced"]["timeout"].as_u64();
        if !p["command"].is_null() || timeout.is_some() {
            let sh = if d.contains_key("Program") { None } else { d.get("ProgramArguments").and_then(|a| a.as_array()).and_then(|a| sh_cmd(a)) };
            let Some((old, t)) = sh else { return Err(ApiErr::bad("Only a job running /bin/sh -c can have its command edited here")) };
            // a recipe's page is stale once the command was changed on disk
            if p["managed"]["was"].as_str().is_some_and(|w| w != old) { return Err(ApiErr::new(409, "This job's command was changed outside its recipe. Nothing was saved")); }
            let cmd = if p["command"].is_null() { old } else { command(p)? };
            d.insert("ProgramArguments".into(), argv(&cmd, timeout.unwrap_or(t)));
        }
        if !p["schedule"].is_null() {
            let s = launchd_schedule(&p["schedule"])?;
            for k in ["StartInterval", "StartCalendarInterval", "RunAtLoad", "KeepAlive"] { d.remove(k); }
            d.extend(s);
        }
        let mkdir = self.advanced(&mut d, &p["advanced"])?;
        // the PATH a recipe set follows its tool; the job's other variables stay
        if let (Some(path), Some(env)) = (p["managed"]["path"].as_str(), d.get_mut("EnvironmentVariables").and_then(Value::as_object_mut)) { env.insert("PATH".into(), json!(path)); }
        backup(data, &format!("launchd.{label}"), &cur)?;
        make_dir(mkdir)?;
        let live = self.live(&label, &path)?;
        // one that was just turned off and is still ending stays off
        let loaded = matches!(live, Live::On { .. }) && !self.stopping.lock().unwrap().contains(&label);
        if loaded {
            self.stop(&label)?;
            self.stopped(&label).map_err(|e| ApiErr::new(500, format!("Nothing was saved, and the job is off now: {}. Enable it again in a moment", e.msg)))?;
        }
        self.write_plist(&path, &d).and_then(|_| if loaded { self.load(&path) } else { self.lint(&path) }).map_err(|e| {
            // put it back as it was, then load it again. A disk too full to save has left it as it was
            let back = if std::fs::read(&path).is_ok_and(|b| b == cur) { Ok(()) } else { self.write("user", &path, Some(&cur)) };
            match back.and_then(|_| if loaded { self.load(&path) } else { Ok(()) }) {
                Err(b) if loaded => ApiErr::new(500, format!("Nothing was saved, and the job is off now: {}. Loading it as it was failed too: {}", e.msg, b.msg)),
                Err(b) => ApiErr::new(500, format!("{}. Putting its file back failed too: {}", e.msg, b.msg)),
                Ok(()) => e,
            }
        })?;
        Ok(json!({}))
    }

    /// Several crontab lines in one read-modify-write: ids are line-index hashes, so one edit at a
    /// time would shift every later id. `f` returns a line's replacement, or None to drop it
    /// Each id is used once (its first matching line); any id left unmatched means the crontab changed
    /// since it was read, and nothing is written
    fn edit_crons(&self, data: &Path, ids: &[&str], f: impl Fn(&str) -> Option<String>) -> ApiResult<usize> {
        let _g = self.cron_lock.lock().unwrap();
        let old = self.crontab()?;
        let (mut out, mut n, mut left) = (String::with_capacity(old.len()), 0, ids.to_vec());
        for (i, raw) in old.split_inclusive('\n').enumerate() {
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            let line = line.strip_suffix('\r').unwrap_or(line);
            let hit = cron_row(i, line).and_then(|r| left.iter().position(|id| r["id"] == *id));
            let Some(k) = hit else { out += raw; continue };
            left.swap_remove(k);
            n += 1;
            if let Some(l) = f(line) { out += &l; out += &raw[line.len()..]; }
        }
        if !left.is_empty() { return Err(super::gone("The crontab changed: refresh and try again")); }
        self.set_crontab(data, &old, &out)?;
        Ok(n)
    }

    /// bulk {ids, op: enable|disable|delete}. Every id is checked first (still there, your own, editable) and
    /// one bad id refuses the batch; then crontab lines change in one write and launchd jobs one by one.
    /// Answers {done, failed: [{id, error}]}
    pub fn bulk(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        let op = p["op"].as_str().unwrap_or("");
        if !matches!(op, "enable" | "disable" | "delete") { return Err(ApiErr::bad("Say enable, disable or delete")); }
        let ids: Vec<&str> = p["ids"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
        if ids.is_empty() { return Err(ApiErr::bad("Nothing selected")); }
        let mut jobs = Vec::new();
        for id in &ids {
            let j = self.job(&json!({ "id": id }))?;
            if j["kind"] != "cron" { self.user_job(data, &j)?; }
            jobs.push(j);
        }
        let cron: Vec<&str> = jobs.iter().filter(|j| j["kind"] == "cron").filter_map(|j| j["id"].as_str()).collect();
        let (mut done, mut failed) = (0, vec![]);
        if !cron.is_empty() {
            // all or nothing: a crontab that changed refuses the batch before any launchd job is touched
            done += self.edit_crons(data, &cron, |l| (op != "delete").then(|| cron_toggle_line(l, op == "enable")))?;
            if op == "delete" { self.remember(data, json!({}), |e| jobs.iter().any(|j| j["kind"] == "cron" && Self::made_by(e, j)), None); }
        }
        for j in jobs.iter().filter(|j| j["kind"] != "cron") {
            let one = json!({ "id": j["id"], "enable": op == "enable" });
            match if op == "delete" { self.delete(data, &one) } else { self.toggle(data, &one) } {
                Ok(_) => done += 1,
                Err(e) => failed.push(json!({ "id": j["id"], "error": e.to_string() })),
            }
        }
        Ok(json!({ "done": done, "failed": failed }))
    }

    pub fn toggle(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        let on = p["enable"].as_bool().ok_or_else(|| ApiErr::bad("Say enable true or false"))?;
        if j["kind"] == "cron" {
            return self.edit_cron(data, j["id"].as_str().unwrap_or(""), |l| cron_toggle_line(l, on), false);
        }
        #[cfg(target_os = "linux")]
        return self.toggle_unit(data, &j, on);
        let (label, path) = self.user_job(data, &j)?;
        // enable/disable also flip launchd's override so the choice survives a login
        let target = format!("{}/{label}", domain());
        let mut loaded = match self.live(&label, &path)? { Live::Other(from) => return Err(other(&from)), l => !matches!(l, Live::Off) };
        if on {
            // one on its way out only looks loaded
            if self.stopping.lock().unwrap().contains(&label) { self.stopped(&label)?; loaded = false; }
            self.call(LAUNCHCTL, &["enable", &target], None)?;
            if !loaded { self.load(&path)?; }
        } else {
            if loaded { self.stop(&label)?; }
            self.call(LAUNCHCTL, &["disable", &target], None)?;
            if loaded { self.stopped(&label)?; }
        }
        Ok(json!({}))
    }

    pub fn delete(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        let r = self.delete_job(data, &j)?;
        Ok(self.remember(data, r, |e| Self::made_by(e, &j), None))
    }

    fn delete_job(&self, data: &Path, j: &Value) -> ApiResult<Value> {
        if j["kind"] == "cron" { return self.edit_cron(data, j["id"].as_str().unwrap_or(""), |l| l.to_string(), true); }
        #[cfg(target_os = "linux")]
        return self.delete_unit(data, j);
        let (label, path) = self.user_job(data, j)?;
        let path = self.guard("user", &path)?;
        backup(data, &format!("launchd.{label}"), &std::fs::read(&path).map_err(io)?)?;
        let live = self.live(&label, &path)?;
        if matches!(live, Live::On { .. }) { self.stop(&label)?; }
        self.write("user", &path, None)?;
        // no disabled override left for a future job with this label, unless a copy with it is still here
        let twin = |o: &Value| o["label"] == j["label"] && o["id"] != j["id"] && o["path"].as_str().is_some_and(|p| Path::new(p).exists());
        if !matches!(live, Live::Other(_)) && !self.last.lock().unwrap().iter().any(twin) { let _ = self.call(LAUNCHCTL, &["enable", &format!("{}/{label}", domain())], None); }
        Ok(json!({}))
    }

    pub fn run_now(&self, data: &Path, p: &Value) -> ApiResult<Value> {
        #[cfg(target_os = "linux")]
        return self.run_unit(&self.job(p)?);
        let (label, path) = self.user_job(data, &self.job(p)?)?;
        match self.live(&label, &path)? {
            Live::Other(from) => return Err(other(&from)),
            Live::On { running: true } => return Err(ApiErr::bad("Already running")),
            _ => {}
        }
        self.call(LAUNCHCTL, &["kickstart", &format!("{}/{label}", domain())], None).map(|_| json!({}))
    }
}

impl Jobs {
    fn probe(&self, c: &Ctx) -> Value {
        let tools: serde_json::Map<String, Value> = if c.demo {
            ["pnpm", "npm", "brew", "docker", "rsync", "git"].iter().map(|t| (t.to_string(), json!(format!("/opt/homebrew/bin/{t}")))).collect()
        } else { TOOLS.iter().filter_map(|t| find_bin(t).map(|p| (t.to_string(), json!(p)))).collect() };
        let xcode = c.demo || self.home.join("Library/Developer/Xcode/DerivedData").is_dir();
        let restic = !c.demo && self.home.join(".config/restic/password").is_file();
        // each cleaner's command as words, for the chip's tooltip
        let mut cleaners: serde_json::Map<String, Value> = CLEANERS.iter().map(|(id, t, a)| (id.to_string(), json!(format!("{t} {a}")))).collect();
        cleaners.insert("xcode".into(), json!("Empties ~/Library/Developer/Xcode/DerivedData"));
        json!({ "tools": tools, "xcode": xcode, "cleaners": cleaners, "resticPassword": restic, "path": crate::util::search_path(), "home": if c.demo { "/Users/demo".into() } else { self.home.to_string_lossy().into_owned() } })
    }

    fn expand(&self, p: &str) -> PathBuf { expand(&self.home, p) }

    /// A cleaner's tool: its full path, or the bare name for the job's PATH to find
    fn bin(&self, tool: &str) -> String {
        // a test with stubs never reaches a real tool: a missing stub fails it
        #[cfg(test)]
        if let Some(d) = &self.bins {
            let p = d.join(tool);
            assert!(p.is_file(), "no stub for {tool} in {d:?}");
            return p.to_string_lossy().into_owned();
        }
        find_bin(tool).unwrap_or_else(|| tool.to_string())
    }

    /// Does the command's program exist: the first word that isn't VAR=value, a path or a name on PATH
    fn which(&self, p: &Value) -> Value {
        let c = p["command"].as_str().unwrap_or("");
        let Some(w) = first_word(c) else { return json!({ "found": false }) };
        let w = w.as_str();
        const BUILTIN: [&str; 14] = ["cd", "echo", "test", "[", "true", "false", "export", "set", ":", ".", "source", "exec", "if", "for"];
        if BUILTIN.contains(&w) { return json!({ "found": true, "path": "shell builtin" }); }
        let h = self.home.to_string_lossy();
        let w = &w.replacen("${HOME}", &h, 1).replacen("$HOME", &h, 1);
        let found = if w.contains('/') { let x = self.expand(w); x.is_file().then(|| x.to_string_lossy().into_owned()) } else { find_bin(w) };
        json!({ "found": found.is_some(), "path": found, "name": w })
    }

    /// Path completion for `~/` and `/`: up to 12 entries under the typed folder, folders ending in /
    fn complete(&self, p: &Value) -> Value {
        let pre = p["prefix"].as_str().unwrap_or("");
        if !(pre.starts_with("~/") || pre.starts_with('/')) { return json!({ "items": [] }); }
        let cut = pre.rfind('/').map_or(0, |i| i + 1);
        let (dir, part) = pre.split_at(cut);
        let Ok(rd) = std::fs::read_dir(self.expand(dir)) else { return json!({ "items": [] }) };
        let mut items: Vec<String> = rd.flatten().filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.starts_with(part) && (part.starts_with('.') || !n.starts_with('.'))).then(|| format!("{dir}{n}{}", if e.path().is_dir() { "/" } else { "" }))
        }).collect();
        items.sort();
        items.truncate(12);
        json!({ "items": items })
    }

    /// Clean template: the command Hunt builds from {cleaners: [ids], dir, days}. Only known cleaners,
    /// tool paths quoted, the folder through `clean_dir`'s guard; several run as one failure-tolerant sequence
    fn clean_cmd(&self, p: &Value) -> ApiResult<Option<String>> {
        let c = &p["clean"];
        if c.is_null() { return Ok(None); }
        let mut cmds = vec![];
        for id in c["cleaners"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let id = id.as_str().unwrap_or("");
            cmds.push(if id == "xcode" { XCODE_CLEAN.to_string() } else {
                let (_, tool, args) = CLEANERS.iter().find(|x| x.0 == id).ok_or_else(|| ApiErr::bad("Unknown cleaner"))?;
                format!("{} {args}", shq(&self.bin(tool)))
            });
        }
        if c["dir"].is_string() {
            let dir = clean_dir(&self.home, c["dir"].as_str().unwrap_or(""))?;
            let days = c["days"].as_u64().filter(|d| (1..=3650).contains(d)).ok_or_else(|| ApiErr::bad("Days: 1 to 3650"))?;
            cmds.push(find_cmd(&dir, days));
        }
        if cmds.is_empty() { return Err(ApiErr::bad("Pick something to clean")); }
        Ok(Some(clean_seq(&cmds)))
    }

    /// A clean template's check, read only: the full command create would write (built, never run) and,
    /// with a folder, what the folder pass would remove now (`find -print`): {command, count, bytes, sample}
    fn dryrun(&self, p: &Value, demo: bool) -> ApiResult<Value> {
        let command = self.clean_cmd(p)?.unwrap_or_default();
        let c = &p["clean"];
        if !c["dir"].is_string() { return Ok(json!({ "command": command })); }
        if demo { return Ok(json!({ "command": command, "count": 214, "bytes": 1_873_000_000u64, "sample": ["~/Downloads/old-installer.dmg", "~/Downloads/screen-recording.mov"] })); }
        // clean_cmd has passed the folder and days through the guard
        let dir = clean_dir(&self.home, c["dir"].as_str().unwrap_or(""))?;
        let d = dir.to_string_lossy();
        let args = dry_args(&d, &format!("+{}", c["days"].as_u64().unwrap_or(1)));
        let o = (self.runner)("/usr/bin/find", &args.iter().map(String::as_str).collect::<Vec<_>>(), None);
        let lines: Vec<&str> = o.stdout.lines().filter(|l| !l.is_empty()).collect();
        let bytes: u64 = lines.iter().filter_map(|l| std::fs::symlink_metadata(l).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
        let h = self.home.to_string_lossy();
        let sample: Vec<String> = lines.iter().take(5).map(|l| l.strip_prefix(h.as_ref()).map_or(l.to_string(), |r| format!("~{r}"))).collect();
        Ok(json!({ "count": lines.len(), "bytes": bytes, "sample": sample, "partial": o.code != 0, "timedOut": o.code == -1 && o.stderr.contains("timed out"), "command": command }))
    }

    /// Run the command once, as the job would (its folder, its environment, /bin/sh -c), and answer its output
    /// The shell line for Run once now, in an environment like launchd's: only HOME, launchd's PATH
    /// (or the form's) and the form's variables, in the form's folder. Capped at 300s
    fn try_script(&self, p: &Value) -> ApiResult<(String, u64)> {
        let cmd = match self.clean_cmd(p)? { Some(c) => c, None => command(p)? };
        let a = &p["advanced"];
        let env = env_of(&a["env"])?;
        let mut s = String::new();
        if let Some(d) = a["cwd"].as_str().filter(|d| !d.is_empty()) { s += &format!("cd {} && ", shq(&self.expand(d).to_string_lossy())); }
        s += &format!("exec /usr/bin/env -i {}", shq(&format!("HOME={}", self.home.display())));
        if !env.iter().any(|(k, _)| k == "PATH") { s += " PATH=/usr/bin:/bin:/usr/sbin:/sbin"; }
        for (k, v) in env { s += &format!(" {}", shq(&format!("{k}={v}"))); }
        s += &format!(" /bin/sh -c {}", shq(&cmd));
        // a clean sequence gets a minute per step by default
        let c = &p["clean"];
        let steps = c["cleaners"].as_array().map_or(0, Vec::len) as u64 + c["dir"].is_string() as u64;
        Ok((s, a["timeout"].as_u64().filter(|t| *t > 0).unwrap_or(60 * steps.max(1)).min(300)))
    }

    #[cfg(test)]
    fn try_run(&self, p: &Value) -> ApiResult<Value> {
        let (s, secs) = self.try_script(p)?;
        let o = (self.tryer)(&s, secs);
        Ok(json!({ "code": o.code, "stdout": o.stdout, "stderr": o.stderr }))
    }

    #[cfg(target_os = "macos")]
    /// The native file or folder picker
    async fn pick(&self, p: &Value) -> ApiResult<Value> {
        let path = if p["folder"] == true { crate::util::choose_folder("").await } else {
            Some(run("/usr/bin/osascript", &["-e", "POSIX path of (choose file)"], Duration::from_secs(300)).await.stdout.trim().to_string())
        }.unwrap_or_default();
        let path = path.as_str();
        let h = self.home.to_string_lossy();
        Ok(json!({ "path": if path.is_empty() { Value::Null } else { json!(path.strip_prefix(h.as_ref()).map_or(path.to_string(), |r| format!("~{r}"))) } }))
    }

    #[cfg(target_os = "macos")]
    /// A job's log in Console
    async fn open_log(&self, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        let log = j["stdout"].as_str().filter(|l| Path::new(l).is_file()).ok_or_else(|| ApiErr::gone("No log written yet"))?;
        let o = run("/usr/bin/open", &["-a", "Console", log], T).await;
        if o.code != 0 { return Err(ApiErr::new(500, format!("Couldn't open it: {}", o.stderr.trim()))); }
        Ok(json!({}))
    }

    /// Advanced options on a plist: working folder, environment, one log for both streams.
    /// A key missing from `a` stays as it is; an empty value removes it
    fn advanced(&self, d: &mut serde_json::Map<String, Value>, a: &Value) -> ApiResult<Option<PathBuf>> {
        let mut mkdir = None;
        if !a.is_object() { return Ok(None); }
        if let Some(cwd) = a["cwd"].as_str() {
            if cwd.trim().is_empty() { d.remove("WorkingDirectory"); }
            else { let p = self.expand(cwd.trim()); if !p.is_dir() { return Err(ApiErr::bad("The working folder doesn't exist")); } d.insert("WorkingDirectory".into(), json!(p)); }
        }
        if !a["env"].is_null() {
            let env = env_of(&a["env"])?;
            if env.is_empty() { d.remove("EnvironmentVariables"); } else { d.insert("EnvironmentVariables".into(), Value::Object(env.into_iter().map(|(k, v)| (k, json!(v))).collect())); }
        }
        if let Some(log) = a["log"].as_str() {
            if log.trim().is_empty() { d.remove("StandardOutPath"); d.remove("StandardErrorPath"); }
            else {
                let p = self.expand(log.trim());
                let bad = || ApiErr::bad("Keep the log in your home folder or /tmp");
                if !p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir) || log.contains(['\n', '\r']) { return Err(bad()); }
                // the nearest folder that exists, resolved: a symlink can't carry the log out of home
                let parent = p.parent().ok_or_else(bad)?;
                let real = parent.ancestors().find(|a| a.exists()).and_then(|a| a.canonicalize().ok()).ok_or_else(bad)?;
                let home = self.home.canonicalize().unwrap_or_else(|_| self.home.clone());
                if !(real.starts_with(&home) || real.starts_with(if cfg!(target_os = "linux") { "/tmp" } else { "/private/tmp" })) { return Err(bad()); }
                // launchd doesn't make the folder: the caller makes it right before writing the plist
                if !parent.exists() { mkdir = Some(parent.to_path_buf()); }
                d.insert("StandardOutPath".into(), json!(p));
                d.insert("StandardErrorPath".into(), json!(p));
            }
        }
        Ok(mkdir)
    }
}

/// The program a shell line runs: the first word that isn't NAME=value, with its quotes taken off
fn first_word(c: &str) -> Option<String> {
    let mut it = c.trim().chars().peekable();
    loop {
        while it.peek().is_some_and(|c| c.is_whitespace()) { it.next(); }
        it.peek()?;
        let (mut w, mut q) = (String::new(), None::<char>);
        while let Some(&ch) = it.peek() {
            match q { Some(x) if ch == x => q = None, Some(_) => w.push(ch), None if ch == '"' || ch == '\'' => q = Some(ch), None if ch.is_whitespace() => break, None => w.push(ch) }
            it.next();
        }
        let assign = w.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        if !assign { return Some(w); }
    }
}

#[cfg(target_os = "macos")]
/// The command a folder clean job runs, exactly as written to the plist
/// Two passes, never -delete (it implies -depth, which turns -prune off): files and links not changed here
/// for `days` go, then folders left empty (no age: removing files resets a folder's ctime), deepest first
/// so nested empty ones go too; rmdir leaves any that aren't empty. Never the folder itself (-mindepth 1).
/// Both walks prune any folder holding .git, so a repo inside is never touched, and stay on the folder's own
/// disk (-x). Exits as the file pass did
fn find_cmd(dir: &Path, days: u64) -> String {
    let (d, keep) = (shq(&dir.to_string_lossy()), r"-mindepth 1 -type d -exec /bin/test -e {}/.git \; -prune -o");
    format!(r"/usr/bin/find -x {d} {keep} \( -type f -o -type l \) -ctime +{days} -exec /bin/rm -f {{}} + ; s=$?; /usr/bin/find -x {d} {keep} -type d -print0 | /usr/bin/sort -rz | /usr/bin/xargs -0 /bin/rmdir 2>/dev/null; [ $s -eq 0 ]")
}

/// The cache cleaners a clean job can run: (id, tool, arguments). js/views/jobs.js shows the same list
const CLEANERS: [(&str, &str, &str); 7] = [("pnpm", "pnpm", "store prune"), ("npm", "npm", "cache clean --force"), ("yarn", "yarn", "cache clean"), ("brew", "brew", "cleanup -s"), ("go", "go", "clean -cache"), ("pip", "pip3", "cache purge"), ("docker", "docker", "builder prune -f")];
/// Only that one folder's contents, and only when it is there (a missing folder isn't a failure). -x with
/// find's own -delete, never rm: a disk mounted in there, at any depth, keeps its files.
/// find exits 0 even when something stayed, so what it says decides
const XCODE_CLEAN: &str = r#"d="$HOME/Library/Developer/Xcode/DerivedData"; [ ! -d "$d" ] || { e=$(/usr/bin/find -x "$d" -mindepth 1 -delete 2>&1); [ -z "$e" ] || { echo "$e" >&2; false; }; }"#;

/// Several cleaners in a row: each runs even when one before it failed, then a summary line,
/// and the exit is non-zero when any failed. One cleaner runs as itself
pub fn clean_seq(cmds: &[String]) -> String {
    if cmds.len() == 1 { return cmds[0].clone(); }
    let steps: String = cmds.iter().map(|c| format!("( {c} ) || f=$((f+1)); ")).collect();
    format!("f=0; {steps}echo \"hunt: $(({n}-f)) of {n} cleaners ok\"; [ $f -eq 0 ]", n = cmds.len())
}

#[cfg(target_os = "macos")]
/// The dry run's walk: the first pass of `find_cmd`, printing instead of removing. `age` is find's -ctime value
fn dry_args(dir: &str, age: &str) -> Vec<String> {
    ["-x", dir, "-mindepth", "1", "-type", "d", "-exec", "/bin/test", "-e", "{}/.git", ";", "-prune", "-o", "(", "-type", "f", "-o", "-type", "l", ")", "-ctime", age, "-print"].map(String::from).to_vec()
}

/// Make a log's folder; answers the topmost folder it made, so a failed create can take it away again
fn make_dir(dir: Option<PathBuf>) -> ApiResult<Option<PathBuf>> {
    let Some(dir) = dir else { return Ok(None) };
    let top = dir.ancestors().take_while(|a| !a.exists()).last().map(Path::to_path_buf);
    std::fs::create_dir_all(&dir).map_err(io)?;
    Ok(top)
}

/// Environment rows checked: names a shell takes, one-line values
fn env_of(v: &Value) -> ApiResult<Vec<(String, String)>> {
    let Some(m) = v.as_object() else { return Ok(vec![]) };
    m.iter().map(|(k, v)| {
        let ok = !k.is_empty() && !k.starts_with(|c: char| c.is_ascii_digit()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let v = v.as_str().filter(|v| ok && !v.contains(['\n', '\r'])).ok_or_else(|| ApiErr::bad(format!("Environment: {k} isn't a NAME=value line")))?;
        Ok((k.clone(), v.to_string()))
    }).collect()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn job_names_and_origins_come_from_the_disk() {
        let root = std::env::temp_dir().join(format!("jobnames-{}", std::process::id()));
        let home = root.join("home");
        let app = root.join("Apps/Watcher.app/Contents/Helpers/Inner.app/Contents/MacOS");
        for d in [&app, &home.join("bin"), &home.join(".atuin/bin"), &home.join(".config/x"), &home.join("Library/Google")] { std::fs::create_dir_all(d).unwrap(); }
        for f in [app.join("agent"), home.join("bin/sync.sh"), home.join(".atuin/bin/atuin"), home.join(".config/x/run"), home.join("Library/Google/upd"), root.join("tool"), root.join("slow"), root.join("plain")] { std::fs::write(f, "").unwrap(); }
        let (s, h) = (|p: &Path| p.to_string_lossy().into_owned(), &home);
        let d = |l: &str, e: &str| derive_name(l, e, h, true, false, false);
        let ok = |a: &str, b: &str| Ok((a.to_string(), b.to_string()));
        assert_eq!(d("com.t.w.agent", &s(&app.join("agent"))), ok("Watcher", "Watcher"));
        assert_eq!(d("homebrew.mxcl.postgresql@16", "/nope"), ok("postgresql@16", "Homebrew"));
        assert_eq!(d("com.x.watchman", "/usr/local/Cellar/watchman/1.0/bin/watchman"), ok("watchman", "Homebrew"));
        // a Homebrew interpreter running a script keeps the label's name
        assert_eq!(d("com.acme.report", "/usr/local/Cellar/node/22/bin/node"), ok("Acme report", "You"));
        assert_eq!(d("dev.hunt.clean-caches", "/bin/sh"), ok("Clean caches", "Hunt"));
        assert_eq!(derive_name("com.acme.backup", "/usr/bin/rsync", h, true, false, true), ok("Acme backup", "You"));
        assert_eq!(derive_name("com.acme.backup", "/usr/bin/rsync", h, false, false, true), ok("Acme backup", "Acme"));
        assert_eq!(d("com.acme.report", "/usr/bin/python3"), ok("Acme report", "You"));
        assert_eq!(derive_name("com.acme.report", "/usr/bin/python3", h, false, false, false), ok("Acme report", "Acme"));
        assert_eq!(label_words("atuin.daemon"), ("Atuin daemon".into(), Some("Atuin".into())));
        assert_eq!(label_words("local.backup"), ("Local backup".into(), None));
        assert_eq!(label_name("dev.hunt.pnpm-prune"), "Pnpm prune");
        assert_eq!(label_name("local.nightly_backup"), "Local nightly backup");
        assert_eq!(label_name("homebrew.mxcl.postgresql@16"), "postgresql@16");
        let ids: HashSet<String> = ["com.x.app".to_string()].into();
        assert!(is_app(&json!({"Label": "com.x.app.helper", "ProgramArguments": ["/bin/sh", "/opt/x/run.sh"]}), h, &ids));
        assert!(is_app(&json!({"Label": "com.x.app", "ProgramArguments": ["/bin/sh", "/Applications/X.app/Contents/run.sh"]}), h, &HashSet::new()));
        assert!(!is_app(&json!({"Label": "com.x.app", "ProgramArguments": ["/bin/sh", "-c", "echo"]}), h, &ids));
        assert_eq!(d("com.example.sync", "~/bin/sync.sh"), ok("Example sync", "You"));
        assert_eq!(derive_name("com.example.sync", "~/bin/sync.sh", h, true, true, false), ok("Example sync", "Example"));
        assert_eq!(d("sh.atuin.daemon", "~/.atuin/bin/atuin"), ok("Atuin daemon", "Atuin"));
        assert_eq!(d("com.me.thing", "~/.config/x/run"), ok("Me thing", "You"));
        assert_eq!(d("com.google.keystone.agent", &s(&home.join("Library/Google/upd"))), ok("Keystone agent", "Google"));
        assert_eq!(d("com.google.keystone.agent", "/nope/agent"), ok("Keystone agent", "Google"));
        assert_eq!(d("org.acme.tool", &s(&root.join("tool"))), Err(("Acme tool".into(), "Acme".into())));
        assert_eq!(runs(&json!({"ProgramArguments": ["/usr/bin/perl", "-e", ALARM, "60", "/bin/sh", "-c", "~/bin/sync.sh -q"]})), ("~/bin/sync.sh".into(), true));
        assert_eq!(runs(&json!({"ProgramArguments": ["/bin/bash", "/x/run.sh"]})), ("/x/run.sh".into(), true));
        // pkgutil: a pkgid or a clean "no package" is cached, a failure is retried
        let canon = |n: &str| s(&std::fs::canonicalize(root.join(n)).unwrap());
        let (tool, plain) = (canon("tool"), canon("plain"));
        let mut plists = Cache::new();
        let mut rows = vec![];
        for (l, n) in [("org.acme.tool", "tool"), ("org.acme.slow", "slow"), ("org.acme.plain", "plain")] {
            let path = format!("/p/{l}.plist");
            plists.insert(path.clone(), (None, json!({"Label": l, "Program": canon(n)})));
            rows.push(json!({"kind": "launchd", "scope": "user", "label": l, "path": path}));
        }
        let calls = Mutex::new(0);
        let probe = |p: String| { *calls.lock().unwrap() += 1; let (t, pl) = (tool.clone(), plain.clone());
            async move { if p == t { Out { code: 0, stdout: "volume: /\npkgid: com.vendorco.tool.pkg\n".into(), stderr: String::new() } }
                else if p == pl { Out { code: 0, stdout: "volume: /\n".into(), stderr: String::new() } } else { Out { code: -1, ..Default::default() } } } };
        let mut names = Cache::new();
        for _ in 0..2 { let todo = name_rows(&mut rows, &plists, h, &mut names); probe_rows(&mut rows, todo, &mut names, &probe).await; }
        assert_eq!(*calls.lock().unwrap(), 3, "a failed probe waits 10 minutes, so the next rows get their turn");
        names.values_mut().for_each(|v| if v.1["retry"].is_i64() { v.1["retry"] = json!(0) });
        let todo = name_rows(&mut rows, &plists, h, &mut names); probe_rows(&mut rows, todo, &mut names, &probe).await;
        assert_eq!(*calls.lock().unwrap(), 4, "then it's tried again");
        assert_eq!((rows[0]["name"].as_str(), rows[0]["origin"].as_str()), (Some("Acme tool"), Some("Vendorco")));
        assert_eq!((rows[1]["origin"].as_str(), rows[2]["origin"].as_str()), (Some("Acme"), Some("Acme")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn launchctl_list_maps_labels_to_pid_and_exit() {
        let m = parse_list("PID\tStatus\tLabel\n-\t0\tcom.example.idle\n412\t-9\tcom.example.up\n");
        assert_eq!(m["com.example.idle"], (None, Some(0)));
        assert_eq!(m["com.example.up"], (Some(412), Some(-9)));
    }

    #[test]
    fn a_plist_becomes_a_row_with_its_schedule() {
        let list = parse_list("PID\tStatus\tLabel\n77\t0\tcom.example.backup\n");
        let d: Value = serde_json::from_str(r#"{"Label":"com.example.backup","ProgramArguments":["/usr/local/bin/backup","--all"],
            "StartCalendarInterval":{"Hour":3,"Minute":0},"RunAtLoad":true,"KeepAlive":false,"StandardOutPath":"/tmp/b.log"}"#).unwrap();
        let j = launchd_job(&d, "/x/com.example.backup.plist", "user", &list);
        assert_eq!(j["program"], "/usr/local/bin/backup --all");
        assert_eq!(j["schedule"], json!({ "calendar": { "Hour": 3, "Minute": 0 }, "runAtLoad": true }));
        assert_eq!((j["loaded"].clone(), j["pid"].clone(), j["stdout"].clone()), (json!(true), json!(77), json!("/tmp/b.log")));
        let both = launchd_job(&json!({ "Program": "/bin/real", "ProgramArguments": ["argv0", "-x"], "WorkingDirectory": "/w", "StandardOutPath": "o.log" }), "/L/b.plist", "user", &list);
        assert_eq!((both["program"].clone(), both["stdout"].clone()), (json!("/bin/real -x"), json!("/w/o.log")));
        let raw = launchd_job(&json!({ "RunAtLoad": "true", "KeepAlive": "false" }), "/L/r.plist", "user", &list);
        assert_eq!(raw["schedule"], json!({ "runAtLoad": true }));
        let daemon = launchd_job(&json!({ "Program": "/bin/x", "StartInterval": "300" }), "/L/com.x.plist", "daemon", &list);
        assert_eq!((daemon["label"].clone(), daemon["loaded"].clone(), daemon["schedule"].clone()), (json!("com.x"), Value::Null, json!({ "interval": 300 })));
    }

    #[test]
    fn crontab_lines_become_rows() {
        let rows = parse_crontab("# m h dom mon dow cmd\nMAILTO=\"\"\n\n*/5 * * * *  /usr/bin/true  --flag\n@daily ~/bin/clean.sh\n");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0]["schedule"]["cron"].clone(), rows[0]["program"].clone()), (json!("*/5 * * * *"), json!("/usr/bin/true  --flag")));
        assert_eq!(rows[1]["schedule"]["cron"], "@daily");
        let r = parse_crontab("0  3\t*  * *   /bin/echo  a\n");
        assert_eq!((r[0]["schedule"]["cron"].clone(), r[0]["program"].clone()), (json!("0 3 * * *"), json!("/bin/echo  a")));
    }

    #[test]
    fn launchd_jobs_reads_the_users_folder() {
        let home = std::env::temp_dir().join(format!("jobs-{}", std::process::id()));
        let dir = home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("com.t.plist"), r#"<?xml version="1.0"?><plist version="1.0"><dict><key>Label</key><string>com.t</string><key>StartInterval</key><integer>60</integer></dict></plist>"#).unwrap();
        let mut cache = Cache::new();
        let jobs = launchd_jobs(&home, &home, &HashMap::new(), &mut cache, &HashSet::new());
        assert_eq!(cache.len(), jobs.len());
        let j = jobs.iter().find(|j| j["scope"] == "user").unwrap();
        assert_eq!((j["label"].clone(), j["schedule"]["interval"].clone(), j["loaded"].clone()), (json!("com.t"), json!(60), json!(false)));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn app_installed_agents_are_told_from_your_own() {
        let home = Path::new("/Users/me");
        let job = |v: Value| is_app(&v, home, &HashSet::new());
        assert!(job(json!({ "Label": "com.valvesoftware.steamclean", "Program": "/Users/me/Library/Application Support/Steam/Steam.AppBundle/Steam/Contents/MacOS/steamclean" })));
        assert!(job(json!({ "Label": "x", "ProgramArguments": ["~/Library/Google/GoogleSoftwareUpdate/agent"] })));
        assert!(job(json!({ "Label": "us.zoom.updater", "ProgramArguments": ["/Users/me/Library/PrivilegedHelperTools/zoom"] })));
        assert!(!job(json!({ "Label": "x", "ProgramArguments": ["/Users/me/Library/LaunchAgents/run.sh"] })));
        assert!(!job(json!({ "Label": "x", "ProgramArguments": ["/Users/me/backup.sh"] })), "a script in ~ stays user");
        assert!(job(json!({ "Label": "x", "Program": "/Library/Application Support/Vendor/tool" })));
        assert!(job(json!({ "Label": "x", "ProgramArguments": ["/Applications/Foo.app/Contents/MacOS/helper"] })));
        assert!(!job(json!({ "Label": "homebrew.mxcl.redis", "ProgramArguments": ["/opt/homebrew/opt/redis/bin/redis-server"] })), "Homebrew stays user");
        assert!(!job(json!({ "Label": "sh.atuin.daemon", "ProgramArguments": ["/Users/me/.atuin/bin/atuin", "daemon"] })));
        for sh in ["/bin/sh", "/bin/zsh", "/bin/bash"] {
            assert!(!job(json!({ "Label": "com.me.b", "ProgramArguments": [sh, "-c", "/Users/me/Library/Application Support/x"] })), "{sh} -c stays user");
        }

        // a label matched against installed apps' full bundle IDs, read from a fake apps folder
        let apps = std::env::temp_dir().join(format!("jobs-apps-{}", std::process::id()));
        for (name, id) in [("Steam.app", "com.valvesoftware.steam"), ("GitHub Desktop.app", "com.github.GitHubClient")] {
            let c = apps.join(name).join("Contents");
            std::fs::create_dir_all(&c).unwrap();
            std::fs::write(c.join("Info.plist"), format!(r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"#)).unwrap();
        }
        let ids = bundle_ids(&[apps.clone()]);
        assert!(ids.contains("com.github.githubclient"));
        let bin = |l: &str| json!({ "Label": l, "ProgramArguments": ["/usr/local/bin/x"] });
        assert!(is_app(&bin("com.valvesoftware.steam.helper"), home, &ids));
        assert!(is_app(&bin("com.github.GitHubClient"), home, &ids));
        assert!(!is_app(&bin("com.github.repo-sync"), home, &ids), "a shared vendor prefix isn't enough");
        std::fs::remove_dir_all(apps).unwrap();
    }

    use std::sync::Arc;

    type Calls = Arc<Mutex<Vec<String>>>;

    /// A Jobs with a temp home and a fake runner: it records every call, keeps the "crontab" in memory
    /// and answers `plutil -convert json` with `plist`. Nothing real is run or written
    fn fake(tag: &str, crontab: &str, plist: &str) -> (Jobs, PathBuf, Calls, Arc<Mutex<String>>) {
        let root = std::env::temp_dir().join(format!("jobs-w-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home/Library/LaunchAgents")).unwrap();
        let (calls, cron): (Calls, _) = (Default::default(), Arc::new(Mutex::new(crontab.to_string())));
        let (c, t, plist, up) = (calls.clone(), cron.clone(), plist.to_string(), Mutex::new(false));
        let agents = root.join("home/Library/LaunchAgents").canonicalize().unwrap();
        let runner: Runner = Box::new(move |file, args, stdin| {
            c.lock().unwrap().push(format!("{file} {}", args.join(" ")));
            let ok = |s: &str| Out { code: 0, stdout: s.into(), stderr: String::new() };
            match (file, args.first().copied()) {
                (CRONTAB, Some("-l")) => ok(&t.lock().unwrap()),
                (CRONTAB, Some("-")) => { *t.lock().unwrap() = stdin.unwrap().into(); ok("") }
                (PLUTIL, Some("-convert")) if args[1] == "xml1" => ok(stdin.unwrap()),
                (PLUTIL, Some("-convert")) => ok(&plist),
                // launchd as a flag: bootstrap loads, bootout unloads, print sees it
                (LAUNCHCTL, Some("list")) => ok(&format!("PID\tStatus\tLabel\n-\t0\t{OLD_PREFIX}sync\n")),
                (LAUNCHCTL, Some("bootstrap")) => { *up.lock().unwrap() = true; ok("") }
                (LAUNCHCTL, Some("bootout")) => { *up.lock().unwrap() = false; ok("") }
                (LAUNCHCTL, Some("print")) if args[1].ends_with(".sync") => {
                    let name = args[1].split('/').next_back().unwrap();
                    ok(&format!("\tpath = {}", agents.join(format!("{name}.plist")).display()))
                }
                (LAUNCHCTL, Some("print")) if !*up.lock().unwrap() => Out { code: 113, stdout: String::new(), stderr: "Could not find service".into() },
                _ => ok(""),
            }
        });
        let home = root.join("home").canonicalize().unwrap();
        let c = calls.clone();
        let tryer: Tryer = std::sync::Arc::new(move |s, t| { c.lock().unwrap().push(format!("/bin/sh -c {s} ({t}s)")); Out::default() });
        (Jobs { last: Default::default(), plists: Default::default(), names: Default::default(), runner, tryer, bins: None, home, cron_lock: Default::default(), stopping: Default::default(), recipe_lock: Default::default() }, root.join("data"), calls, cron)
    }

    mod recipe_tests {
        include!("jobs/recipe_tests.rs");
    }

    mod migration_tests {
        include!("jobs/migration_tests.rs");
    }

    fn backups(data: &Path) -> usize { std::fs::read_dir(data.join("jobs-backup")).map(|d| d.count()).unwrap_or(0) }

    #[test]
    fn launchd_create_save_toggle_run_delete() {
        let (j, data, calls, _) = fake("ld", "", r#"{"Label":"com.t.a","ProgramArguments":["/bin/sh","-c","echo hi"],"StartInterval":300,"EnvironmentVariables":{"A":"1"}}"#);
        let (d, path) = (domain(), j.home.join("Library/LaunchAgents/com.t.a.plist"));
        let ps = path.to_string_lossy().into_owned();
        j.create(&data, &json!({ "scheduler": "launchd", "label": "com.t.a", "command": "echo hi", "schedule": { "StartInterval": 300 } })).unwrap();
        let on_disk = || serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk(), json!({ "Label": "com.t.a", "ProgramArguments": ["/bin/sh", "-c", "echo hi"], "StartInterval": 300 }));
        let xml1 = format!("{PLUTIL} -convert xml1 -o - -");
        assert_eq!(*calls.lock().unwrap(), [xml1.clone(), format!("{LAUNCHCTL} enable {d}/com.t.a"), format!("{PLUTIL} -lint {ps}"), format!("{LAUNCHCTL} bootstrap {d} {ps}")]);
        assert!(j.create(&data, &json!({ "scheduler": "launchd", "label": "com.t.a", "command": "x", "schedule": { "RunAtLoad": true } })).is_err(), "no overwrite");

        let list = parse_list("PID\tStatus\tLabel\n-\t0\tcom.t.a\n");
        let row = launchd_job(&json!({ "Label": "com.t.a", "ProgramArguments": ["/bin/sh", "-c", "echo hi"] }), &ps, "user", &list);
        let id = row["id"].clone();
        *j.last.lock().unwrap() = vec![row];
        calls.lock().unwrap().clear();
        j.save(&data, &json!({ "id": id, "command": "echo bye", "schedule": { "RunAtLoad": true } })).unwrap();
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing left beside it");
        assert_eq!(on_disk(), json!({ "Label": "com.t.a", "ProgramArguments": ["/bin/sh", "-c", "echo bye"], "RunAtLoad": true, "EnvironmentVariables": { "A": "1" } }));
        assert_eq!(*calls.lock().unwrap(), [format!("{PLUTIL} -convert json -o - {ps}"), format!("{LAUNCHCTL} print {d}/com.t.a"), format!("{LAUNCHCTL} bootout {d}/com.t.a"), format!("{LAUNCHCTL} print {d}/com.t.a"), xml1.clone(), format!("{PLUTIL} -lint {ps}"), format!("{LAUNCHCTL} bootstrap {d} {ps}")]);
        assert_eq!(backups(&data), 1);

        calls.lock().unwrap().clear();
        assert_eq!(j.save(&data, &json!({ "id": id })).unwrap()["message"], "Nothing changed");
        assert!(calls.lock().unwrap().is_empty());
        j.toggle(&data, &json!({ "id": id, "enable": false })).unwrap();
        j.toggle(&data, &json!({ "id": id, "enable": true })).unwrap();
        j.run_now(&data, &json!({ "id": id })).unwrap();
        j.delete(&data, &json!({ "id": id })).unwrap();
        let print = format!("{LAUNCHCTL} print {d}/com.t.a");
        assert_eq!(*calls.lock().unwrap(), [print.clone(), format!("{LAUNCHCTL} bootout {d}/com.t.a"), format!("{LAUNCHCTL} disable {d}/com.t.a"), print.clone(),
            print.clone(), format!("{LAUNCHCTL} enable {d}/com.t.a"), format!("{PLUTIL} -lint {ps}"), format!("{LAUNCHCTL} bootstrap {d} {ps}"),
            print.clone(), format!("{LAUNCHCTL} kickstart {d}/com.t.a"), print.clone(), format!("{LAUNCHCTL} bootout {d}/com.t.a"), format!("{LAUNCHCTL} enable {d}/com.t.a")]);
        assert!(!path.exists());
        assert_eq!(backups(&data), 2);
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    /// One launchd for the tests below: which plist is loaded, how many more `print`s still see a job told to
    /// stop, and how many `bootstrap`s fail. `plutil` reads the JSON the fake writes
    #[derive(Default)]
    struct Launchd { from: Option<PathBuf>, lingers: usize, refuses: usize, mute: bool, dying: bool }

    fn launchd(tag: &str) -> (Jobs, PathBuf, Calls, Arc<Mutex<Launchd>>) {
        let (mut j, data, calls, _) = fake(tag, "", "");
        let state: Arc<Mutex<Launchd>> = Default::default();
        let (c, st) = (calls.clone(), state.clone());
        j.runner = Box::new(move |file, args, stdin| {
            c.lock().unwrap().push(format!("{} {}", Path::new(file).file_name().unwrap().to_string_lossy(), args.join(" ")));
            let ok = |s: String| Out { code: 0, stdout: s, stderr: String::new() };
            let mut st = st.lock().unwrap();
            match (file, args[0]) {
                (PLUTIL, "-convert") if args[1] == "xml1" => ok(stdin.unwrap().into()),
                (PLUTIL, "-convert") => ok(std::fs::read_to_string(args[4]).unwrap()),
                (LAUNCHCTL, "print") if st.mute => Out { code: -1, stdout: String::new(), stderr: "timed out after 10s".into() },
                (LAUNCHCTL, "bootout") => { st.dying = true; if st.lingers == 0 { st.from = None; } ok(String::new()) }
                (LAUNCHCTL, "bootstrap") if st.refuses > 0 || st.from.is_some() => { st.refuses = st.refuses.saturating_sub(1); Out { code: 5, stdout: String::new(), stderr: "Bootstrap failed: 5: Input/output error".into() } }
                (LAUNCHCTL, "bootstrap") => { st.from = Some(args[2].into()); st.dying = false; ok(String::new()) }
                (LAUNCHCTL, "print") => match st.from.clone() {
                    Some(p) => { if st.dying && st.lingers > 0 { st.lingers -= 1; if st.lingers == 0 { st.from = None; } } ok(format!("x = {{\n\tpath = {}\n\tstate = running\n}}", p.display())) }
                    None => Out { code: 113, stdout: String::new(), stderr: "Could not find service".into() },
                },
                _ => ok(String::new()),
            }
        });
        (j, data, calls, state)
    }

    /// A plist on disk and its row, as a scan that saw nothing loaded would list it. Answers (path, id)
    fn agent(j: &Jobs, file: &str) -> (PathBuf, Value) {
        let path = j.home.join("Library/LaunchAgents").join(file);
        std::fs::write(&path, r#"{"Label":"com.t.a","ProgramArguments":["/bin/sh","-c","serve"],"KeepAlive":true}"#).unwrap();
        let row = launchd_job(&json!({ "Label": "com.t.a" }), &path.to_string_lossy(), "user", &HashMap::new());
        let id = row["id"].clone();
        j.last.lock().unwrap().push(row);
        (path, id)
    }

    #[test]
    fn a_save_that_cannot_write_leaves_the_job_on() {
        use std::os::unix::fs::PermissionsExt;
        let (j, data, _, st) = launchd("nowrite");
        let (path, id) = agent(&j, "com.t.a.plist");
        let was = std::fs::read(&path).unwrap();
        st.lock().unwrap().from = Some(path.clone());
        let tmp = path.with_extension("plist.hunt-tmp");
        std::fs::create_dir(&tmp).unwrap(); // the new file can't be written
        assert!(j.save(&data, &json!({ "id": id, "command": "other" })).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), was);
        assert_eq!(st.lock().unwrap().from.as_deref(), Some(path.as_path()), "it's running as before");
        std::fs::remove_dir(&tmp).unwrap();
        // a folder that takes no new files still lets its own job be changed
        let dir = path.parent().unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let saved = j.save(&data, &json!({ "id": id, "command": "other" }));
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        saved.unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("other") && st.lock().unwrap().from.is_some());
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn deleting_a_job_loaded_since_the_scan_stops_it() {
        let (j, data, _, st) = launchd("staledel");
        let (path, id) = agent(&j, "com.t.a.plist");
        st.lock().unwrap().from = Some(path.clone());
        j.delete(&data, &json!({ "id": id })).unwrap();
        assert!(!path.exists() && st.lock().unwrap().from.is_none(), "no plist and nothing left running");
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_copy_with_the_same_label_never_stops_the_original() {
        let (j, data, calls, st) = launchd("copylabel");
        let (original, _) = agent(&j, "com.t.a.plist");
        let (copy, id) = agent(&j, "com.t.a copy.plist");
        st.lock().unwrap().from = Some(original.clone());
        for on in [false, true] { assert!(j.toggle(&data, &json!({ "id": id, "enable": on })).unwrap_err().msg.contains("com.t.a.plist"), "{on}"); }
        assert!(j.run_now(&data, &json!({ "id": id })).is_err(), "it would start the original");
        j.save(&data, &json!({ "id": id, "command": "other" })).unwrap();
        assert!(std::fs::read_to_string(&copy).unwrap().contains("other") && std::fs::read_to_string(&original).unwrap().contains("serve"));
        j.delete(&data, &json!({ "id": id })).unwrap();
        assert!(!copy.exists() && original.exists());
        assert_eq!(st.lock().unwrap().from, Some(original), "the original is still loaded");
        assert!(calls.lock().unwrap().iter().all(|c| !["bootout", "disable", "enable", "bootstrap", "kickstart"].iter().any(|w| c.contains(w))), "{:?}", calls.lock().unwrap());
        // the original switched off, not loaded: deleting a copy doesn't switch it back on
        st.lock().unwrap().from = None;
        let (_, id) = agent(&j, "com.t.a copy.plist");
        j.delete(&data, &json!({ "id": id })).unwrap();
        assert!(!calls.lock().unwrap().iter().any(|c| c.contains("enable")));
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_save_waits_for_the_job_to_stop_and_says_when_it_is_left_off() {
        let (j, data, _, st) = launchd("slowstop");
        let (path, id) = agent(&j, "com.t.a.plist");
        let up = |lingers, refuses| *st.lock().unwrap() = Launchd { from: Some(path.clone()), lingers, refuses, ..Default::default() };
        let save = |cmd: &str| j.save(&data, &json!({ "id": id, "command": cmd }));
        up(4, 0);
        save("serve2").unwrap();
        assert!(st.lock().unwrap().from.is_some(), "loaded again once the old one was gone");
        // the new plist is refused, the old one loads again
        up(0, 1);
        assert!(!save("serve3").unwrap_err().msg.contains("off now"));
        assert!(st.lock().unwrap().from.is_some());
        // neither loads
        up(0, 2);
        assert!(save("serve3").unwrap_err().msg.contains("the job is off now"));
        // it never stops
        up(usize::MAX, 0);
        assert!(save("serve3").unwrap_err().msg.contains("the job is off now"));
        assert!(std::fs::read_to_string(&path).unwrap().contains("serve2"), "nothing was saved by any of them");
        // enabling it then: refused while it still hangs on, loaded for real once it lets go
        let on = || j.toggle(&data, &json!({ "id": id, "enable": true }));
        assert!(on().unwrap_err().msg.contains("still hasn't"));
        st.lock().unwrap().lingers = 3;
        on().unwrap();
        assert!(st.lock().unwrap().from.is_some());
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn disabling_waits_for_a_slow_job_so_enabling_it_loads_it() {
        let (j, data, _, st) = launchd("slowoff");
        let (path, id) = agent(&j, "com.t.a.plist");
        let toggle = |on: bool| j.toggle(&data, &json!({ "id": id, "enable": on }));
        *st.lock().unwrap() = Launchd { from: Some(path.clone()), lingers: 4, ..Default::default() };
        toggle(false).unwrap();
        assert!(st.lock().unwrap().from.is_none(), "gone by the time it says so");
        toggle(true).unwrap();
        assert!(st.lock().unwrap().from.is_some());
        *st.lock().unwrap() = Launchd { from: Some(path), lingers: usize::MAX, ..Default::default() };
        assert!(toggle(false).unwrap_err().msg.contains("still hasn't"));
        j.save(&data, &json!({ "id": id, "command": "other" })).unwrap();
        assert!(std::fs::read_to_string(j.home.join("Library/LaunchAgents/com.t.a.plist")).unwrap().contains("other"));
        assert!(st.lock().unwrap().dying, "saved, and not loaded again: it was turned off");
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn no_answer_from_launchd_is_not_a_job_that_isnt_loaded() {
        let (j, data, calls, st) = launchd("mute");
        let (path, id) = agent(&j, "com.t.a.plist");
        *st.lock().unwrap() = Launchd { from: Some(path.clone()), mute: true, ..Default::default() };
        let before = std::fs::read(&path).unwrap();
        for r in [j.delete(&data, &json!({ "id": id })), j.save(&data, &json!({ "id": id, "command": "other" })), j.toggle(&data, &json!({ "id": id, "enable": false })), j.run_now(&data, &json!({ "id": id }))] {
            assert!(r.unwrap_err().msg.contains("couldn't tell whether the job is loaded: timed out"));
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!calls.lock().unwrap().iter().any(|c| ["bootout", "able ", "kickstart", "xml1"].iter().any(|w| c.contains(w))));
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    /// Checked by hand on two small disk images, one mounted in DerivedData itself and one deeper: rm -x spares only the deeper one
    #[test]
    fn the_xcode_clean_never_hands_a_mounted_disk_to_rm() {
        assert!(XCODE_CLEAN.contains("/usr/bin/find -x \"$d\" -mindepth 1 -delete") && !XCODE_CLEAN.contains("/bin/rm"), "{XCODE_CLEAN}");
    }

    #[test]
    fn an_xcode_clean_that_left_something_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let locked = tmp.path().join("Library/Developer/Xcode/DerivedData/a");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("f"), "x").unwrap();
        let run = || std::process::Command::new("/bin/sh").args(["-c", XCODE_CLEAN]).env("HOME", tmp.path()).output().unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let o = run();
        assert!(!o.status.success() && !o.stderr.is_empty() && locked.join("f").exists());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(run().status.success() && !locked.exists());
        assert!(run().status.success(), "nothing to clean isn't a failure");
        std::fs::remove_dir_all(tmp.path().join("Library")).unwrap();
        assert!(run().status.success(), "nor is no Xcode");
    }

    #[test]
    fn a_crontab_hunt_cannot_read_whole_is_never_written() {
        let (mut j, data, _, _) = fake("latin", "", "");
        let tab = j.home.join("tab");
        let text = b"# sauvegarde caf\xe9\n0 3 * * * /usr/local/bin/backup\n";
        std::fs::write(&tab, text).unwrap();
        // the real runner over a file standing in for the crontab
        let f = tab.to_string_lossy().into_owned();
        j.runner = Box::new(move |file, args, stdin| match (file, args[0]) {
            (CRONTAB, "-l") => real_run("/bin/cat", &[&f], None),
            (CRONTAB, "-") => real_run("/bin/sh", &["-c", &format!("cat > '{f}'")], stdin),
            _ => panic!("{file}"),
        });
        *j.last.lock().unwrap() = parse_crontab(&String::from_utf8_lossy(text));
        let id = j.last.lock().unwrap()[0]["id"].clone();
        let new = json!({ "scheduler": "cron", "command": "echo hi", "schedule": "0 9 * * *" });
        for r in [j.create(&data, &new), j.toggle(&data, &json!({ "id": id, "enable": false })), j.delete(&data, &json!({ "id": id })),
            j.save(&data, &json!({ "id": id, "schedule": "@daily" })), j.bulk(&data, &json!({ "ids": [id], "op": "delete" })), j.migrate_cron(&data).map(|_| json!({}))] {
            assert!(r.unwrap_err().msg.contains("changed nothing: it holds text that isn't UTF-8"));
        }
        assert_eq!(std::fs::read(&tab).unwrap(), text);
        assert_eq!(backups(&data), 0);
        // no crontab yet is the one failure that means empty
        for (stderr, fine) in [("crontab: no crontab for me", true), ("", false), ("timed out after 10s", false)] {
            j.runner = Box::new(move |_, a, _| if a[0] == "-l" { Out { code: 1, stdout: String::new(), stderr: stderr.into() } } else { Out::default() });
            assert_eq!(j.create(&data, &new).is_ok(), fine, "{stderr:?}");
        }
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_cron_line_with_input_keeps_its_command() {
        let orig = "0 9 * * * /usr/bin/mail -s hi me%Good  morning\n";
        let (j, data, _, cron) = fake("percent", orig, "");
        *j.last.lock().unwrap() = parse_crontab(orig);
        let row = j.last.lock().unwrap()[0].clone();
        assert!(j.save(&data, &json!({ "id": row["id"], "command": "/usr/bin/mail -s hello me%Good  morning" })).unwrap_err().msg.contains("crontab -e"));
        assert_eq!(*cron.lock().unwrap(), orig);
        // only the schedule, also from a page that sends the command along unchanged
        for (when, p) in [("0 8 * * *", json!({})), ("0 7 * * *", json!({ "command": row["program"] }))] {
            *cron.lock().unwrap() = orig.into();
            let mut p = p; p["id"] = row["id"].clone(); p["schedule"] = json!(when);
            j.save(&data, &p).unwrap();
            assert_eq!(*cron.lock().unwrap(), orig.replace("0 9 * * *", when));
        }
        assert!(bare_percent("a%b") && bare_percent(r"a\\%b") && !bare_percent(r"date +\%F") && !bare_percent("ls"));
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn writes_outside_launch_agents_are_refused() {
        let (j, data, calls, _) = fake("guard", "", "{}");
        let la = j.home.join("Library/LaunchAgents");
        let outside = j.home.join("evil.plist");
        assert!(j.write("user", &la.join("../../evil.plist"), Some(b"x")).is_err());
        assert!(j.write("user", &outside, Some(b"x")).is_err());
        assert!(j.write("system-agent", &la.join("ok.plist"), Some(b"x")).is_err(), "scope must be user");
        assert!(j.write("user", Path::new("/Library/LaunchAgents/x.plist"), None).is_err());
        std::fs::write(&outside, "keep").unwrap();
        std::os::unix::fs::symlink(&outside, la.join("link.plist")).unwrap();
        assert!(j.write("user", &la.join("link.plist"), Some(b"x")).is_err(), "a symlink out is refused");
        // a write that fails leaves the job as it was, and one that works keeps who may read it
        use std::os::unix::fs::PermissionsExt;
        let own = la.join("own.plist");
        std::fs::write(&own, "whole").unwrap();
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::create_dir(la.join("own.plist.hunt-tmp")).unwrap();
        assert!(j.write("user", &own, Some(b"half")).is_err());
        assert_eq!(std::fs::read_to_string(&own).unwrap(), "whole");
        std::fs::remove_dir(la.join("own.plist.hunt-tmp")).unwrap();
        j.write("user", &own, Some(b"new")).unwrap();
        assert_eq!((std::fs::read_to_string(&own).unwrap().as_str(), own.metadata().unwrap().permissions().mode() & 0o777), ("new", 0o600));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        // a row pointing outside, a system row and a bad label never reach the runner
        let list = HashMap::new();
        *j.last.lock().unwrap() = vec![launchd_job(&json!({ "Label": "a" }), &outside.to_string_lossy(), "user", &list),
            launchd_job(&json!({ "Label": "b" }), "/Library/LaunchAgents/b.plist", "system-agent", &list)];
        let rows = j.last.lock().unwrap().clone();
        for r in rows { assert!(j.delete(&data, &json!({ "id": r["id"] })).is_err()); }
        assert!(j.create(&data, &json!({ "scheduler": "launchd", "label": "../x", "command": "x", "schedule": { "RunAtLoad": true } })).is_err());
        assert!(calls.lock().unwrap().is_empty());
        assert!(valid_label("com.a-b_c.1") && !valid_label("a b") && !valid_label("a/b") && !valid_label(""));
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn backups_keep_the_newest_ten_per_job() {
        let data = std::env::temp_dir().join(format!("jobs-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        for i in 0..12 { backup(&data, "com.t", format!("v{i}").as_bytes()).unwrap(); }
        backup(&data, "com.t.other", b"x").unwrap();
        let mut kept: Vec<_> = std::fs::read_dir(data.join("jobs-backup")).unwrap().flatten().map(|e| e.path())
            .filter(|p| !p.to_string_lossy().contains("other")).collect();
        kept.sort();
        assert_eq!(kept.len(), 10);
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), "v2");
        assert_eq!(std::fs::read_dir(data.join("jobs-backup")).unwrap().count(), 11, "another job's backup stays");
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn cron_edits_keep_every_other_line() {
        let orig = "MAILTO=\"\"\n# my notes   \n*/5 * * * *  /usr/bin/true  --flag\r\n\n@daily ~/bin/clean.sh";
        let (j, data, calls, cron) = fake("cron", orig, "");
        let scan = |j: &Jobs, t: &str| { let r = parse_crontab(t); *j.last.lock().unwrap() = r.clone(); r };
        let rows = scan(&j, orig);
        j.toggle(&data, &json!({ "id": rows[0]["id"], "enable": false })).unwrap();
        let off = cron.lock().unwrap().clone();
        assert_eq!(off, orig.replace("*/5", &format!("{OFF}*/5")));
        let rows = scan(&j, &off);
        assert_eq!((rows.len(), rows[0]["loaded"].clone()), (2, json!(false)));
        j.toggle(&data, &json!({ "id": rows[0]["id"], "enable": true })).unwrap();
        assert_eq!(*cron.lock().unwrap(), orig, "uncomment gives back the exact text");

        let rows = scan(&j, orig);
        j.save(&data, &json!({ "id": rows[0]["id"], "schedule": "*/10 * * * *" })).unwrap();
        assert_eq!(*cron.lock().unwrap(), orig.replace("*/5 * * * *  /usr/bin/true  --flag", "*/10 * * * * /usr/bin/true  --flag"), "unchanged command keeps its text");
        *cron.lock().unwrap() = orig.into();
        j.save(&data, &json!({ "id": rows[1]["id"], "command": "~/bin/sweep.sh", "schedule": "0 4 * * 1" })).unwrap();
        assert_eq!(*cron.lock().unwrap(), orig.replace("@daily ~/bin/clean.sh", "0 4 * * 1 ~/bin/sweep.sh"));
        let t = cron.lock().unwrap().clone();
        let rows = scan(&j, &t);
        j.delete(&data, &json!({ "id": rows[0]["id"] })).unwrap();
        assert_eq!(*cron.lock().unwrap(), t.replace("*/5 * * * *  /usr/bin/true  --flag\r\n", ""));
        let t = cron.lock().unwrap().clone();
        j.create(&data, &json!({ "scheduler": "cron", "command": "date +%F", "schedule": "@reboot" })).unwrap();
        assert_eq!(*cron.lock().unwrap(), format!("{t}\n@reboot date +\\%F\n"));
        j.create(&data, &json!({ "scheduler": "cron", "command": "date +%F", "schedule": "@reboot" })).unwrap();
        assert_eq!(*cron.lock().unwrap(), format!("{t}\n@reboot date +\\%F\n"), "an exact duplicate isn't added");
        assert_eq!(parse_crontab(&cron.lock().unwrap()).last().unwrap()["program"], "date +%F", "shown unescaped");
        assert!(j.create(&data, &json!({ "scheduler": "cron", "command": "x", "schedule": "* * *" })).is_err());
        assert_eq!(backups(&data), 6);
        assert!(calls.lock().unwrap().iter().all(|c| c.starts_with(CRONTAB)));
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn bulk_deletes_two_cron_lines_in_one_write() {
        let orig = "MAILTO=\"\"\n0 1 * * * /bin/a\n0 2 * * * /bin/b\n0 3 * * * /bin/c\n";
        let (j, data, calls, cron) = fake("bulk", orig, "");
        let rows = parse_crontab(orig);
        *j.last.lock().unwrap() = rows.clone();
        assert_eq!(j.bulk(&data, &json!({ "op": "delete", "ids": [rows[0]["id"], rows[2]["id"]] })).unwrap()["done"], 2);
        assert_eq!(*cron.lock().unwrap(), "MAILTO=\"\"\n0 2 * * * /bin/b\n");
        assert_eq!(calls.lock().unwrap().iter().filter(|c| c.ends_with(" -")).count(), 1, "one crontab write");
        let rows = parse_crontab(&cron.lock().unwrap());
        *j.last.lock().unwrap() = rows.clone();
        assert!(j.bulk(&data, &json!({ "op": "delete", "ids": [rows[0]["id"], "nope"] })).is_err(), "one unknown id refuses the batch");
        assert_eq!(*cron.lock().unwrap(), "MAILTO=\"\"\n0 2 * * * /bin/b\n", "and nothing changed");
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_stale_id_refuses_the_batch_and_edits_touch_one_line() {
        let orig = "0 1 * * * /bin/a\n0 1 * * * /bin/a\n0 2 * * * /bin/b\n";
        let (j, data, _, cron) = fake("stale", orig, "");
        let rows = parse_crontab(orig);
        *j.last.lock().unwrap() = rows.clone();
        j.toggle(&data, &json!({ "id": rows[0]["id"], "enable": false })).unwrap();
        assert_eq!(*cron.lock().unwrap(), format!("{OFF}0 1 * * * /bin/a\n0 1 * * * /bin/a\n0 2 * * * /bin/b\n"), "the twin line stays byte for byte");
        *cron.lock().unwrap() = "0 2 * * * /bin/b\n".into(); // changed behind Hunt's back
        assert!(j.bulk(&data, &json!({ "op": "delete", "ids": [rows[0]["id"], rows[2]["id"]] })).is_err());
        assert_eq!(*cron.lock().unwrap(), "0 2 * * * /bin/b\n", "nothing written");
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_clean_guard_refuses_every_dangerous_folder() {
        let (j, data, calls, _) = fake("cleanguard", "", "");
        let h = &j.home;
        for d in [".aws", ".config/x", ".kube", ".cache/x", "Projects/app/.git", "Projects/app/node_modules", "Documents/Work", "Pictures/Photos Library.photoslibrary", "Library/Messages/Attachments", "Library/Mail", "Library/CloudStorage/Dropbox", "proj/My.photoslibrary/x", "Library/Developer/Xcode/DerivedData/A", "Desktop", "Library", "Pictures", ".ssh/keys", "Library/Keychains", "Library/Mobile Documents/x", "Downloads", "Library/Caches/pnpm", "proj/cache"] { std::fs::create_dir_all(h.join(d)).unwrap(); }
        std::os::unix::fs::symlink(h.join("Documents"), h.join("Downloads/docs-link")).unwrap();
        let hs = h.to_string_lossy().into_owned();
        for bad in ["/", "/etc", "/usr", "/System", "/Library", "/Applications", "/private/var", "~", "~/", &hs, "~/Documents", "~/Desktop", "~/Library",
            "~/Library/", "~/Pictures", "~/.ssh", "~/.ssh/keys", "~/Library/Keychains", "~/Library/Mobile Documents/x", "~/Downloads/../Documents",
            "~/Downloads/docs-link", "~/nope", "relative/path", "", "~/Library/Caches/pnpm\n", "~/Pictures/Photos Library.photoslibrary", "~/Documents/Work",
            "~/Library/Messages/Attachments", "~/Library/Mail", "~/Library/CloudStorage/Dropbox", "~/proj/My.photoslibrary/x", "~/Library/Developer", "/tmp", "~/.aws", "~/.config/x", "~/.kube",
            "~/Projects/app", "~/Projects/app/node_modules"] {
            assert!(clean_dir(h, bad).is_err(), "{bad:?} must be refused");
            assert!(j.dryrun(&json!({ "clean": { "dir": bad, "days": 7 } }), false).is_err(), "dry run {bad:?}");
            assert!(j.create(&data, &json!({ "scheduler": "launchd", "label": "x.y", "command": "x", "clean": { "dir": bad, "days": 7 }, "schedule": { "RunAtLoad": true } })).is_err());
        }
        assert!(calls.lock().unwrap().is_empty(), "nothing ran for a refused folder");
        assert!(clean_dir(h, "~/.cache/x").is_ok() && clean_dir(h, "~/Library/Developer/Xcode/DerivedData/A").is_ok() && clean_dir(h, "~/Library/Caches/pnpm").is_ok() && clean_dir(h, "~/Downloads").is_ok() && clean_dir(h, &format!("{hs}/proj/cache")).is_ok());
        let tmp = Path::new("/tmp").join(format!("hunt-jobs-guard-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(clean_dir(h, &tmp.to_string_lossy()).is_ok(), "/tmp is the one place outside home");
        std::fs::remove_dir(&tmp).unwrap();
        assert!(j.dryrun(&json!({ "clean": { "dir": "~/Downloads", "days": 0 } }), false).is_err(), "days must be at least 1");
        std::fs::create_dir_all(h.join(".git")).unwrap();
        assert!(clean_dir(h, "~/Downloads").is_ok(), "a dotfiles repo at ~ itself doesn't count");
        std::fs::create_dir_all(h.join("Downloads/deep/1/2/3/4/5/6/7/8/9")).unwrap();
        for i in 0..2000 { std::fs::create_dir_all(h.join(format!("Downloads/many/{i}"))).unwrap(); }
        std::fs::create_dir_all(h.join("Downloads/proj/.git")).unwrap();
        assert!(clean_dir(h, "~/Downloads").is_ok(), "a big, deep folder with a repo inside is fine: the find prunes the repo");
        assert!(clean_dir(h, "~/Downloads/proj").is_err() && clean_dir(h, "~/Downloads/proj/.git").is_err());
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn several_cleaners_run_in_a_row_and_one_failing_doesnt_stop_the_rest() {
        let (j, data, _, _) = fake("multi", "", "");
        std::fs::create_dir_all(j.home.join("Downloads")).unwrap();
        let cmd = j.clean_cmd(&json!({ "clean": { "cleaners": ["pnpm", "xcode"], "dir": "~/Downloads", "days": 30 } })).unwrap().unwrap();
        assert!(cmd.starts_with("f=0; ( '") && cmd.contains("pnpm' store prune ) || f=$((f+1)); ( d=\"$HOME/Library/Developer/Xcode/DerivedData\""), "{cmd}");
        assert!(cmd.contains("-ctime +30 -exec /bin/rm -f") && cmd.ends_with("of 3 cleaners ok\"; [ $f -eq 0 ]"), "{cmd}");
        // one cleaner alone is just its command; an unknown one, nothing, or a guarded folder is refused
        assert!(j.clean_cmd(&json!({ "clean": { "cleaners": ["docker"] } })).unwrap().unwrap().ends_with("docker' builder prune -f"));
        assert!(j.clean_cmd(&json!({ "clean": { "cleaners": ["rm -rf ~"] } })).is_err());
        assert!(j.clean_cmd(&json!({ "clean": { "cleaners": [] } })).is_err());
        assert!(j.clean_cmd(&json!({ "clean": { "cleaners": ["npm"], "dir": "~", "days": 3 } })).is_err());
        // the sequence itself, through a real sh with harmless steps: the failure is counted, the rest still run
        let o = real_run("/bin/sh", &["-c", &clean_seq(&["echo a".into(), "false".into(), "echo b".into()])], None);
        assert_eq!((o.code, o.stdout.as_str()), (1, "a\nb\nhunt: 2 of 3 cleaners ok\n"));
        // Run once now: a minute per cleaner by default, capped at 300s; a set timeout wins
        let secs = |c: Value, t: u64| j.try_script(&json!({ "clean": c, "advanced": { "timeout": t } })).unwrap().1;
        assert_eq!(secs(json!({ "cleaners": ["npm", "xcode"], "dir": "~/Downloads", "days": 3 }), 0), 180);
        assert_eq!(secs(json!({ "cleaners": ["npm", "pnpm", "brew", "go", "pip", "docker"] }), 0), 300);
        assert_eq!(secs(json!({ "cleaners": ["npm"] }), 20), 20);
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_dry_run_only_lists_and_a_clean_job_is_built_server_side() {
        let (j, data, calls, _) = fake("dry", "", "");
        let dir = j.home.join("Library/Caches/x");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 1000]).unwrap();
        // the fake runner answers find with nothing: swap in one that lists a.bin, recording the call
        let (c, d2) = (calls.clone(), dir.clone());
        let j = Jobs { runner: Box::new(move |f, a, _| { c.lock().unwrap().push(format!("{f} {}", a.join(" "))); Out { code: 0, stdout: format!("{}\n", d2.join("a.bin").display()), stderr: String::new() } }), ..j };
        let r = j.dryrun(&json!({ "clean": { "dir": "~/Library/Caches/x", "days": 7 } }), false).unwrap();
        assert_eq!(r["command"], json!(j.clean_cmd(&json!({ "clean": { "dir": "~/Library/Caches/x", "days": 7 } })).unwrap().unwrap()));
        assert!(j.dryrun(&json!({ "clean": { "cleaners": ["npm"] } }), false).unwrap()["command"].as_str().unwrap().ends_with("npm' cache clean --force"), "no folder: just the command, no walk");
        assert_eq!((r["count"].clone(), r["bytes"].clone(), r["sample"][0].clone()), (json!(1), json!(1000), json!("~/Library/Caches/x/a.bin")));
        let ds = dir.to_string_lossy();
        assert_eq!(*calls.lock().unwrap(), [format!("/usr/bin/find {}", dry_args(&ds, "+7").join(" "))]);
        assert!(dir.join("a.bin").exists());
        let cmd = j.clean_cmd(&json!({ "clean": { "dir": "~/Library/Caches/x", "days": 14 } })).unwrap().unwrap();
        let keep = r"-mindepth 1 -type d -exec /bin/test -e {}/.git \; -prune -o";
        assert_eq!(cmd, format!(r"/usr/bin/find -x '{ds}' {keep} \( -type f -o -type l \) -ctime +14 -exec /bin/rm -f {{}} + ; s=$?; /usr/bin/find -x '{ds}' {keep} -type d -print0 | /usr/bin/sort -rz | /usr/bin/xargs -0 /bin/rmdir 2>/dev/null; [ $s -eq 0 ]"));
        assert!(!cmd.contains("-delete") && !cmd.contains("-depth"), "-prune must stay in effect");

        // the real find, read-only (-print), over a folder with a repo inside: the repo's files never show up
        let t = j.home.join("Downloads/mix");
        for f in ["a.txt", "sub/b.txt", "repo/.git/HEAD", "repo/src/c.rs", "sub/deep/repo2/.git/x", "sub/deep/repo2/d.txt"] {
            std::fs::create_dir_all(t.join(f).parent().unwrap()).unwrap();
            std::fs::write(t.join(f), "x").unwrap();
        }
        let ts = t.to_string_lossy().into_owned();
        let o = real_run("/usr/bin/find", &dry_args(&ts, "-1").iter().map(String::as_str).collect::<Vec<_>>(), None);
        assert_eq!(o.code, 0, "{}", o.stderr);
        let mut got: Vec<_> = o.stdout.lines().map(|l| l.strip_prefix(&format!("{ts}/")).unwrap_or(l).to_string()).collect();
        got.sort();
        assert_eq!(got, ["a.txt", "sub/b.txt"]);
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn advanced_options_timeout_and_multi_day_schedules_reach_the_plist() {
        let (j, data, _, _) = fake("adv", "", "");
        let path = j.home.join("Library/LaunchAgents/dev.hunt.t.plist");
        let cal = json!([{ "Weekday": 1, "Hour": 9, "Minute": 0 }, { "Weekday": 3, "Hour": 9, "Minute": 0 }]);
        j.create(&data, &json!({ "scheduler": "launchd", "label": "dev.hunt.t", "command": "echo hi", "schedule": { "StartCalendarInterval": cal, "RunAtLoad": true },
            "advanced": { "cwd": "~/Library", "env": { "PATH": "/opt/homebrew/bin:/usr/bin", "A_1": "x y" }, "log": "~/Library/Logs/Hunt/dev.hunt.t.log", "timeout": 60 } })).unwrap();
        let d: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let log = j.home.join("Library/Logs/Hunt/dev.hunt.t.log");
        assert_eq!(d, json!({ "Label": "dev.hunt.t", "ProgramArguments": ["/usr/bin/perl", "-e", ALARM, "60", "/bin/sh", "-c", "echo hi"], "StartCalendarInterval": cal, "RunAtLoad": true,
            "WorkingDirectory": j.home.join("Library"), "EnvironmentVariables": { "PATH": "/opt/homebrew/bin:/usr/bin", "A_1": "x y" }, "StandardOutPath": log, "StandardErrorPath": log }));
        assert!(log.parent().unwrap().is_dir(), "the log folder is made");
        assert_eq!(sh_cmd(argv("echo hi", 60).as_array().unwrap()), Some(("echo hi".into(), 60)));
        assert_eq!(sh_cmd(argv("x", 0).as_array().unwrap()), Some(("x".into(), 0)));
        assert_eq!(sh_cmd(&[json!("/usr/bin/perl"), json!("-e"), json!("evil"), json!("1"), json!("/bin/sh"), json!("-c"), json!("x")]), None);
        for bad in [json!({ "env": { "A B": "x" } }), json!({ "env": { "A": "x\ny" } }), json!({ "log": "/etc/x.log" }), json!({ "log": "~/../x.log" }), json!({ "cwd": "~/nope" })] {
            assert!(j.create(&data, &json!({ "scheduler": "launchd", "label": "dev.hunt.u", "command": "x", "schedule": { "RunAtLoad": true }, "advanced": bad })).is_err(), "{bad}");
        }
        assert!(launchd_schedule(&json!({ "StartCalendarInterval": [] })).is_err());
        // a refused create leaves no log folder behind
        std::os::unix::fs::symlink("/etc", j.home.join("etc-link")).unwrap();
        assert!(j.create(&data, &json!({ "scheduler": "launchd", "label": "dev.hunt.v", "command": "x", "schedule": { "RunAtLoad": true }, "advanced": { "log": "~/etc-link/x.log" } })).is_err(), "a symlink out of home");
        assert!(j.create(&data, &json!({ "scheduler": "launchd", "label": "dev.hunt.t", "command": "x", "schedule": { "RunAtLoad": true }, "advanced": { "log": "~/NewLogs/a/x.log" } })).is_err(), "label taken");
        assert!(!j.home.join("NewLogs").exists());
        assert!(launchd_schedule(&json!({ "KeepAlive": true, "RunAtLoad": true })).is_ok());
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_test_run_goes_through_the_runner_with_its_folder_and_env() {
        let (j, data, calls, _) = fake("try", "", "");
        j.try_run(&json!({ "command": "echo hi", "advanced": { "cwd": "~/Library", "env": { "A": "1" } } })).unwrap();
        let h = j.home.join("Library");
        assert_eq!(*calls.lock().unwrap(), [format!("/bin/sh -c cd '{}' && exec /usr/bin/env -i 'HOME={}' PATH=/usr/bin:/bin:/usr/sbin:/sbin 'A=1' /bin/sh -c 'echo hi' (60s)", h.display(), j.home.display())]);
        assert_eq!(first_word(r#"A=1 "$HOME/My Scripts/x.sh" --go"#).as_deref(), Some("$HOME/My Scripts/x.sh"));
        assert_eq!(first_word("  'a b' c").as_deref(), Some("a b"));
        std::fs::create_dir_all(j.home.join("My Scripts")).unwrap();
        std::fs::write(j.home.join("My Scripts/x.sh"), "").unwrap();
        for c in [r#""$HOME/My Scripts/x.sh" --go"#, "'~/My Scripts/x.sh'"] { assert_eq!(j.which(&json!({ "command": c }))["found"], true, "{c}"); }
        assert_eq!(j.which(&json!({ "command": "$HOME/nope.sh" }))["found"], false);
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    /// End to end, for real: every cleaner's generated command through Run once now (real /bin/sh, real find
    /// and rm) in a fake home. The tools are stubs that only log their arguments; the Xcode and folder passes
    /// really delete, and only their targets may go
    #[test]
    fn every_cleaner_runs_for_real_in_a_fake_home_and_only_its_targets_go() {
        let (j, data, _, _) = fake("e2e", "", "");
        let root = data.parent().unwrap().canonicalize().unwrap();
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let real = crate::util::home().canonicalize().unwrap();
        // abort before anything runs unless the home is ours, inside the temp dir and nowhere near the real one
        assert!(j.home.starts_with(&root) && root.starts_with(&tmp) && !real.starts_with(&j.home) && !j.home.starts_with(&real), "abort: {:?} isn't a temp home", j.home);
        let (bins, log) = (root.join("bin"), root.join("stub.log"));
        std::fs::create_dir_all(&bins).unwrap();
        for t in ["pnpm", "npm", "yarn", "go", "pip3", "brew", "docker"] {
            let f = bins.join(t);
            std::fs::write(&f, format!("#!/bin/sh\necho \"${{0##*/}} $*\" >> '{}'\n", log.display())).unwrap();
            std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let j = Jobs { bins: Some(bins.clone()), tryer: Arc::new(real_try), ..j };
        let h = j.home.clone();
        let files = |fs: &[&str]| for f in fs { std::fs::create_dir_all(h.join(f).parent().unwrap()).unwrap(); std::fs::write(h.join(f), "x").unwrap(); };
        // the tools' own caches (their stubs must leave them), what Xcode and the folder pass clean, and decoys
        let caches = ["Library/pnpm/store/v3/a", ".npm/_cacache/b", "Library/Caches/Yarn/c", "Library/Caches/go-build/d", "Library/Caches/pip/e"];
        let decoys = ["Documents/keep.txt", "code/app/.git/HEAD", "code/app/main.rs", ".ssh/id_ed25519", "Downloads/outside.txt", "Library/Developer/Xcode/Archives/x.xcarchive",
            "Downloads/old/repo/.git/HEAD", "Downloads/old/repo/src.rs"];
        files(&caches); files(&decoys);
        files(&["Library/Developer/Xcode/DerivedData/App-abc/Build/x.o", "Library/Developer/Xcode/DerivedData/Other/y", "Downloads/old/a.dmg", "Downloads/old/sub/b.zip"]);
        std::fs::write(root.join("outside-home.txt"), "x").unwrap();
        // empty folders: nested ones in the target go, one inside a repo there and the target itself stay
        for d in ["Downloads/old/empty/nested/deeper", "Downloads/old/repo/empty-in-repo", "Downloads/empty-outside"] { std::fs::create_dir_all(h.join(d)).unwrap(); }
        let all = ["pnpm", "npm", "yarn", "brew", "go", "pip", "docker", "xcode"];
        let job = json!({ "clean": { "cleaners": all, "dir": "~/Downloads/old", "days": 30 }, "advanced": { "env": { "PATH": bins.to_string_lossy() } } });
        let (script, _) = j.try_script(&job).unwrap();
        assert!(script.contains(&format!("'HOME={}'", h.display())) && script.contains(&j.clean_cmd(&job).unwrap().unwrap().replace('\'', r"'\''")), "{script}");
        assert!(!script.contains("/opt/homebrew") && !script.contains("/usr/local/bin"), "only stubs: {script}");

        let r = j.try_run(&job).unwrap();
        assert_eq!(r["code"], 0, "{r}");
        assert!(r["stdout"].as_str().unwrap().contains("hunt: 9 of 9 cleaners ok"), "{r}");
        let mut logged: Vec<String> = std::fs::read_to_string(&log).unwrap().lines().map(String::from).collect();
        logged.sort();
        assert_eq!(logged, ["brew cleanup -s", "docker builder prune -f", "go clean -cache", "npm cache clean --force", "pip3 cache purge", "pnpm store prune", "yarn cache clean"]);
        let dd = h.join("Library/Developer/Xcode/DerivedData");
        assert!(dd.is_dir() && std::fs::read_dir(&dd).unwrap().next().is_none(), "DerivedData emptied, kept itself");
        let alive = |fs: &[&str]| for f in fs { assert!(h.join(f).exists(), "{f} must survive"); };
        alive(&caches); alive(&decoys);
        alive(&["Downloads/old/a.dmg", "Downloads/old/sub/b.zip"]); // newer than 30 days: the cutoff keeps them
        // the production +30 command: emptied folders go whatever their age, deepest first; never a repo's or the root
        assert!(!h.join("Downloads/old/empty").exists(), "nested empty folders go");
        alive(&["Downloads/old/repo/empty-in-repo", "Downloads/empty-outside", "Downloads/old/sub"]);
        assert!(h.join("Downloads/old").is_dir());
        assert!(root.join("outside-home.txt").exists());

        // the same command with the age flipped so today's files count as old: the rest of it runs as generated
        let (aged, n) = (script.replace("-ctime +30", "-ctime -1"), script.matches("-ctime +30").count());
        assert_eq!(n, 1, "only the file pass has a cutoff");
        let o = real_try(&aged, 60);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert!(!h.join("Downloads/old/a.dmg").exists() && !h.join("Downloads/old/sub").exists(), "old files and the emptied folder go");
        assert!(h.join("Downloads/old").is_dir(), "the folder itself stays");
        alive(&caches); alive(&decoys); // the repo inside the folder is pruned, never entered
        assert!(root.join("outside-home.txt").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn with_stubs_a_missing_stub_fails_and_never_falls_back_to_a_real_tool() {
        let (j, data, _, _) = fake("nostub", "", "");
        let j = Jobs { bins: Some(data.parent().unwrap().join("empty-bin")), ..j };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j.clean_cmd(&json!({ "clean": { "cleaners": ["npm"] } }))));
        assert!(r.is_err(), "a missing stub must fail the test");
        std::fs::remove_dir_all(data.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_test_run_stops_its_whole_group_at_the_timeout() {
        let t = std::time::Instant::now();
        let o = real_try("sleep 30 & echo hi", 20);
        assert_eq!((o.code, o.stdout.trim()), (0, "hi"), "an orphan holding the pipe doesn't block");
        let o = real_try("sleep 30", 1);
        assert_eq!(o.code, -1);
        assert!(o.stderr.contains("timed out") && t.elapsed() < Duration::from_secs(8));
        let o = real_try("head -c 3000000 /dev/zero | tr '\\0' a; echo done >&2", 20);
        assert!(o.stdout.len() < 1_100_000 && o.stdout.ends_with("(output truncated at 1 MiB)") && o.stderr.trim() == "done", "drained past 1 MiB, no SIGPIPE");
    }
}
