//! Running Mac apps: windowed apps, menu bar apps (Bartender, Raycast...) and background
//! agents, each with every process it's responsible for.
//!
//! `lsappinfo list` (checked live, macOS 27) prints one block per app:
//!    4) "Google Chrome" ASN:0x0-0x10010: (in front)
//!       bundleID="com.google.Chrome"
//!       bundle path="/Applications/Google Chrome.app"
//!       executable path=".../MacOS/Google Chrome"
//!       pid = 703 token=[...] type="Foreground" flavor=3 Version="8037.93" ... Arch=ARM64
//!       coalition: 766  { 1059 1476 ... }      <- helpers, XPC services, what it launched
//!       launch time =  2026/10/02 03:57:09 ( ... )
//! type: Foreground (Dock icon), UIElement (menu bar or agent), BackgroundOnly.
//! The coalition is what groups an app's processes, and only lsappinfo shows it, so it stays
//! (one 40ms spawn per scan while the page is open). Info.plist is read with uninstall::plist_json,
//! once per bundle. Quit is the Apple Event an app gets from the Dock, so it can ask to save;
//! macOS asks once per app whether Hunt may send it. Force quit is SIGKILL.
use super::action_body::{decode, ProcessSelection};
use crate::state::Ctx;
use crate::util::{basename, home, pid_of, round1, run, secs, ApiErr, ApiResult};
use regex_lite::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listed {
    pub name: String,
    pub pid: String,
    pub kind: &'static str,
    pub bundle_id: Option<String>,
    pub path: Option<String>,
    pub build: Option<String>,
    pub arch: Option<String>,
    pub front: bool,
    pub launched_at: Option<i64>,
    pub coalition: Vec<String>,
}

/// What doesn't change while an app runs: read once per bundle
#[derive(Debug, Clone, Default)]
struct Info { version: Option<String>, icon: Option<String>, electron: bool }

#[derive(Default)]
pub struct Apps {
    last: Mutex<Vec<Value>>,
    plist: Mutex<HashMap<String, Info>>,
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex { cell.get_or_init(|| Regex::new(pat).unwrap()) }

/// Local time "2026/10/02 03:57:09" as ms since the epoch
fn local_ms(y: i32, mo: i32, d: i32, hms: &str) -> Option<i64> {
    let t: Vec<i32> = hms.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = y - 1900;
    tm.tm_mon = mo - 1;
    tm.tm_mday = d;
    tm.tm_hour = *t.first()?;
    tm.tm_min = *t.get(1).unwrap_or(&0);
    tm.tm_sec = *t.get(2).unwrap_or(&0);
    tm.tm_isdst = -1;
    let s = unsafe { libc::mktime(&mut tm) };
    (s != -1).then_some(s as i64 * 1000)
}

pub fn parse(out: &str) -> Vec<Listed> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    static PID: OnceLock<Regex> = OnceLock::new();
    static TYPE: OnceLock<Regex> = OnceLock::new();
    static ARCH: OnceLock<Regex> = OnceLock::new();
    static FRONT: OnceLock<Regex> = OnceLock::new();
    static LAUNCH: OnceLock<Regex> = OnceLock::new();
    static COAL: OnceLock<Regex> = OnceLock::new();
    // checked by hand: a regex on every line cost more than the rest of the parsing
    let start = |l: &str| { let l = l.trim_start(); l.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix(") \"").is_some() && l.starts_with(|c: char| c.is_ascii_digit()) };
    // one block per app, each starting at its "N) "name"" line
    let mut blocks: Vec<String> = vec![];
    for l in out.split('\n') {
        if start(l) || blocks.is_empty() { blocks.push(l.to_string()); } else { let b = blocks.last_mut().unwrap(); b.push('\n'); b.push_str(l); }
    }
    let mut apps = vec![];
    for block in &blocks {
        // from the first place its fixed text occurs: skipping to that is what the regex is slow at
        let from = |r: &Regex, text: &str| block.find(text).and_then(|at| r.captures_at(block, at));
        let cap = |r: &Regex, text: &str| from(r, text).map(|c| c[1].to_string());
        let (Some(name), Some(pid), Some(ty)) = (
            re(&NAME, r#"^\s*\d+\) "(.*)" ASN:"#).captures(block.lines().next().unwrap_or("")).map(|c| c[1].to_string()),
            cap(re(&PID, r"\bpid = (\d+)"), "pid = "),
            cap(re(&TYPE, r#"\btype="(\w+)""#), "type=\""),
        ) else { continue };
        let kind = match ty.as_str() { "Foreground" => "app", "UIElement" => "menu", "BackgroundOnly" => "background", _ => continue };
        let q = |k: &str| block.find(&format!("{k}=\"")).and_then(|i| {
            let v = &block[i + k.len() + 2..];
            v.find('"').map(|j| v[..j].to_string())
        }).filter(|v| !v.is_empty());
        let launched_at = from(re(&LAUNCH, r"launch time =\s+(\d{4})/(\d\d)/(\d\d) ([\d:]+)"), "launch time =")
            .and_then(|c| local_ms(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?, &c[4]));
        apps.push(Listed {
            name, pid, kind,
            bundle_id: q("bundleID"), path: q("bundle path"), build: q("Version"),
            arch: cap(re(&ARCH, r"Arch=(\S+)"), "Arch="),
            front: block.contains(" (in front)") && re(&FRONT, r"ASN:\S+ \(in front\)").is_match(block),
            launched_at,
            coalition: from(re(&COAL, r"coalition: \d+\s+\{([\d\s]+)\}"), "coalition: ")
                .map(|c| c[1].split_whitespace().map(String::from).collect()).unwrap_or_default(),
        });
    }
    apps
}

fn system(path: Option<&str>, bundle_id: Option<&str>, kind: &str) -> bool {
    // anything with a Dock icon is the user's to see and quit, Apple's apps included
    if kind == "app" { return false }
    let Some(p) = path else { return true };
    ["/System/", "/usr/", "/Library/Apple/"].iter().any(|x| p.starts_with(x))
        || (p.starts_with("/Library/") && bundle_id.is_some_and(|b| b.starts_with("com.apple.")))
}

/// An XPC service's executable: <name>.xpc/Contents/MacOS/<name>
fn xpc(comm: &str) -> bool { comm.contains(".xpc/Contents/MacOS/") }

/// Processes from inside an app's bundle that no coalition holds, by pid: whose they are, and whether
/// the app started them. An app opened from a terminal has no coalition of its own (a second Chrome's
/// renderers); launchd runs some helpers itself (OrbStack's VM, Tailscale's network extension).
/// With two copies of the app running, only those started by one can be placed.
fn strays(listed: &[Listed], tops: &[usize], t: &crate::table::Table) -> HashMap<i32, (usize, bool)> {
    let held: HashSet<&str> = listed.iter().flat_map(|a| std::iter::once(&a.pid).chain(&a.coalition)).map(String::as_str).collect();
    let apps: Vec<(i32, usize, String)> = tops.iter().filter_map(|&i| {
        Some((listed[i].pid.parse().ok()?, i, listed[i].path.as_ref().filter(|p| p.ends_with(".app"))?.clone() + "/"))
    }).collect();
    t.values().filter(|p| p.comm.contains(".app/")).filter_map(|p| {
        let of: Vec<_> = apps.iter().filter(|a| p.comm.starts_with(&a.2)).collect();
        if of.is_empty() || held.contains(p.pid.to_string().as_str()) { return None; }
        let mut cur = p.ppid;
        for _ in 0..40 {
            if let Some(a) = of.iter().find(|a| a.0 == cur) { return Some((p.pid, (a.1, true))); }
            if cur <= 1 { break; }
            // started by something outside the bundle (Xcode's compiler in a tmux build): that one's work, not the app's
            cur = t.get(&cur).filter(|x| of.iter().any(|a| x.comm.starts_with(&a.2)))?.ppid;
        }
        (of.len() == 1).then(|| (p.pid, (of[0].1, false)))
    }).collect()
}

/// Which of an app's processes are its own, so force quit ends them. Never one launchd runs, whatever
/// its path says: it may be a VM. The app's main process always is
fn owns(app: &Listed, pid: &str, comm: &str, launchd: bool) -> bool {
    pid == app.pid || !launchd && app.path.as_deref().is_some_and(|p| comm.starts_with(p))
}

unsafe extern "C" { fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t; }
/// The process macOS holds responsible for this one (what TCC asks about): the app an XPC service works for
fn responsible(pid: i32) -> i32 { unsafe { responsibility_get_pid_responsible_for_pid(pid) } }

/// XPC services by the process each works for. Asked once per service: it's a system call, and
/// asking again for every app made it the largest part of a scan
fn served(t: &crate::table::Table, responsible: impl Fn(i32) -> i32) -> HashMap<i32, Vec<i32>> {
    let mut out: HashMap<i32, Vec<i32>> = HashMap::new();
    for p in t.values().filter(|p| xpc(&p.comm)) { out.entry(responsible(p.pid)).or_default().push(p.pid); }
    out
}

/// Hunt itself: never quit or killed from its own list
pub(crate) fn me(pid: &str) -> bool {
    let mine = std::process::id() as i32;
    let Ok(pid) = pid.parse::<i32>() else { return false };
    if pid == mine || pid == unsafe { libc::getppid() } { return true; }
    let exe = crate::procs::exe_path(pid);
    exe.is_some_and(|exe| own_helper(Path::new(&exe), std::env::current_exe().ok().as_deref(), responsible(pid) == mine))
}

fn own_helper(exe: &Path, hunt: Option<&Path>, responsible: bool) -> bool {
    if !responsible { return false; }
    if crate::detect::in_own_bundle(exe, hunt) { return true; }
    let Some(name) = exe.file_name().and_then(|n| n.to_str()) else { return false };
    name.starts_with("com.apple.WebKit.") && exe.starts_with("/System") &&
        exe.ends_with(format!("XPCServices/{name}.xpc/Contents/MacOS/{name}"))
}

#[cfg(test)]
#[test]
fn round3_only_protects_application_helpers() {
    let webkit = "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent";
    for bundle in ["Renamed.app", "Hunt.app"] {
        let root = Path::new("/Applications").join(bundle);
        let app = root.join("Contents/MacOS/Hunt");
        let protected = |path: &Path, responsible| own_helper(path, Some(&app), responsible);
        for path in ["/bin/zsh", "/usr/local/bin/node", "/usr/local/bin/claude", "/tmp/com.apple.WebKit.WebContent"] {
            assert!(!protected(Path::new(path), true), "{path}");
        }
        assert!(!protected(&Path::new("/tmp").join(bundle).join("Contents/helper"), true));
        assert!(protected(Path::new(webkit), true));
        assert!(!protected(Path::new(webkit), false));
        assert!(protected(&root.join("Contents/Frameworks/helper"), true));
    }
}

fn bad(msg: impl Into<String>) -> ApiErr { ApiErr::bad(msg) }

/// kill(2): a process that's already gone counts as stopped
pub(super) fn signal(pid: i32, sig: i32) -> ApiResult<()> {
    if unsafe { libc::kill(pid, sig) } == 0 { return Ok(()); }
    signal_error(std::io::Error::last_os_error())
}

fn signal_error(e: std::io::Error) -> ApiResult<()> {
    match e.raw_os_error() {
        Some(libc::ESRCH) => Ok(()),
        Some(libc::EPERM) => Err(bad("macOS won't let Hunt stop that process")),
        _ => Err(bad(e.to_string())),
    }
}

fn signal_selected(pid: i32, started: Option<i64>, sig: i32) -> ApiResult<()> {
    crate::procs::with_selected(pid, started, || signal(pid, sig))
}

#[cfg(test)]
#[test]
fn signal_after_exit_counts_as_stopped() {
    let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    child.wait().unwrap();
    signal(child.id() as i32, libc::SIGTERM).unwrap();
}

fn gone(pid: i32) -> bool { (unsafe { libc::kill(pid, 0) }) != 0 }

fn s(v: &Value, k: &str) -> Option<String> { v[k].as_str().map(String::from) }

impl Apps {
    async fn bundle_info(&self, p: Option<&str>) -> Info {
        let Some(p) = p.filter(|p| p.ends_with(".app")) else { return Info::default() };
        if let Some(i) = self.plist.lock().unwrap().get(p) { return i.clone(); }
        let plist = PathBuf::from(format!("{p}/Contents/Info.plist"));
        let d = tokio::task::spawn_blocking(move || super::uninstall::plist_json(&plist, &["CFBundleShortVersionString", "CFBundleIconFile"]))
            .await.unwrap_or(Value::Null);
        let icon = d["CFBundleIconFile"].as_str().filter(|x| !x.is_empty()).map(|f| {
            format!("{p}/Contents/Resources/{}", if f.ends_with(".icns") { f.to_string() } else { format!("{f}.icns") })
        }).filter(|f| Path::new(f).exists());
        let info = Info {
            version: s(&d, "CFBundleShortVersionString").filter(|v| !v.is_empty()),
            icon,
            electron: Path::new(p).join("Contents/Frameworks/Electron Framework.framework").exists(),
        };
        self.plist.lock().unwrap().insert(p.to_string(), info.clone());
        info
    }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { // real bundles, so the icons are real
            let mut apps = c.demo_data.get("apps")["apps"].as_array().cloned().unwrap_or_default();
            for a in &mut apps { a["hasIcon"] = json!(self.bundle_info(a["path"].as_str()).await.icon.is_some()); }
            *self.last.lock().unwrap() = apps.clone();
            return Ok(json!({ "apps": apps }));
        }
        let r = run("/usr/bin/lsappinfo", &["list"], secs(10)).await;
        let t = c.table();
        let ports = c.ports();
        let home = home().to_string_lossy().into_owned();
        let num = |pid: &str| pid.parse::<i32>().ok();
        let listed: Vec<Listed> = parse(&r.stdout).into_iter().filter(|a| num(&a.pid).is_some_and(|p| t.contains_key(&p))).collect();
        // a helper app inside another app's bundle (Google Chrome Helper) belongs to that app
        let parent = |i: usize| -> Option<usize> {
            let p = listed[i].path.as_deref()?;
            listed.iter().enumerate().find(|(j, b)| *j != i && b.path.as_deref().is_some_and(|bp| p.starts_with(&format!("{bp}/")))).map(|(j, _)| j)
        };
        let parents: Vec<Option<usize>> = (0..listed.len()).map(parent).collect();
        let comm = |pid: &str| num(pid).and_then(|p| t.get(&p)).map(|p| p.comm.as_str()).unwrap_or("");
        // an XPC service lsappinfo also lists as an app ("Raycast Main", "AutoFill (Google Chrome)") is
        // counted under the app it serves, so it isn't a row of its own too
        let serves = |b: &Listed, a: &Listed| a.coalition.contains(&b.pid) || num(&b.pid).map(responsible) == num(&a.pid);
        let claimed: Vec<bool> = listed.iter().enumerate().map(|(i, b)| xpc(comm(&b.pid))
            && listed.iter().enumerate().any(|(j, a)| j != i && parents[j].is_none() && serves(b, a))).collect();
        let mut out = vec![];
        let tops: Vec<usize> = (0..listed.len()).filter(|&i| parents[i].is_none() && !claimed[i]).collect();
        let mut strays = strays(&listed, &tops, &t);
        // an XPC service macOS names an app responsible for is placed by that, below
        let served = served(&t, responsible);
        strays.retain(|p, _| !tops.iter().any(|&i| num(&listed[i].pid).and_then(|a| served.get(&a)).is_some_and(|x| x.contains(p))));
        for &i in &tops {
            let a = &listed[i];
            let info = self.bundle_info(a.path.as_deref()).await;
            // its own processes live inside its bundle; the rest of the coalition it launched (a terminal's shells)
            let helpers = listed.iter().enumerate().filter(|(j, _)| parents[*j] == Some(i)).flat_map(|(_, h)| std::iter::once(&h.pid).chain(&h.coalition));
            let mut pids: Vec<String> = vec![];
            // and services macOS runs outside its coalition while naming it responsible (Ghostty's ThemeWidgetControlViewService)
            let outside: Vec<String> = num(&a.pid).and_then(|p| served.get(&p)).into_iter().flatten().map(|p| p.to_string()).collect();
            let stray: Vec<String> = strays.iter().filter(|(_, s)| s.0 == i).map(|(p, _)| p.to_string()).collect();
            for pid in std::iter::once(&a.pid).chain(&a.coalition).chain(helpers).chain(&outside).chain(&stray) {
                if !pids.contains(pid) && num(pid).is_some_and(|p| t.contains_key(&p)) { pids.push(pid.clone()); }
            }
            let proc = |pid: &str| &t[&num(pid).unwrap()];
            // run by launchd, not by the app: counted like a service, so force quit leaves it (it may be a VM)
            let launchd = |pid: &str| num(pid).and_then(|p| strays.get(&p)).is_some_and(|s| !s.1);
            let own: HashSet<&str> = pids.iter().map(String::as_str)
                .filter(|pid| owns(a, pid, &proc(pid).comm, launchd(pid))).collect();
            // the XPC services macOS runs in its coalition for it alone: a WebKit app's page, GPU and
            // network processes. Its memory, as Activity Monitor's "<app> Web Content" is; never quit with it
            let service: HashSet<&str> = pids.iter().map(String::as_str).filter(|pid| !own.contains(pid) && (launchd(pid) || xpc(&proc(pid).comm))).collect();
            let mut processes: Vec<(bool, bool, f64, Value)> = pids.iter().map(|pid| {
                let p = proc(pid);
                (*pid == a.pid, own.contains(pid.as_str()), p.mem_mb,
                 json!({ "pid": pid, "name": basename(&p.comm), "own": own.contains(pid.as_str()), "service": service.contains(pid.as_str()), "cpu": p.cpu, "memMB": p.mem_mb, "startedAt": p.started_at }))
            }).collect();
            processes.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.cmp(&x.1)).then(y.2.partial_cmp(&x.2).unwrap_or(std::cmp::Ordering::Equal)));
            let sum = |f: fn(&crate::table::Proc) -> f64| round1(own.iter().chain(&service).map(|pid| f(proc(pid))).sum());
            let mut ps: Vec<u64> = ports.iter().filter(|p| p["pid"].as_str().is_some_and(|x| own.contains(x))).filter_map(|p| p["port"].as_u64()).collect();
            ps.sort();
            ps.dedup();
            out.push(json!({
                "name": a.name, "pid": a.pid, "kind": a.kind, "startedAt": proc(&a.pid).started_at, "bundleId": a.bundle_id, "path": a.path, "build": a.build,
                "arch": a.arch, "front": a.front, "launchedAt": a.launched_at,
                "version": info.version.or_else(|| a.build.clone()), "electron": info.electron, "hasIcon": info.icon.is_some(),
                "system": system(a.path.as_deref(), a.bundle_id.as_deref(), a.kind),
                "user": a.path.as_deref().is_some_and(|p| p.starts_with(&home)),
                "cpu": sum(|p| p.cpu), "memMB": sum(|p| p.mem_mb),
                "processes": processes.into_iter().map(|x| x.3).collect::<Vec<_>>(),
                "ports": ps,
            }));
        }
        *self.last.lock().unwrap() = out.clone();
        Ok(json!({ "apps": out }))
    }

    pub fn last(&self) -> Vec<Value> { self.last.lock().unwrap().clone() }

    // the list may be older than what was clicked: rescan once before saying it's gone
    async fn fresh<T>(&self, c: &Ctx, test: impl Fn(&[Value]) -> Option<T>) -> Option<T> {
        if let Some(x) = test(&self.last.lock().unwrap()) { return Some(x); }
        let _ = self.scan(c).await;
        test(&self.last.lock().unwrap())
    }

    /// Only apps from the latest scan
    async fn app(&self, c: &Ctx, pid: &str) -> ApiResult<Value> {
        self.fresh(c, |l| l.iter().find(|a| a["pid"] == json!(pid)).cloned()).await.ok_or_else(|| ApiErr::gone("That app is gone"))
    }

    async fn quit(a: &Value, n: i32, selected: Option<i64>,
                  event: impl AsyncFnOnce(&str) -> crate::util::Out) -> ApiResult<()> {
        if me(&n.to_string()) { return Err(bad("That's Hunt itself")); }
        let started = selected.or(a["startedAt"].as_i64());
        let Some(bundle) = a["bundleId"].as_str() else { return signal_selected(n, started, libc::SIGTERM) };
        if selected.is_some() { crate::procs::check_selected(n, selected)?; }
        let r = event(bundle).await;
        if r.code == 0 { return Ok(()); }
        let name = a["name"].as_str().unwrap_or("");
        // -1743: the user said no to Hunt controlling it; -128: it asked to save and was cancelled
        if r.stderr.contains("-1743") { return Err(ApiErr::new(403, format!("Hunt isn't allowed to control {name}. Allow it in System Settings > Privacy & Security > Automation, or force quit."))); }
        if r.stderr.contains("-128") { return Err(ApiErr::new(409, format!("{name} didn't quit"))); }
        // it got the event and hasn't answered: a SIGTERM now would throw away what it's asking to save
        if r.stderr == "timed out" { return Err(ApiErr::new(409, format!("{name} is still open. It may be asking to save, or macOS may be asking to let Hunt control it."))); }
        signal_selected(n, started, libc::SIGTERM) // no scripting support: the same as `kill`
    }

    async fn open(a: &Value) {
        let args: Vec<&str> = match a["bundleId"].as_str() { Some(b) => vec!["-b", b], None => vec![a["path"].as_str().unwrap_or("")] };
        let _ = run("/usr/bin/open", &args, secs(10)).await;
    }

    pub(super) async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        source_action! { name;
            "quit" | "restart" => self.quit_selected(c, decode(p)?, name == "restart").await,
            "forceQuit" => self.force_quit(c, decode(p)?).await,
            "kill" => self.kill(c, decode(p)?).await,
            "show" | "reveal" => {
                let pid = pid_of(&p["pid"]).map(|n| n.to_string()).unwrap_or_default();
                let a = self.app(c, &pid).await?;
                if name == "show" { Self::open(&a).await; }
                else if let Some(path) = a["path"].as_str() { run("/usr/bin/open", &["-R", path], secs(10)).await; }
                Ok(json!({}))
            }
        }
    }

    async fn quit_selected(&self, c: &Ctx, selection: ProcessSelection, restart: bool) -> ApiResult<Value> {
        let pid = selection.pid()?;
        let a = self.app(c, &pid.to_string()).await?;
        Self::quit(&a, pid, selection.started, async |bundle| {
            run("/usr/bin/osascript", &["-e", "on run argv", "-e", "tell application id (item 1 of argv) to quit", "-e", "end run", bundle], secs(8)).await
        }).await?;
        if restart {
            for _ in 0..40 {
                if gone(pid) { break; }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            if !gone(pid) { return Err(ApiErr::new(409, format!("{} is still running", a["name"].as_str().unwrap_or("")))); }
            Self::open(&a).await;
        }
        Ok(json!({}))
    }

    async fn force_quit(&self, c: &Ctx, selection: ProcessSelection) -> ApiResult<Value> {
        let main = selection.pid()?;
        let a = self.app(c, &main.to_string()).await?;
        let started = selection.started.or(a["startedAt"].as_i64());
        signal_selected(main, started, libc::SIGKILL)?;
        for row in a["processes"].as_array().into_iter().flatten().filter(|row| row["own"] == true) {
            if let Some(pid) = pid_of(&row["pid"]) {
                if pid == main { continue; }
                let identity = row["startedAt"].as_i64();
                if let Err(err) = signal_selected(pid, identity, libc::SIGKILL) {
                    if !matches!(err.status, 404 | 410) { return Err(err); }
                }
            }
        }
        Ok(json!({}))
    }

    async fn kill(&self, c: &Ctx, selection: ProcessSelection) -> ApiResult<Value> {
        let pid = selection.pid()?;
        let key = pid.to_string();
        let started = selection.started.or_else(|| c.table().get(&pid)?.started_at);
        if let Some(stopped) = c.sources.servers.stop_owner(c, pid, started) { return stopped.map(|()| json!({})); }
        if me(&key) { return Err(bad("That's Hunt itself")); }
        let row = self.fresh(c, |apps| apps.iter().flat_map(|a| a["processes"].as_array().into_iter().flatten())
            .find(|row| row["pid"] == key).cloned()).await.ok_or_else(|| ApiErr::gone("That process is gone"))?;
        let sig = if selection.force.unwrap_or(false) { libc::SIGKILL } else { libc::SIGTERM };
        signal_selected(pid, selection.started.or(row["startedAt"].as_i64()), sig)?;
        Ok(json!({}))
    }

    /// PNG of an app's icon, for <img>: converted once with sips and kept in tmp
    pub async fn icon(&self, _c: &Ctx, pid: &str) -> Option<PathBuf> {
        let path = self.last.lock().unwrap().iter().find(|a| a["pid"] == json!(pid)).and_then(|a| s(a, "path"))?;
        let src = self.plist.lock().unwrap().get(&path).and_then(|i| i.icon.clone())?;
        png_icon(&src).await
    }
}

/// An app's .icns as a 64px PNG, made once and kept in the temp folder
pub async fn png_icon(src: &str) -> Option<PathBuf> {
    use sha2::Digest;
    let hash: String = sha2::Sha256::digest(src.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join("hunt-icons");
    let out = dir.join(format!("{hash}.png"));
    if !out.exists() {
        std::fs::create_dir_all(&dir).ok()?;
        let o = out.to_string_lossy().into_owned();
        if run("/usr/bin/sips", &["-s", "format", "png", "-Z", "64", src, "--out", &o], secs(10)).await.code != 0 { return None; }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_app_still_asking_to_save_is_left_running() {
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let started = crate::procs::start_time(pid).map(|s| s as i64 * 1000);
        let app = json!({ "bundleId": "test.editor", "name": "Editor", "startedAt": started });
        // stands in for osascript waiting on the app
        let event = async |_: &str| run("/bin/sleep", &["5"], std::time::Duration::from_millis(100)).await;
        let quit = Apps::quit(&app, pid, started, event).await;
        std::thread::sleep(std::time::Duration::from_millis(200));
        let running = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        assert!(running, "signalled");
        assert_eq!(quit.unwrap_err().status, 409);
    }

    #[tokio::test]
    async fn stale_app_selection_leaves_the_process_running() {
        let dir = tempfile::tempdir().unwrap();
        let c = crate::state::test_ctx(dir.path());
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id().to_string();
        let started = crate::procs::start_time(child.id() as i32).map(|s| s as i64 * 1000);
        *c.sources.apps.last.lock().unwrap() = vec![json!({"pid":pid,"startedAt":started,
            "processes":[{"pid":pid,"own":true,"startedAt":started}]})];
        for action in ["kill", "forceQuit", "quit", "restart"] {
            let error = c.sources.action(&c, "apps", action, &json!({"pid":pid, "started":-1})).await.unwrap_err();
            assert_eq!(error.status, 404, "{action}");
            assert!(child.try_wait().unwrap().is_none(), "{action}");
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn xpc_services_count_as_the_apps_but_what_it_started_doesnt() {
        assert!(xpc("/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.WebContent.xpc/Contents/MacOS/com.apple.WebKit.WebContent"));
        assert!(!xpc("/usr/bin/nettop"));
        assert!(!xpc("/bin/zsh"));
        assert!(responsible(std::process::id() as i32) > 0); // the terminal running the tests, here
    }
    #[test]
    fn helpers_no_coalition_holds_still_belong_to_their_app() {
        let app = |pid: &str, name: &str, coalition: &[&str]| Listed { pid: pid.into(), name: name.into(), kind: "app", path: Some(format!("/Applications/{name}.app")), coalition: coalition.iter().map(|x| x.to_string()).collect(), ..Default::default() };
        let listed = [app("10", "Chrome", &["11"]), app("20", "Chrome", &[]), app("30", "OrbStack", &[])];
        let t: crate::table::Table = [(10, 1, "Chrome.app/Contents/MacOS/Chrome"), (11, 10, "Chrome.app/Contents/Helpers/render"), (20, 1, "Chrome.app/Contents/MacOS/Chrome"),
            (21, 20, "Chrome.app/Contents/Helpers/render"), (22, 21, "Chrome.app/Contents/Helpers/gpu"), (23, 1, "Chrome.app/Contents/Helpers/crashpad"),
            (30, 1, "OrbStack.app/Contents/MacOS/OrbStack"), (31, 1, "OrbStack.app/Contents/Helpers/vm"), (32, 1, "OrbStack.app.old/vm"), (33, 30, "../bin/zsh"),
            (40, 1, "../usr/bin/tmux"), (41, 40, "OrbStack.app/Contents/MacOS/bin/docker"), (42, 41, "OrbStack.app/Contents/MacOS/bin/docker-compose"), (43, 31, "OrbStack.app/Contents/Helpers/vm")]
            .into_iter().map(|(pid, ppid, c)| (pid, crate::table::Proc { pid, ppid, comm: format!("/Applications/{c}"), ..Default::default() })).collect();
        assert_eq!(strays(&listed, &[0, 1, 2], &t), HashMap::from([(21, (1, true)), (22, (1, true)), (31, (2, false)), (43, (2, false))]),
            "the second Chrome's own, OrbStack's by launchd; whose crash handler 23 is can't be told, and 41 is a shell's");
        let vm = "/Applications/OrbStack.app/Contents/Helpers/vm";
        assert!(!owns(&listed[2], "31", vm, true), "force quit must never reach a VM launchd runs");
        assert!(owns(&listed[2], "31", vm, false) && owns(&listed[2], "30", "", true) && !owns(&listed[2], "33", "/bin/zsh", false));
    }

    #[test]
    fn parses_lsappinfo() {
        let sample = " 4) \"Google Chrome\" ASN:0x0-0x10010: (in front) \n    bundleID=\"com.google.Chrome\"\n    bundle path=\"/Applications/Google Chrome.app\"\n    executable path=\"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome\"\n    pid = 703 token=[sess=1 pid=9] type=\"Foreground\" flavor=3 Version=\"8037.93\" fileType=\"APPL\" Arch=ARM64 \n    coalition: 766  { 1059 1476 }\n    launch time =  2026/10/02 03:57:09 ( 48 days ago )\n 5) \"universalaccessd\" ASN:0x0-0xb00b: \n    bundleID=[ NULL ] \n    pid = 668 token=[x] type=\"BackgroundOnly\" flavor=3 Version=[ NULL ]  Arch=ARM64 \n 6) \"Weird\" ASN:0x0-0x1: \n    pid = 9 type=\"Unknown\"";
        let v = parse(sample);
        assert_eq!(v.len(), 2);
        let (c, u) = (&v[0], &v[1]);
        assert_eq!((c.name.as_str(), c.pid.as_str(), c.kind, c.bundle_id.as_deref(), c.front, c.arch.as_deref(), c.coalition.clone()),
            ("Google Chrome", "703", "app", Some("com.google.Chrome"), true, Some("ARM64"), vec!["1059".to_string(), "1476".to_string()]));
        assert_eq!(c.build.as_deref(), Some("8037.93"));
        assert_eq!(c.launched_at, local_ms(2026, 10, 2, "03:57:09"));
        assert!(c.launched_at.unwrap() > 1_790_000_000_000);
        assert_eq!((u.kind, u.bundle_id.clone(), u.front, u.coalition.len()), ("background", None, false, 0));
    }
    #[test]
    fn system_apps() {
        assert!(!system(None, None, "app"));
        assert!(system(None, None, "background"));
        assert!(!system(Some("/System/Applications/Notes.app"), Some("com.apple.Notes"), "app"));
        let home = Some("/System/Applications/Home.app");
        assert!(!system(home, Some("com.apple.Home"), "app"));
        assert!(system(home, Some("com.apple.Home"), "menu"));
        assert!(system(home, Some("com.apple.Home"), "background"));
        assert!(!system(Some("/System/Applications/Utilities/Terminal.app"), None, "app"));
        assert!(!system(Some("/System/Volumes/Preboot/Cryptexes/App/System/Applications/Safari.app"), Some("com.apple.Safari"), "app"));
        assert!(system(Some("/System/Volumes/Preboot/Cryptexes/App/usr/libexec/AuthenticationServicesAgent"), None, "background"));
        assert!(system(Some("/System/Library/CoreServices/SystemUIServer.app"), None, "menu"));
        assert!(!system(Some("/System/Library/CoreServices/Finder.app"), None, "app"));
        assert!(system(Some("/Library/Foo.app"), Some("com.apple.x"), "menu"));
        assert!(!system(Some("/Library/Foo.app"), Some("com.acme.x"), "app"));
        assert!(!system(Some("/Applications/Zed.app"), None, "app"));
    }
    #[test]
    fn each_xpc_service_is_asked_once_who_it_works_for() {
        let proc = |pid: i32, comm: &str| (pid, crate::table::Proc { pid, comm: comm.into(), ..Default::default() });
        let t = crate::table::Table::from([proc(1, "/sbin/launchd"), proc(10, "/Applications/A.app/Contents/MacOS/A"),
            proc(11, "/x/W.xpc/Contents/MacOS/W"), proc(12, "/x/G.xpc/Contents/MacOS/G"), proc(13, "/x/N.xpc/Contents/MacOS/N")]);
        let asked = std::cell::RefCell::new(vec![]);
        let mut out = served(&t, |p| { asked.borrow_mut().push(p); if p == 13 { 20 } else { 10 } });
        out.values_mut().for_each(|v| v.sort());
        assert_eq!(out, HashMap::from([(10, vec![11, 12]), (20, vec![13])]));
        let mut asked = asked.into_inner(); asked.sort();
        assert_eq!(asked, [11, 12, 13]);
    }
    #[test]
    fn live_list_parses() {
        let out = std::process::Command::new("/usr/bin/lsappinfo").arg("list").output().unwrap();
        let v = parse(&String::from_utf8_lossy(&out.stdout));
        assert!(v.iter().any(|a| a.kind == "app"), "no windowed apps parsed");
        assert!(v.iter().all(|a| a.pid.parse::<i32>().is_ok()));
    }
}

#[cfg(test)]
#[tokio::test]
async fn force_quit_continues_past_gone_and_unidentifiable_helpers() {
    use std::process::Command;
    use std::os::unix::process::ExitStatusExt;
    let dir = tempfile::tempdir().unwrap();
    let c = crate::state::test_ctx(dir.path());
    let mut main = Command::new("/bin/sleep").arg("5").spawn().unwrap();
    let mut helper = Command::new("/bin/sleep").arg("5").spawn().unwrap();
    let mut exited = Command::new("/usr/bin/true").spawn().unwrap();
    exited.wait().unwrap();
    let row = |pid: u32, started: Option<i64>| json!({"pid":pid.to_string(), "startedAt":started, "own":true});
    let started = |pid: u32| crate::procs::start_time(pid as i32).map(|t| t as i64 * 1000);
    let app = json!({"pid":main.id().to_string(), "startedAt":started(main.id()), "processes":[
        row(main.id(), started(main.id())), row(exited.id(), Some(1000)),
        row(exited.id(), None), row(helper.id(), started(helper.id()))
    ]});
    c.sources.apps.last.lock().unwrap().push(app);
    c.sources.apps.force_quit(&c, decode(&json!({"pid":main.id()})).unwrap()).await.unwrap();
    assert_eq!(main.wait().unwrap().signal(), Some(libc::SIGKILL));
    assert_eq!(helper.wait().unwrap().signal(), Some(libc::SIGKILL));
}

#[cfg(test)]
#[tokio::test]
async fn uninstall_can_quit_a_listed_bundle_without_start_time() {
    let dir = tempfile::tempdir().unwrap();
    let c = crate::state::test_ctx(dir.path());
    c.sources.apps.last.lock().unwrap().push(json!({"pid":"999999", "bundleId":"dev.fixture"}));
    let app = c.sources.apps.app(&c, "999999").await.unwrap();
    Apps::quit(&app, 999999, None, async |bundle| {
        assert_eq!(bundle, "dev.fixture");
        crate::util::Out::default()
    }).await.unwrap();
    let err = Apps::quit(&app, 999999, None, async |_| {
        crate::util::Out { code: 1, ..Default::default() }
    }).await.unwrap_err();
    assert_eq!(err.status, 410);
}

#[cfg(test)]
#[test]
fn permission_denied_has_the_app_signal_message() {
    let err = signal_error(std::io::Error::from_raw_os_error(libc::EPERM)).unwrap_err();
    assert_eq!(err.status, 400);
    assert_eq!(err.msg, "macOS won't let Hunt stop that process");
}
