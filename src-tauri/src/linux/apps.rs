//! Running desktop apps on Linux: what has a .desktop file and runs now, each with its processes.
//!
//! No tool lists them on every desktop, so a process is matched to its .desktop file by, in this order:
//!   1. what GLib leaves in the environment of what a menu starts (GIO_LAUNCHED_DESKTOP_FILE, with the pid it is for)
//!   2. FLATPAK_ID, set inside a Flatpak
//!   3. the program its Exec line starts, or the script an interpreter runs
//!   4. its systemd unit: GNOME, KDE and snapd start each app in one named after it
//!
//! What an app started and doesn't run in a terminal is counted as its own: a browser's tabs, an editor's
//! language servers. A shell in a terminal window, and all under it, is not.
use super::action_body::{decode, ProcessSelection};
use crate::state::Ctx;
use crate::table::Table;
use crate::util::{basename, dirname, home, pid_of, round1, run, secs, ApiErr, ApiResult};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Hunt itself and what it started (the web view's processes): never killed from its own list
pub(crate) fn me(pid: &str) -> bool {
    let mine = std::process::id() as i32;
    let mut cur = pid.parse::<i32>().ok();
    for _ in 0..20 {
        match cur { Some(p) if p == mine => return true, Some(p) if p > 1 => cur = crate::procs::read(p).map(|x| x.ppid), _ => return false }
    }
    false
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Desktop {
    id: String,
    file: String,
    name: String,
    icon: String,
    /// the program its Exec line starts, and what must be in the command line for it to be this one
    program: Option<PathBuf>,
    args: Vec<String>,
    /// in the menu; the rest start with the session or are helpers
    shown: bool,
}

/// What's read once per app
#[derive(Debug, Clone, Default)]
struct Info { version: Option<String>, icon: Option<PathBuf> }

type Dirs = Vec<(PathBuf, Option<SystemTime>)>;

#[derive(Default)]
pub struct Apps {
    last: Mutex<Vec<Value>>,
    desktops: Mutex<(Dirs, Arc<Vec<Desktop>>)>,
    info: Mutex<HashMap<String, Info>>,
}

// ── .desktop files ───────────────────────────────────────────────────
/// Its Exec line as arguments: quotes undone, the menu's %u and %f left out
fn split_exec(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (vec![], String::new(), false, false);
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => { quoted = !quoted; any = true; }
            '\\' if quoted => cur.extend(it.next()),
            '%' => if it.next() == Some('%') { cur.push('%') },
            ' ' | '\t' if !quoted => { if any || !cur.is_empty() { out.push(std::mem::take(&mut cur)); any = false; } }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() { out.push(cur); }
    out
}

/// Programs that start another one: which app it is, their name doesn't say
fn launcher(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "dash" | "zsh" | "fish" | "env" | "flatpak" | "bwrap" | "xdg-dbus-proxy" | "snap" | "gio" | "gtk-launch" | "xdg-open" | "dbus-launch" | "dbus-send" | "dbus-run-session"
        | "systemctl" | "systemd-run" | "pkexec" | "sudo" | "busybox" | "gjs" | "gjs-console" | "wine" | "wine64" | "mono" | "electron" | "gdbus" | "busctl" | "nohup" | "setsid")
        || crate::settings::identify_runtime(name) != "other"
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&crate::util::search_path()).map(|d| d.join(name)).find(|p| p.is_file())
}

fn parse_desktop(text: &str, id: &str, file: &Path, langs: &[String]) -> Option<Desktop> {
    let keys: HashMap<&str, &str> = text.lines().skip_while(|l| l.trim() != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
    let yes = |k: &str| keys.get(k) == Some(&"true");
    // one that runs in a terminal is the terminal's, like any other command there
    if keys.get("Type") != Some(&"Application") || yes("Hidden") || yes("Terminal") { return None; }
    let name = langs.iter().find_map(|l| keys.get(format!("Name[{l}]").as_str())).or(keys.get("Name"))?;
    let mut exec = split_exec(keys.get("Exec").unwrap_or(&"")).into_iter().peekable();
    if exec.peek().is_some_and(|p| basename(p) == "env") { exec.next(); }
    while exec.peek().is_some_and(|a| a.contains('=') && !a.starts_with('/')) { exec.next(); }
    let program = exec.next().and_then(|p| if p.starts_with('/') { Some(PathBuf::from(p)) } else { on_path(&p) });
    Some(Desktop { id: id.into(), file: file.to_string_lossy().into_owned(), name: name.to_string(), icon: keys.get("Icon").unwrap_or(&"").to_string(), program, args: exec.collect(), shown: !yes("NoDisplay") })
}

fn data_dirs() -> Vec<PathBuf> {
    let var = |k: &str, or: String| std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or(or);
    let home = home();
    let mut out = vec![PathBuf::from(var("XDG_DATA_HOME", home.join(".local/share").to_string_lossy().into_owned()))];
    out.extend(std::env::split_paths(&var("XDG_DATA_DIRS", "/usr/local/share:/usr/share".into())));
    out.extend([home.join(".local/share/flatpak/exports/share"), "/var/lib/flatpak/exports/share".into(), "/usr/share".into()]);
    let mut seen = HashSet::new();
    out.retain(|d| d.is_absolute() && seen.insert(d.clone()));
    out
}

/// Every folder that holds .desktop files, the first one to name an app winning. Then what starts with the session
fn folders() -> Vec<(PathBuf, bool)> {
    let mut out: Vec<(PathBuf, bool)> = data_dirs().into_iter().map(|d| (d.join("applications"), true)).collect();
    out.push(("/var/lib/snapd/desktop/applications".into(), true));
    out.extend([home().join(".config/autostart"), "/etc/xdg/autostart".into()].map(|d| (d, false)));
    out
}

fn read_desktops(folders: &[(PathBuf, bool)], langs: &[String]) -> Vec<Desktop> {
    // folders inside are part of the name: applications/kde/x.desktop is kde-x
    fn files(dir: &Path, prefix: &str, deep: u8, out: &mut Vec<(String, PathBuf)>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if let Some(id) = n.strip_suffix(".desktop") { out.push((format!("{prefix}{id}"), p)); }
            else if deep > 0 && e.file_type().is_ok_and(|t| t.is_dir()) { files(&p, &format!("{prefix}{n}-"), deep - 1, out); }
        }
    }
    let mut seen = HashSet::new();
    let mut out = vec![];
    for (dir, menu) in folders {
        let mut found = vec![];
        files(dir, "", 4, &mut found);
        found.sort();
        for (id, p) in found {
            // hidden here means hidden, whatever a later folder says; what starts with the session may also be in the menu
            if seen.contains(&id) { continue; }
            let Some(d) = std::fs::read(&p).ok().map(|b| parse_desktop(&String::from_utf8_lossy(&b), &id, &p, langs)) else { continue };
            if *menu || d.is_some() { seen.insert(id); }
            if let Some(mut d) = d { d.shown &= menu; out.push(d); }
        }
    }
    out
}

/// "de_AT.UTF-8" reads Name[de_AT], then Name[de]
fn langs() -> Vec<String> {
    let l = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default();
    let l = l.split(['.', '@']).next().unwrap_or("").to_string();
    let short = l.split('_').next().unwrap_or("").to_string();
    [l, short].into_iter().filter(|x| !x.is_empty()).collect()
}

// ── which app a process is ───────────────────────────────────────────
struct Known<'a> { list: &'a [Desktop], ids: HashMap<&'a str, usize>, files: HashMap<&'a str, usize>, programs: HashMap<PathBuf, Vec<usize>> }

impl<'a> Known<'a> {
    fn new(list: &'a [Desktop]) -> Self {
        let mut programs: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        for (i, d) in list.iter().enumerate() {
            let Some(p) = &d.program else { continue };
            let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            for p in HashSet::from([p.clone(), real]) {
                if !launcher(basename(&p.to_string_lossy())) { programs.entry(p).or_default().push(i); }
            }
        }
        Known { list, ids: list.iter().enumerate().map(|(i, d)| (d.id.as_str(), i)).collect(), files: list.iter().enumerate().map(|(i, d)| (d.file.as_str(), i)).collect(), programs }
    }

    /// By the program that runs. Several can share one (a browser and its web apps): the one whose own
    /// arguments are all there, the most of them first, then one in the menu
    fn program(&self, exe: Option<&str>, argv: &[String]) -> Option<usize> {
        let script = exe.or(argv.first().map(String::as_str)).is_some_and(|e| launcher(basename(e)))
            .then(|| argv.iter().skip(1).find(|a| !a.starts_with('-'))).flatten();
        [exe, argv.first().map(String::as_str), script.map(String::as_str)].into_iter().flatten().filter(|p| p.starts_with('/'))
            .find_map(|p| self.programs.get(Path::new(p)))?.iter().copied()
            .filter(|&i| self.list[i].args.iter().all(|a| argv.contains(a)))
            .max_by_key(|&i| (self.list[i].args.len(), self.list[i].shown, std::cmp::Reverse(i)))
            // started another way than its menu entry does: still the program's plainest entry
            .or_else(|| self.programs.get(Path::new(exe?))?.iter().copied().min_by_key(|&i| (!self.list[i].shown, self.list[i].args.len(), i)))
    }

    /// By a part of its cgroup: app-gnome-org.gnome.TextEditor-1234.scope, app-org.kde.kate@1f2e.service,
    /// dbus-:1.2-org.gnome.Nautilus@0.service, app-flatpak-org.x.Y-99.scope, snap.firefox.firefox-<uuid>.scope
    fn unit(&self, part: &str) -> Option<usize> {
        if let Some(s) = part.strip_prefix("snap.") {
            let (snap, rest) = s.split_once('.')?;
            let app = rest.trim_end_matches(".scope").trim_end_matches(".service").split('.').next()?;
            let app = app.len().checked_sub(37).filter(|&n| app.is_char_boundary(n) && app[n..].starts_with('-') && app[n + 1..].matches('-').count() == 4).map_or(app, |n| &app[..n]);
            return self.ids.get(format!("{snap}_{app}").as_str()).copied();
        }
        let s = part.strip_prefix("app-").or_else(|| part.strip_prefix("dbus-"))?;
        let s = unescape(s.rsplit_once('.')?.0);
        let s = s.split('@').next()?;
        let s = s.rsplit_once('-').filter(|(_, n)| n.bytes().all(|b| b.is_ascii_digit())).map_or(s, |x| x.0);
        std::iter::once(s).chain(s.match_indices('-').map(|(i, _)| &s[i + 1..])).find_map(|x| self.ids.get(x).copied())
    }
}

/// systemd writes "-" as \x2d inside a name
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("\\x") {
        let c = rest.get(i + 2..i + 4).and_then(|h| u8::from_str_radix(h, 16).ok()).filter(u8::is_ascii);
        out.push_str(&rest[..i]);
        match c { Some(c) => { out.push(c as char); rest = &rest[i + 4..]; } None => { out.push_str("\\x"); rest = &rest[i + 2..]; } }
    }
    out + rest
}

/// What one of your processes says about itself
#[derive(Debug, Clone, Default)]
struct Seen { ppid: i32, started: i64, name: String, tty: i32, exe: Option<String>, argv: Vec<String>, cgroup: String, launched: Option<String>, flatpak: Option<String> }

fn look(p: &crate::table::Proc) -> Seen {
    let env = std::fs::read(format!("/proc/{}/environ", p.pid)).unwrap_or_default();
    let get = |k: &str| env.split(|&c| c == 0).find_map(|f| std::str::from_utf8(f).ok()?.strip_prefix(k)?.strip_prefix('=')).filter(|v| !v.is_empty()).map(String::from);
    Seen {
        ppid: p.ppid, started: p.started_at.unwrap_or(0), name: p.name.clone(), tty: crate::procs::tty(p.pid), exe: crate::procs::exe_path(p.pid),
        argv: crate::procs::argv(p.pid).unwrap_or_default(),
        cgroup: std::fs::read_to_string(format!("/proc/{}/cgroup", p.pid)).unwrap_or_default().lines().find_map(|l| l.strip_prefix("0::").or_else(|| l.split_once(":name=systemd:").map(|x| x.1))).unwrap_or("").to_string(),
        // children inherit both: only the process with that pid is what was launched
        launched: get("GIO_LAUNCHED_DESKTOP_FILE").filter(|_| get("GIO_LAUNCHED_DESKTOP_FILE_PID") == Some(p.pid.to_string())),
        flatpak: get("FLATPAK_ID"),
    }
}

#[derive(Debug, PartialEq)]
struct Group { app: usize, main: i32, /** its processes, and whether each is its own */ pids: Vec<(i32, bool)> }

fn group(known: &Known, seen: &BTreeMap<i32, Seen>) -> Vec<Group> {
    // a unit of the app's own holds nothing else, so what lost its parent there is still the app's
    fn own_unit(s: &Seen) -> Option<&str> { let l = s.cgroup.rsplit('/').next()?; ["app-", "snap.", "dbus-"].iter().any(|x| l.starts_with(x)).then_some(s.cgroup.as_str()) }
    let mut is: HashMap<i32, usize> = seen.iter().filter_map(|(&pid, s)| {
        s.launched.as_deref().and_then(|f| known.files.get(f).or_else(|| known.ids.get(basename(f).trim_end_matches(".desktop"))).copied())
            .or_else(|| known.ids.get(s.flatpak.as_deref()?).copied())
            .or_else(|| known.program(s.exe.as_deref(), &s.argv))
            .map(|i| (pid, i))
    }).collect();
    // the unit speaks for a process only when nothing above it in there is known: an app opened from a
    // terminal's shell, and all it starts, stay in the terminal's unit
    let by_unit: Vec<(i32, usize)> = seen.iter().filter_map(|(&pid, s)| {
        let i = s.cgroup.rsplit('/').find_map(|part| known.unit(part))?;
        let mut cur = pid;
        for _ in 0..64 {
            let Some(x) = seen.get(&cur).filter(|x| x.cgroup == s.cgroup) else { break };
            if is.contains_key(&cur) { return None; }
            cur = x.ppid;
        }
        Some((pid, i))
    }).collect();
    is.extend(by_unit);
    // the furthest process up that is the same app, with no other app between
    let top = |pid: i32| {
        let (mut top, mut cur) = (pid, seen[&pid].ppid);
        for _ in 0..64 {
            let Some(s) = seen.get(&cur) else { break };
            match is.get(&cur) { Some(i) if *i == is[&pid] => top = cur, Some(_) => break, None => {} }
            cur = s.ppid;
        }
        top
    };
    // one unit is one copy of the app, whatever lost its parent in it
    let mut units: HashMap<(usize, &str), i32> = HashMap::new();
    let mut tops: HashMap<i32, i32> = HashMap::new();
    let mut sorted: Vec<i32> = is.keys().copied().collect();
    sorted.sort_by_key(|p| (seen[p].started, *p));
    for pid in sorted {
        let t = top(pid);
        // but not a terminal's, where any app may have been opened
        let mine = |u: &&str| known.unit(basename(u)) == Some(is[&pid]);
        let t = match own_unit(&seen[&t]).filter(mine) { Some(u) => *units.entry((is[&pid], u)).or_insert(t), None => t };
        tops.insert(pid, t);
    }
    let mut members: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for (&pid, s) in seen {
        let mut cur = pid;
        let mut of = None;
        for _ in 0..64 {
            if let Some(t) = tops.get(&cur) { of = Some(*t); break; }
            match seen.get(&cur) { Some(s) => cur = s.ppid, None => break }
        }
        let of = of.or_else(|| { let u = own_unit(s)?; units.iter().find(|((_, x), _)| *x == u).map(|(_, t)| *t) });
        if let Some(t) = of { members.entry(t).or_default().push(pid); }
    }
    members.into_iter().map(|(t, pids)| {
        // a sandbox's or a wrapper's own processes come first and are not what to ask to quit
        let main = pids.iter().copied().filter(|p| !launcher(&seen[p].name) || is.get(p).is_some_and(|&i| known.program(seen[p].exe.as_deref(), &seen[p].argv) == Some(i)))
            .min_by_key(|p| (seen[p].started, *p)).unwrap_or(t);
        let tty = seen[&main].tty;
        let own = |pid: i32| {
            let mut cur = pid;
            for _ in 0..64 {
                if cur == main { return true; }
                let Some(s) = seen.get(&cur).filter(|_| pids.contains(&cur)) else { return true };
                if s.tty != 0 && s.tty != tty { return false; }
                cur = s.ppid;
            }
            true
        };
        Group { app: is[&t], main, pids: pids.iter().map(|&p| (p, own(p))).collect() }
    }).collect()
}

// ── icons and versions ───────────────────────────────────────────────
/// The picture its Icon line names, as a PNG or SVG the page can show. The size nearest 64 px that isn't smaller
fn find_icon(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let ok = |p: PathBuf| p.is_file().then_some(p);
    if name.starts_with('/') { return ok(name.into()).filter(|p| p.extension().is_some_and(|e| e == "png" || e == "svg")); }
    if name.is_empty() || name.contains('/') { return None; }
    let name = name.trim_end_matches(".png").trim_end_matches(".svg");
    let mut themes = vec![];
    for d in dirs {
        let icons = d.join("icons");
        themes.push(icons.join("hicolor"));
        let mut more: Vec<PathBuf> = std::fs::read_dir(&icons).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !p.ends_with("hicolor")).collect();
        more.sort();
        themes.extend(more);
    }
    // the app's own first (hicolor), then a theme that draws it
    themes.sort_by_key(|t| !t.ends_with("hicolor"));
    for t in &themes {
        for size in ["64x64", "96x96", "128x128", "256x256", "scalable", "512x512", "48x48", "64", "48", "32x32"] {
            for sub in [format!("{size}/apps"), format!("apps/{size}")] {
                for ext in ["png", "svg"] { if let Some(p) = ok(t.join(&sub).join(format!("{name}.{ext}"))) { return Some(p); } }
            }
        }
    }
    dirs.iter().flat_map(|d| ["png", "svg"].map(|e| d.join("pixmaps").join(format!("{name}.{e}")))).find_map(ok)
}

/// What a package calls 1:128.0+build2-0ubuntu1 is version 128.0+build2
fn upstream(v: &str) -> Option<String> {
    let v = v.trim();
    let v = v.split_once(':').filter(|(e, _)| e.bytes().all(|b| b.is_ascii_digit())).map_or(v, |x| x.1);
    Some(v.rsplit_once('-').map_or(v, |x| x.0).to_string()).filter(|v| !v.is_empty())
}

/// From what installed it; unknown for a program copied here by hand
async fn version(d: &Desktop) -> Option<String> {
    if let Some(snap) = d.file.strip_prefix("/var/lib/snapd/").and(d.id.split_once('_')).map(|x| x.0) {
        return std::fs::read_to_string(format!("/snap/{snap}/current/meta/snap.yaml")).ok()?.lines().find_map(|l| l.strip_prefix("version:")).map(|v| v.trim().trim_matches(['\'', '"']).to_string());
    }
    if d.file.contains("/flatpak/exports/") {
        let o = run("flatpak", &["list", "--app", "--columns=application,version"], secs(5)).await;
        return o.stdout.lines().filter_map(|l| l.split_once('\t')).find(|(id, _)| *id == d.id).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty());
    }
    if !d.file.starts_with("/usr/") { return None; }
    if on_path("dpkg-query").is_some() {
        let o = run("dpkg-query", &["-S", "--", &d.file], secs(5)).await;
        let package = o.stdout.lines().find(|l| !l.starts_with("diversion "))?.rsplit_once(": ")?.0.split(", ").next()?.to_string();
        return upstream(&run("dpkg-query", &["-W", "-f", "${Version}", "--", &package], secs(5)).await.stdout);
    }
    let o = run("rpm", &["-qf", "--qf", "%{VERSION}\n", "--", &d.file], secs(5)).await;
    (o.code == 0).then(|| o.stdout.lines().next().map(String::from)).flatten()
}

/// An app keeps the output of what opened it, so that goes nowhere: a pipe would stay open as long as the app
fn start(opener: &str, args: &[&str]) -> std::io::Result<std::process::Child> {
    use std::process::{Command, Stdio};
    Command::new(opener).args(args).current_dir(home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Left to run on its own: some desktops' xdg-open stays until what it opened is closed
pub(crate) fn open(path: &str) -> ApiResult<Value> {
    let mut o = start("xdg-open", &[path])
        .map_err(|e| ApiErr::new(500, format!("Couldn't open it with xdg-open: {e}")))?;
    std::thread::spawn(move || o.wait());
    Ok(json!({}))
}

impl Apps {
    /// Read again when a folder of them changed
    fn desktops(&self) -> Arc<Vec<Desktop>> {
        let folders = folders();
        let now: Dirs = folders.iter().map(|(d, _)| (d.clone(), std::fs::metadata(d).and_then(|m| m.modified()).ok())).collect();
        let mut held = self.desktops.lock().unwrap();
        if held.0 != now {
            *held = (now, Arc::new(read_desktops(&folders, &langs())));
            self.info.lock().unwrap().clear();
        }
        held.1.clone()
    }

    async fn info(&self, d: &Desktop) -> Info {
        if let Some(i) = self.info.lock().unwrap().get(&d.file) { return i.clone(); }
        let i = Info { version: version(d).await, icon: find_icon(&d.icon, &data_dirs()) };
        self.info.lock().unwrap().insert(d.file.clone(), i.clone());
        i
    }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo {
            let mut apps = c.demo_data.get("apps")["apps"].as_array().cloned().unwrap_or_default();
            for a in &mut apps {
                if a["kind"] == "menu" { a["kind"] = json!("background"); }
                for k in ["path", "bundleId", "arch"] { a[k] = Value::Null; }
            }
            *self.last.lock().unwrap() = apps.clone();
            return Ok(json!({ "apps": apps }));
        }
        let (t, ports): (Arc<Table>, _) = (c.table(), c.ports());
        let desktops = self.desktops();
        let mine = unsafe { libc::getuid() };
        let groups = { let (d, t) = (desktops.clone(), t.clone()); tokio::task::spawn_blocking(move || {
            let seen = t.values().filter(|p| p.uid == mine).map(|p| (p.pid, look(p))).collect();
            group(&Known::new(&d), &seen)
        }).await.map_err(|e| ApiErr::new(500, e.to_string()))? };
        let home = home().to_string_lossy().into_owned();
        let mut out = vec![];
        for g in groups {
            let d = &desktops[g.app];
            let Some(main) = t.get(&g.main) else { continue };
            let info = self.info(d).await;
            let mut processes: Vec<_> = g.pids.iter().filter_map(|(pid, own)| Some((t.get(pid)?, *own))).collect();
            processes.sort_by(|x, y| (y.0.pid == g.main).cmp(&(x.0.pid == g.main)).then(y.1.cmp(&x.1)).then(y.0.mem_mb.total_cmp(&x.0.mem_mb)));
            let sum = |f: fn(&crate::table::Proc) -> f64| round1(processes.iter().filter(|p| p.1).map(|p| f(p.0)).sum());
            let own: HashSet<String> = processes.iter().filter(|p| p.1).map(|p| p.0.pid.to_string()).collect();
            let mut ps: Vec<u64> = ports.iter().filter(|p| p["pid"].as_str().is_some_and(|x| own.contains(x))).filter_map(|p| p["port"].as_u64()).collect();
            ps.sort();
            ps.dedup();
            // what is on the disk under that name: a sandbox's own paths mean nothing out here
            let sandboxed = d.file.contains("/flatpak/exports/") || d.file.starts_with("/var/lib/snapd/");
            let path = if sandboxed { d.file.clone() } else { crate::procs::exe_path(g.main).unwrap_or_else(|| d.file.clone()) };
            let beside = |f: &str| Path::new(&format!("/proc/{}/root{}", g.main, dirname(&crate::procs::exe_path(g.main).unwrap_or_default()))).join(f).exists();
            out.push(json!({
                "name": d.name, "pid": g.main.to_string(), "kind": if d.shown { "app" } else { "background" }, "startedAt": main.started_at, "launchedAt": main.started_at,
                "bundleId": d.id, "path": path, "version": info.version, "hasIcon": info.icon.is_some(), "file": d.file,
                "electron": beside("chrome_100_percent.pak") && (beside("resources/app.asar") || beside("resources/app")),
                "system": !d.shown && !d.file.starts_with(&home), "user": d.file.starts_with(&home), "front": false,
                "cpu": sum(|p| p.cpu), "memMB": sum(|p| p.mem_mb), "ports": ps,
                "processes": processes.iter().map(|(p, own)| json!({ "pid": p.pid.to_string(), "name": p.name, "own": own, "service": false, "cpu": p.cpu, "memMB": p.mem_mb, "startedAt": p.started_at })).collect::<Vec<_>>(),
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
    async fn app(&self, c: &Ctx, pid: i32) -> ApiResult<Value> {
        self.fresh(c, |l| l.iter().find(|a| a["pid"] == pid.to_string()).cloned()).await.ok_or_else(|| ApiErr::gone("That app is gone"))
    }

    pub(super) async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        source_action! { name;
            "quit" => self.quit(c, decode(p)?, false).await,
            "restart" => self.quit(c, decode(p)?, true).await,
            "forceQuit" => self.force_quit(c, decode(p)?).await,
            "kill" => self.kill(c, decode(p)?).await,
            "reveal" => {
                let a = self.app(c, pid_of(&p["pid"]).ok_or_else(|| ApiErr::bad("Invalid PID"))?).await?;
                open(dirname(a["path"].as_str().ok_or_else(|| ApiErr::bad("No file for this app"))?))
            }
        }
    }

    /// SIGTERM: no desktop has a way to ask every app to quit
    async fn quit(&self, c: &Ctx, selection: ProcessSelection, restart: bool) -> ApiResult<Value> {
        let pid = selection.pid()?;
        let a = self.app(c, pid).await?;
        if restart && on_path("gio").is_none() { return Err(ApiErr::bad("Hunt opens apps with gio, which isn't installed here")); }
        crate::procs::signal_selected(pid, selection.started.or(a["startedAt"].as_i64()), libc::SIGTERM)?;
        if !restart { return Ok(json!({})); }
        let started = a["startedAt"].as_i64();
        let gone = || crate::procs::read(pid).and_then(|p| p.started).map(|s| s as i64 * 1000) != started;
        for _ in 0..40 {
            if gone() { break; }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        if !gone() { return Err(ApiErr::new(409, format!("{} is still running", a["name"].as_str().unwrap_or("")))); }
        let file = a["file"].as_str().unwrap_or("").to_string();
        let opened = tokio::task::spawn_blocking(move || start("gio", &["launch", &file]).and_then(|mut o| o.wait())).await;
        if !matches!(opened, Ok(Ok(s)) if s.success()) { return Err(ApiErr::new(500, "It quit, and didn't open again")); }
        Ok(json!({}))
    }

    async fn force_quit(&self, c: &Ctx, selection: ProcessSelection) -> ApiResult<Value> {
        let main = selection.pid()?;
        let a = self.app(c, main).await?;
        crate::procs::signal_selected(main, selection.started.or(a["startedAt"].as_i64()), libc::SIGKILL)?;
        for row in a["processes"].as_array().into_iter().flatten().filter(|row| row["own"] == true) {
            let Some(pid) = pid_of(&row["pid"]).filter(|p| *p != main) else { continue };
            // most go with the main one
            if let Err(e) = crate::procs::signal_selected(pid, row["startedAt"].as_i64(), libc::SIGKILL) { if !matches!(e.status, 404 | 410) && crate::procs::read(pid).is_some() { return Err(e); } }
        }
        Ok(json!({}))
    }

    async fn kill(&self, c: &Ctx, selection: ProcessSelection) -> ApiResult<Value> {
        let pid = selection.pid()?;
        let row = self.fresh(c, |apps| apps.iter().flat_map(|a| a["processes"].as_array().into_iter().flatten()).find(|row| row["pid"] == pid.to_string()).cloned()).await
            .ok_or_else(|| ApiErr::gone("That process is gone"))?;
        let sig = if selection.force.unwrap_or(false) { libc::SIGKILL } else { libc::SIGTERM };
        crate::procs::signal_selected(pid, selection.started.or(row["startedAt"].as_i64()), sig).map(|()| json!({}))
    }

    /// The app's icon file, for <img>
    pub async fn icon(&self, _: &Ctx, pid: &str) -> Option<PathBuf> {
        let file = self.last.lock().unwrap().iter().find(|a| a["pid"] == pid).and_then(|a| a["file"].as_str().map(String::from))?;
        self.info.lock().unwrap().get(&file)?.icon.clone()
    }
}

/// Icons here are pictures already
pub async fn png_icon(src: &str) -> Option<PathBuf> { Some(PathBuf::from(src)).filter(|p| p.is_file()) }

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, program: &str, args: &[&str], shown: bool) -> Desktop {
        Desktop { id: id.into(), file: format!("/usr/share/applications/{id}.desktop"), name: id.into(), program: (!program.is_empty()).then(|| program.into()), args: args.iter().map(|s| s.to_string()).collect(), shown, ..Default::default() }
    }

    #[test]
    fn a_desktop_file_reads_as_the_menu_does() {
        let text = "# c\n[Desktop Entry]\nType=Application\nName=Files\nName[de]=Dateien\nIcon=files\nExec=env A=1 B=x=y \"/opt/My App/run\" --new \"a \\\"b\\\"\" %U 100%%\n[Desktop Action new]\nName=New\nExec=/bin/false\n";
        let x = parse_desktop(text, "files", Path::new("/x/files.desktop"), &["de_AT".into(), "de".into()]).unwrap();
        assert_eq!((x.name.as_str(), x.icon.as_str(), x.program.as_deref(), x.shown), ("Dateien", "files", Some(Path::new("/opt/My App/run")), true));
        assert_eq!(x.args, ["--new", "a \"b\"", "100%"]);
        for no in ["Terminal=true", "Hidden=true"] { assert!(parse_desktop(&text.replace("Icon=files", no), "f", Path::new("/x"), &[]).is_none(), "{no}"); }
        assert!(!parse_desktop(&text.replace("Icon=files", "NoDisplay=true"), "f", Path::new("/x"), &[]).unwrap().shown);
        assert_eq!(split_exec("a  \"\" b"), ["a", "", "b"]);
    }

    #[test]
    fn the_first_folder_wins_and_what_it_hides_stays_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let put = |f: &str, more: &str| { let p = dir.path().join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, format!("[Desktop Entry]\nType=Application\nName={f}\nExec=/x/{f}\n{more}\n")).unwrap(); };
        put("mine/a.desktop", ""); put("mine/b.desktop", "Hidden=true"); put("all/a.desktop", ""); put("all/b.desktop", ""); put("all/kde/c.desktop", "");
        put("auto/a.desktop", ""); put("auto/tray.desktop", "");
        let list = read_desktops(&[(dir.path().join("mine"), true), (dir.path().join("all"), true), (dir.path().join("auto"), false), (dir.path().join("none"), true)], &[]);
        assert_eq!(list.iter().map(|d| (d.id.as_str(), d.name.as_str(), d.shown)).collect::<Vec<_>>(), [("a", "mine/a.desktop", true), ("kde-c", "all/kde/c.desktop", true), ("tray", "auto/tray.desktop", false)]);
    }

    #[test]
    fn systemd_units_name_the_app() {
        let list = [d("org.gnome.TextEditor", "", &[], true), d("org.gnome.Text-Editor", "", &[], true), d("firefox_firefox", "", &[], true), d("google-chrome", "", &[], true), d("org.mozilla.firefox", "", &[], true)];
        let k = Known::new(&list);
        for (unit, id) in [
            ("app-gnome-org.gnome.TextEditor-1234.scope", 0), ("app-org.gnome.TextEditor@1f2e3d.service", 0), ("dbus-:1.2-org.gnome.TextEditor@0.service", 0), ("app-org.gnome.TextEditor.slice", 0),
            ("app-gnome-org.gnome.Text\\x2dEditor-7.scope", 1), ("snap.firefox.firefox-0f1e2d3c-1111-2222-3333-444455556666.scope", 2), ("snap.firefox.firefox.0f1e2d3c-1111-2222-3333-444455556666.scope", 2),
            ("app-gnome-google\\x2dchrome-99.scope", 3), ("app-flatpak-org.mozilla.firefox-3.scope", 4),
        ] { assert_eq!(k.unit(unit), Some(id), "{unit}"); }
        for unit in ["user@1000.service", "app-other-1.scope", "snap.snapd", "app-", "session-2.scope", "snap.é.éééééééééééééééééééééééééééé.scope"] { assert_eq!(k.unit(unit), None, "{unit}"); }
    }

    #[test]
    fn a_program_shared_by_several_apps_goes_by_its_arguments() {
        let list = [d("chrome", "/opt/chrome", &[], true), d("mail", "/opt/chrome", &["--app-id=m"], true), d("chrome-tray", "/opt/chrome", &[], false), d("py", "/usr/bin/python3", &["/usr/share/py/main.py"], true), d("script", "/usr/share/s/run.py", &[], true)];
        let k = Known::new(&list);
        let id = |exe: &str, argv: &[&str]| k.program(Some(exe), &argv.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(id("/opt/chrome", &["/opt/chrome", "https://x"]), Some(0));
        assert_eq!(id("/opt/chrome", &["/opt/chrome", "--app-id=m"]), Some(1));
        assert_eq!(id("/opt/real", &["/opt/chrome"]), Some(0), "a wrapper keeps its name in argv[0]");
        assert_eq!(id("/usr/bin/python3", &["python3", "/home/me/x.py"]), None, "any Python program");
        assert_eq!(id("/usr/bin/python3", &["/usr/bin/python3", "-s", "/usr/share/s/run.py"]), Some(4));
    }

    #[test]
    fn an_app_is_its_tree_and_its_unit_but_not_the_shells_in_it() {
        let list = [d("term", "/usr/bin/term", &[], true), d("web", "/opt/web/web", &[], true), d("org.x.Pak", "", &[], true)];
        let k = Known::new(&list);
        let mut seen = BTreeMap::new();
        let mut add = |pid: i32, ppid: i32, exe: &str, tty: i32, cgroup: &str, flatpak: Option<&str>| { seen.insert(pid, Seen { ppid, started: pid as i64, name: basename(exe).into(), tty, exe: Some(exe.into()), argv: vec![exe.into()], cgroup: cgroup.into(), launched: None, flatpak: flatpak.map(String::from) }); };
        add(1, 0, "/usr/lib/systemd/systemd", 0, "/init.scope", None);
        add(10, 1, "/usr/bin/term", 0, "/a/app-term-10.scope", None);
        add(11, 10, "/usr/bin/bash", 5, "/a/app-term-10.scope", None);
        add(12, 11, "/usr/bin/sleep", 0, "/a/app-term-10.scope", None); // a daemon the shell started
        add(13, 11, "/opt/web/web", 5, "/a/app-term-10.scope", None); // an app opened from the shell
        add(14, 13, "/opt/web/helper", 5, "/a/app-term-10.scope", None);
        add(15, 13, "/opt/web/web", 5, "/a/app-term-10.scope", None);
        add(20, 1, "/opt/web/web", 0, "/a/app-web-20.scope", None); // a second copy
        add(21, 1, "/opt/web/crash", 0, "/a/app-web-20.scope", None); // lost its parent
        add(30, 1, "/usr/bin/bwrap", 0, "/a/app-flatpak-org.x.Pak-30.scope", None);
        add(31, 30, "/app/bin/pak", 0, "/a/app-flatpak-org.x.Pak-30.scope", Some("org.x.Pak"));
        add(32, 1, "/usr/bin/xdg-dbus-proxy", 0, "/a/app-flatpak-org.x.Pak-30.scope", None);
        let g = |app, main, pids: &[(i32, bool)]| Group { app, main, pids: pids.to_vec() };
        assert_eq!(group(&k, &seen), [
            g(0, 10, &[(10, true), (11, false), (12, false)]), g(1, 13, &[(13, true), (14, true), (15, true)]), g(1, 20, &[(20, true), (21, true)]), g(2, 31, &[(30, true), (31, true), (32, true)]),
        ]);
        // started from a menu: the pid GLib names, whatever the program is called
        seen.get_mut(&12).unwrap().launched = Some("/usr/share/applications/web.desktop".into());
        assert!(group(&k, &seen).contains(&g(1, 12, &[(12, true)])));
    }

    #[test]
    fn icons_come_from_the_apps_own_theme_first() {
        let dir = tempfile::tempdir().unwrap();
        let put = |f: &str| { let p = dir.path().join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, "x").unwrap(); p };
        put("icons/Adwaita/48x48/apps/a.png");
        let own = put("icons/hicolor/scalable/apps/a.svg");
        let theme = put("icons/breeze/apps/48/b.svg");
        let old = put("pixmaps/c.png");
        let xpm = put("d.xpm");
        let find = |n: &str| find_icon(n, &[dir.path().into()]);
        assert_eq!((find("a"), find("b"), find("c.png"), find("none"), find("../pixmaps/c")), (Some(own.clone()), Some(theme), Some(old), None, None));
        assert_eq!((find(own.to_str().unwrap()), find(xpm.to_str().unwrap())), (Some(own.clone()), None));
        assert_eq!(["1:128.0+build2-0ubuntu1", "3.4", "2.1-r0-1"].map(|v| upstream(v).unwrap()), ["128.0+build2", "3.4", "2.1-r0"]);
    }
}
