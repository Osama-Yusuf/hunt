//! Running desktop apps on Linux: what has a .desktop file and runs now, each with its processes.
//!
//! No tool lists them on every desktop, so a process is matched to its .desktop file by, in this order:
//!   1. what GLib leaves in the environment of what a menu starts (GIO_LAUNCHED_DESKTOP_FILE, with the pid it is for)
//!   2. FLATPAK_ID, set inside a Flatpak
//!   3. the program its Exec line starts, or the script an interpreter runs
//!   4. the folder it's installed in, when that folder holds nothing else
//!   5. its systemd unit, for a program that goes by the app's name: GNOME, KDE and snapd start each app in one
//!
//! An app's own processes run its program or something from its folder: a browser's tabs, an editor's helpers.
//! Whatever else it started is listed under it, and never counted or ended with it: a shell, a tmux server that
//! outlives its terminal, a program opened from Files.
//!
//! What the desktop runs as is no app: ending it ends the session with everything open (see `session`).
use super::action_body::{decode, ProcessSelection};
use crate::state::Ctx;
use crate::table::Table;
use crate::util::{basename, dirname, home, pid_of, round1, run, secs, ApiErr, ApiResult};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

pub(crate) use crate::other::identity::me;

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

/// Programs that run another one: which app it is, their name doesn't say. Whole names: "goland" is no "go"
fn launcher(name: &str) -> bool {
    wrapper(name) || matches!(name, "xdg-open" | "gio" | "gtk-launch" | "dbus-launch" | "dbus-send" | "dbus-run-session" | "systemctl" | "systemd-run" | "pkexec" | "sudo" | "gjs" | "gjs-console"
        | "wine" | "wine64" | "gdbus" | "busctl" | "nohup" | "setsid" | "true" | "false" | "coreutils" | "toybox" | "nodejs" | "deno" | "bun" | "tclsh")
        || matches!(name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'), "node" | "python" | "ruby" | "perl" | "php" | "java" | "go" | "dotnet" | "mono" | "electron" | "lua" | "luajit" | "wish")
}

/// What a sandbox or a start script leaves around the app: not what to ask to quit
fn wrapper(name: &str) -> bool { sandbox(name) || matches!(name, "sh" | "bash" | "dash" | "zsh" | "fish" | "busybox" | "env") }
fn sandbox(name: &str) -> bool { matches!(name, "bwrap" | "flatpak" | "xdg-dbus-proxy" | "snap" | "snap-confine" | "snap-exec") }

/// What draws an app's web pages, installed once for all of them. The kernel cuts names at 15 bytes
fn engine(name: &str) -> bool { name.starts_with("WebKit") && name.contains("Proces") || name.starts_with("QtWebEngineProc") }

/// Steam's games are in Steam's own folder, and not Steam: one may hold unsaved progress. So are what waits for a game and what runs Windows' ones
fn game(s: &Seen) -> bool { s.path().is_some_and(|p| p.contains("/steamapps/") || p.contains("/compatibilitytools.d/") || p.ends_with("/ubuntu12_32/reaper")) }

/// A folder many programs share: being in it says nothing
fn shared(dir: &Path) -> bool {
    let n = dir.components().count() - 1;
    let below = |d: PathBuf, most: usize| dir.strip_prefix(d).is_ok_and(|r| r.components().count() <= most);
    dir != Path::new("/app") && (n < 2 || below("/usr/local".into(), 1) || below("/usr".into(), 1) || below("/nix".into(), 1) || below("/home".into(), 2) || below("/var".into(), 1)
        || below(home(), 1) || below(home().join(".local"), 1) || dir == Path::new("/usr/lib/jvm") || dir == Path::new("/snap/bin")
        || ["kf5", "kf6", "qt5", "qt6"].iter().any(|n| dir.ends_with(n)) // KDE's and Qt's own helpers, like kioworker
        || dir.parent() == Some(Path::new("/usr/lib")) && dir.to_string_lossy().contains("-linux-"))
}

/// The folder a program is installed in, if it's the program's alone
fn install(exe: &Path) -> Option<PathBuf> {
    if let Some(name) = exe.strip_prefix("/snap").ok().and_then(|r| r.components().next()).filter(|n| n.as_os_str() != "bin") { return Some(Path::new("/snap").join(name)); }
    let d = exe.parent()?;
    let d = if ["bin", "sbin", "lib", "lib64", "libexec"].iter().any(|b| d.ends_with(b)) { d.parent()? } else { d };
    (exe.is_absolute() && !shared(d)).then(|| d.to_path_buf())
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
struct Known<'a> {
    list: &'a [Desktop], ids: HashMap<&'a str, usize>, files: HashMap<&'a str, usize>, programs: HashMap<PathBuf, Vec<usize>>,
    /// where each is installed, and the other way round
    homes: Vec<Vec<PathBuf>>, folders: HashMap<PathBuf, Vec<usize>>,
}

/// The script an interpreter runs
fn script(argv: &[String]) -> Option<&str> {
    argv.iter().skip(1).take_while(|a| *a != "-c").find(|a| !a.starts_with('-')).map(String::as_str)
}

impl<'a> Known<'a> {
    fn new(list: &'a [Desktop]) -> Self {
        let mut programs: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        let mut folders: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        let mut homes = vec![];
        for (i, d) in list.iter().enumerate() {
            let mut home = HashSet::new();
            if d.file.contains("/flatpak/exports/") { home.insert(PathBuf::from("/app")); }
            if let Some((snap, _)) = d.id.split_once('_').filter(|_| d.file.starts_with("/var/lib/snapd/")) { home.insert(Path::new("/snap").join(snap)); }
            let paths: HashSet<PathBuf> = d.program.iter().flat_map(|p| [p.clone(), std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())]).collect();
            // Ubuntu's false, cat and sleep are one file: an entry that starts it says nothing of the others
            if !paths.iter().any(|p| launcher(basename(&p.to_string_lossy()))) {
                for p in paths { home.extend(install(&p)); programs.entry(p).or_default().push(i); }
            }
            // every Flatpak is in its own /app: only FLATPAK_ID says whose
            for h in home.iter().filter(|h| *h != Path::new("/app")) { folders.entry(h.clone()).or_default().push(i); }
            homes.push(home.into_iter().collect());
        }
        Known { list, ids: list.iter().enumerate().map(|(i, d)| (d.id.as_str(), i)).collect(), files: list.iter().enumerate().map(|(i, d)| (d.file.as_str(), i)).collect(), programs, homes, folders }
    }

    /// Several can share a program (a browser and its web apps): the one whose own arguments are all there,
    /// the most of them first, then one in the menu. Started another way than any entry does: the plainest
    fn pick(&self, of: &[usize], argv: &[String]) -> Option<usize> {
        of.iter().copied().filter(|&i| self.list[i].args.iter().all(|a| argv.contains(a)))
            .max_by_key(|&i| (self.list[i].args.len(), self.list[i].shown, std::cmp::Reverse(i)))
            .or_else(|| of.iter().copied().min_by_key(|&i| (!self.list[i].shown, self.list[i].args.len(), i)))
    }

    /// By the program that runs
    fn program(&self, exe: Option<&str>, argv: &[String]) -> Option<usize> {
        let first = argv.first().map(String::as_str);
        let run = exe.or(first).filter(|e| launcher(basename(e))).and_then(|_| script(argv));
        let of = [exe, first, run].into_iter().flatten().filter(|p| p.starts_with('/')).find_map(|p| self.programs.get(Path::new(p)))?;
        self.pick(of, argv)
    }

    /// By the folder it's installed in
    fn folder(&self, s: &Seen) -> Option<usize> { if game(s) { return None; } self.pick(Path::new(s.path()?).ancestors().skip(1).find_map(|d| self.folders.get(d))?, &s.argv) }

    fn steam(&self, i: usize) -> bool { ["steam", "com.valvesoftware.Steam"].contains(&self.list[i].id.as_str()) }

    /// It's a part of that app and not just something the app started
    fn part(&self, s: &Seen, i: usize) -> bool {
        if game(s) { return false; }
        if engine(s.called()) || s.called() == "steamwebhelper" && self.steam(i) { return true; }
        let run = s.path().filter(|p| launcher(basename(p))).and_then(|_| script(&s.argv));
        // Steam's sandboxes hold its games
        sandbox(s.called()) && !self.steam(i) || [s.path(), run].into_iter().flatten().any(|p| {
            let p = Path::new(p);
            let named = |d: &Path| { // /usr/bin/x starts /usr/lib/x/x; gnome-terminal is gnome-terminal-server
                let (d, n) = (basename(d.to_str().unwrap_or("")), basename(p.to_str().unwrap_or("")));
                !d.is_empty() && !launcher(d) && n.strip_prefix(d).is_some_and(|r| r.is_empty() || r.starts_with(['-', '.']))
            };
            self.homes[i].iter().any(|h| p.starts_with(h)) || self.programs.get(p).is_some_and(|l| l.contains(&i)) || self.list[i].program.as_deref().is_some_and(named)
        })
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

impl Seen {
    /// A browser closes its tabs' /proc/<pid>/exe to others, and writes the whole command line over argv[0]
    fn path(&self) -> Option<&str> { self.exe.as_deref().or_else(|| self.argv.first().map(|a| a.split(" --").next().unwrap_or(a))).filter(|p| p.starts_with('/')) }
    fn called(&self) -> &str { self.path().map_or(&self.name, basename) }
    /// Runs the same program, and the same script when that program is an interpreter
    fn same(&self, o: &Seen) -> bool {
        self.path().is_some() && self.path() == o.path() && (!launcher(self.called()) || script(&self.argv).is_none_or(|s| script(&o.argv) == Some(s)))
    }
    /// Goes by the name of a desktop's own program, or runs its script (qtile is Python)
    fn session(&self) -> bool {
        let run = Some(self.called()).filter(|p| launcher(p)).and_then(|_| script(&self.argv)).map(basename);
        [Some(self.name.as_str()), Some(self.called()), run].into_iter().flatten().any(session_name)
    }
}

fn cgroup(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default().lines().find_map(|l| l.strip_prefix("0::").or_else(|| l.split_once(":name=systemd:").map(|x| x.1))).unwrap_or("").to_string()
}

fn look(p: &crate::table::Proc) -> Seen {
    let env = std::fs::read(format!("/proc/{}/environ", p.pid)).unwrap_or_default();
    let get = |k: &str| env.split(|&c| c == 0).find_map(|f| std::str::from_utf8(f).ok()?.strip_prefix(k)?.strip_prefix('=')).filter(|v| !v.is_empty()).map(String::from);
    Seen {
        ppid: p.ppid, started: p.started_at.unwrap_or(0), name: p.name.clone(), tty: crate::procs::tty(p.pid), exe: crate::procs::exe_path(p.pid),
        argv: crate::procs::argv(p.pid).unwrap_or_default(),
        cgroup: cgroup(p.pid),
        // children inherit both: only the process with that pid is what was launched
        launched: get("GIO_LAUNCHED_DESKTOP_FILE").filter(|_| get("GIO_LAUNCHED_DESKTOP_FILE_PID") == Some(p.pid.to_string())),
        flatpak: get("FLATPAK_ID"),
    }
}

// ── the desktop session itself ───────────────────────────────────────
/// The desktops' own programs. Names alone don't settle it: see `session`
fn session_name(n: &str) -> bool {
    matches!(n, "systemd" | "dbus-daemon" | "gnome-shell" | "mutter" | "plasmashell" | "ksmserver" | "plasma_session" | "Xorg" | "X" | "xinit" | "Xwayland" | "xwayland-satellite" | "cinnamon" | "muffin" | "marco" | "metacity" | "openbox"
        | "xfwm4" | "xfdesktop" | "xfsettingsd" | "lxpanel" | "gala" | "wingpanel" | "sway" | "Hyprland" | "hyprland" | "river" | "labwc" | "wayfire" | "weston" | "niri" | "dwl" | "phoc" | "phosh" | "i3" | "bspwm" | "awesome" | "dwm" | "enlightenment"
        | "qtile" | "fluxbox" | "blackbox" | "jwm" | "herbstluftwm" | "spectrwm" | "twm" | "ctwm" | "wmaker" | "pekwm" | "leftwm" | "ratpoison" | "stumpwm" | "cwm" | "evilwm" | "sawfish" | "compiz")
        || ["dbus-broker", "gnome-session", "gsd-", "kwin_", "kded", "startplasma", "xfce4-session", "xfce4-panel", "cinnamon-session", "mate-session", "mate-panel", "mate-settings-d", "lxsession", "lxqt-session", "lxqt-panel", "budgie-", "cosmic-comp", "cosmic-panel", "cosmic-session",
            "xmonad", "icewm", "fvwm"].iter().any(|p| n.starts_with(p))
}

/// The units GNOME, Plasma and uwsm start a desktop's own programs in. Only the first process there is the desktop:
/// a compositor's unit also holds whatever it opened, and D-Bus' holds apps
fn session_unit(cgroup: &str) -> bool {
    ["org.gnome.Shell", "org.gnome.SettingsDaemon.", "gnome-session", "plasma-kwin", "plasma-plasmashell", "plasma-ksmserver", "wayland-wm@"].iter().any(|x| basename(cgroup).starts_with(x))
}

/// The desktop's own among these processes
fn desktop(seen: &BTreeMap<i32, Seen>) -> HashSet<i32> {
    let mut first: HashMap<&str, (i64, i32)> = HashMap::new();
    for (&pid, s) in seen.iter().filter(|(_, s)| session_unit(&s.cgroup)) {
        let f = first.entry(&s.cgroup).or_insert((s.started, pid));
        *f = (*f).min((s.started, pid));
    }
    first.into_values().map(|f| f.1).chain(seen.iter().filter(|(_, s)| s.session()).map(|(p, _)| *p)).collect()
}

/// The first process of its unit; one that can't be compared counts as it
fn first_in_unit(pid: i32, cgroup: &str) -> bool {
    let list = ["/sys/fs/cgroup", "/sys/fs/cgroup/systemd"].iter().find_map(|r| std::fs::read_to_string(format!("{r}{cgroup}/cgroup.procs")).ok()).unwrap_or_default();
    let age = |p: i32| crate::procs::read(p).and_then(|x| Some((x.started?, p)));
    let Some(mine) = age(pid) else { return true };
    !list.lines().filter_map(|l| age(l.trim().parse().ok()?)).any(|o| o < mine)
}

/// Is this listening socket the screen's? `wayland` and `x` are WAYLAND_DISPLAY and DISPLAY; with neither, any screen's is
fn screen(path: &str, runtime: &str, wayland: Option<&str>, x: Option<&str>) -> bool {
    let any = wayland.is_none() && x.is_none();
    if let Some(n) = path.trim_start_matches('@').strip_prefix("/tmp/.X11-unix/X") {
        return any || x.and_then(|x| x.strip_prefix(':').or(x.strip_prefix("unix:"))).is_some_and(|x| x.split('.').next() == Some(n));
    }
    let Some(n) = path.strip_prefix(runtime).and_then(|p| p.strip_prefix('/')) else { return wayland == Some(path) };
    if any { n.starts_with("wayland-") } else { wayland.is_some_and(|w| w == n || w == path) }
}

/// The screen's sockets as /proc/<pid>/fd shows them. Reading the list wakes nobody: connecting would start Xwayland
fn screens() -> Option<HashSet<String>> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (runtime, w, x) = (var("XDG_RUNTIME_DIR").unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::getuid() })), var("WAYLAND_DISPLAY"), var("DISPLAY"));
    Some(String::from_utf8_lossy(&std::fs::read("/proc/net/unix").ok()?).lines().filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (u32::from_str_radix(f.get(3)?, 16).ok()? & 0x10000 != 0 && screen(f.get(7)?, &runtime, w.as_deref(), x.as_deref())).then(|| format!("socket:[{}]", f[6]))
    }).collect())
}

/// Holds one of the screen's sockets; None when its files are closed to us
fn holds(pid: i32, screens: Option<&HashSet<String>>) -> Option<bool> {
    let files = std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    let screens = screens?;
    Some(files.flatten().filter_map(|e| std::fs::read_link(e.path()).ok()).any(|l| l.to_str().is_some_and(|l| screens.contains(l))))
}

/// logind's note on a login at a screen: its leader. Logins without a seat, like cron's or ssh's, hold no desktop
fn seat(note: &str) -> Option<Option<i32>> {
    let of = |k: &str| note.lines().find_map(|l| l.strip_prefix(k));
    of("SEAT=").map(|_| of("LEADER=").and_then(|p| p.parse().ok()))
}

/// The first process of a login at the screen: its leader, or yours right under it (gdm's worker and sddm's helper are root's)
fn leads(pid: i32, ppid: i32, cgroup: &str) -> bool {
    let Some(id) = basename(cgroup).strip_prefix("session-").and_then(|l| l.strip_suffix(".scope")) else { return false };
    let Some(leader) = std::fs::read_to_string(format!("/run/systemd/sessions/{id}")).ok().and_then(|t| seat(&t)) else { return false };
    leader == Some(pid) || ppid > 1 && self::cgroup(ppid) == cgroup && crate::procs::read(ppid).is_some_and(|p| p.uid != unsafe { libc::getuid() })
}

/// In a unit that was made for one app
fn app_unit(cgroup: &str) -> bool { cgroup.rsplit('/').next().is_some_and(|l| ["app-", "snap."].iter().any(|x| l.starts_with(x))) }

/// What the session runs as: ending it ends everything open. None when that can't be told
fn verdict(s: &Seen, first: bool, holds: Option<bool>) -> Option<bool> {
    if s.session() || first || holds == Some(true) { return Some(true); }
    holds.or(app_unit(&s.cgroup).then_some(false))
}

fn session_among(pid: i32, screens: Option<&HashSet<String>>) -> Option<bool> {
    let Some(p) = crate::procs::read(pid) else { return Some(false) }; // gone: whoever asks says so
    let s = Seen { ppid: p.ppid, name: p.name, exe: crate::procs::exe_path(pid), argv: crate::procs::argv(pid).unwrap_or_default(), cgroup: cgroup(pid), ..Default::default() };
    verdict(&s, session_unit(&s.cgroup) && first_in_unit(pid, &s.cgroup) || leads(pid, s.ppid, &s.cgroup), holds(pid, screens))
}

pub(crate) fn session(pid: i32) -> Option<bool> { session_among(pid, screens().as_ref()) }

pub(crate) const SESSION: &str = "That's part of your desktop session: ending it would close everything you have open";

/// Before an app is ended: when it can't be told, the answer is no
fn ends_no_session(pid: i32) -> ApiResult<()> {
    match session(pid) {
        Some(false) => Ok(()),
        Some(true) => Err(ApiErr::bad(SESSION)),
        None => Err(ApiErr::bad("Hunt can't tell whether your desktop session runs in it, so it leaves it alone")),
    }
}

// ── processes to apps ────────────────────────────────────────────────
#[derive(Debug, PartialEq)]
struct Group { app: usize, main: i32, /** its processes, and whether each is its own */ pids: Vec<(i32, bool)> }

/// What's above it, nearest first
fn above(seen: &BTreeMap<i32, Seen>, pid: i32) -> impl Iterator<Item = i32> + '_ {
    std::iter::successors(seen.get(&pid).map(|s| s.ppid), |p| seen.get(p).map(|s| s.ppid)).take(64).take_while(|p| seen.contains_key(p))
}

fn group(known: &Known, seen: &BTreeMap<i32, Seen>) -> Vec<Group> {
    fn own_unit(s: &Seen) -> Option<&str> { let l = s.cgroup.rsplit('/').next()?; ["app-", "snap.", "dbus-"].iter().any(|x| l.starts_with(x)).then_some(s.cgroup.as_str()) }
    let desktop = desktop(seen);
    let mut oldest: Vec<i32> = seen.keys().copied().filter(|p| !desktop.contains(p)).collect();
    oldest.sort_by_key(|p| (seen[p].started, *p));
    let mut is: HashMap<i32, usize> = HashMap::new();
    let mut helpers = HashSet::new(); // known by their folder alone
    for &pid in &oldest {
        let s = &seen[&pid];
        let i = s.launched.as_deref().and_then(|f| known.files.get(f).or_else(|| known.ids.get(basename(f).trim_end_matches(".desktop"))).copied())
            .or_else(|| known.ids.get(s.flatpak.as_deref()?).copied())
            // a browser's tabs belong to the web app that opened them, whatever their arguments say
            .or_else(|| is.get(&s.ppid).copied().filter(|_| s.same(&seen[&s.ppid])))
            .or_else(|| known.program(s.exe.as_deref(), &s.argv))
            .or_else(|| {
                if above(seen, pid).any(|p| is.get(&p).is_some_and(|&i| known.part(s, i))) { return None; }
                known.folder(s).inspect(|_| { helpers.insert(pid); })
            });
        if let Some(i) = i { is.insert(pid, i); }
    }
    // the unit speaks for a process only when that goes by the app's name, and nothing above it in there is
    // known: what outlives a terminal in its unit, like a tmux server, is not the terminal
    let by_unit: Vec<(i32, usize)> = oldest.iter().filter_map(|&pid| {
        let s = &seen[&pid];
        let i = s.cgroup.rsplit('/').find_map(|part| known.unit(part)).filter(|&i| known.part(s, i))?;
        let known_above = is.contains_key(&pid) || above(seen, pid).take_while(|p| seen[p].cgroup == s.cgroup).any(|p| is.contains_key(&p));
        (!known_above).then_some((pid, i))
    }).collect();
    is.extend(by_unit);
    // the furthest process up that is the same app, with no other app between
    let top = |pid: i32| above(seen, pid).take_while(|p| is.get(p).is_none_or(|i| *i == is[&pid])).filter(|p| is.contains_key(p)).last().unwrap_or(pid);
    // one unit is one copy of the app, whatever lost its parent in it
    let mut units: HashMap<(usize, &str), i32> = HashMap::new();
    let mut tops: HashMap<i32, i32> = HashMap::new();
    for &pid in oldest.iter().filter(|p| is.contains_key(p)) {
        let t = top(pid);
        // but not a terminal's, where any app may have been opened
        let mine = |u: &&str| known.unit(basename(u)) == Some(is[&pid]);
        let t = match own_unit(&seen[&t]).filter(mine) { Some(u) => *units.entry((is[&pid], u)).or_insert(t), None => t };
        // a helper that lost its parent goes with the copy that was there first. Another run of the same program is another copy
        let first = || oldest.iter().copied().find(|p| tops.get(p) == Some(p) && is[p] == is[&pid] && seen[p].path() != seen[&t].path());
        let t = if helpers.contains(&t) && t == pid { first().unwrap_or(t) } else { *tops.get(&t).unwrap_or(&t) };
        tops.insert(pid, t);
    }
    let mut members: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for (&pid, s) in seen {
        let of = std::iter::once(pid).chain(above(seen, pid)).find_map(|p| tops.get(&p).copied())
            .or_else(|| { let u = own_unit(s)?; units.iter().find(|((_, x), _)| *x == u).map(|(_, t)| *t) });
        if let Some(t) = of { members.entry(t).or_default().push(pid); }
    }
    members.into_iter().filter_map(|(t, mut pids)| {
        let app = is[&t];
        pids.sort_by_key(|p| (seen[p].started, *p));
        // what the menu started, or the first process up. Inside its sandbox or start script, the program that runs there
        let start = pids.iter().copied().find(|p| seen[p].launched.is_some() && is.get(p) == Some(&app)).unwrap_or(t);
        let inside = |skip: fn(&str) -> bool| pids.iter().copied().find(|p| !skip(seen[p].called()) && seen[p].tty == seen[&start].tty
            && (known.part(&seen[p], app) || seen[p].flatpak.as_deref() == Some(known.list[app].id.as_str())));
        let main = if !wrapper(seen[&start].called()) { start } else { inside(wrapper).or_else(|| inside(sandbox)).unwrap_or(start) };
        // left by an app that's gone: its crash reporter, a web page, or the sandbox it drew an icon in
        if seen[&main].called().contains("crashpad") || engine(seen[&main].called()) || sandbox(seen[&main].called()) { return None; }
        // a game in a sandbox of its own, which Flatpak gives Steam's id
        if game(&seen[&main]) || known.steam(app) && pids.iter().any(|p| game(&seen[p])) && !pids.iter().any(|p| seen[p].called() == "steam") { return None; }
        let folder = seen[&main].path().filter(|p| !launcher(basename(p))).and_then(|p| install(Path::new(p)));
        // Steam's pages run in a container of its own, below programs that aren't Steam's
        let own = |pid: i32| known.steam(app) && seen[&pid].called() == "steamwebhelper" || std::iter::once(pid).chain(above(seen, pid)).take_while(|p| pids.contains(p)).collect::<Vec<_>>().split_inclusive(|p| *p == main).next().unwrap_or_default().iter().all(|p| {
            let s = &seen[p];
            *p == main || !desktop.contains(p) && (s.tty == 0 || s.tty == seen[&main].tty)
                && (known.part(s, app) || s.same(&seen[&main]) || !game(s) && folder.as_ref().is_some_and(|f| s.path().is_some_and(|p| Path::new(p).starts_with(f))))
        });
        let mut pids: Vec<(i32, bool)> = pids.iter().map(|&p| (p, own(p))).collect();
        pids.sort();
        Some(Group { app, main, pids })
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
    crate::desktop::clean(&mut Command::new(opener)).args(args).current_dir(home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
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
            let screens = screens();
            let mut groups = group(&Known::new(&d), &seen);
            groups.retain(|g| session_among(g.main, screens.as_ref()) == Some(false));
            groups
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

    /// SIGTERM: no desktop has a way to ask every app to quit, and none lets another program close its windows on Wayland
    async fn quit(&self, c: &Ctx, selection: ProcessSelection, restart: bool) -> ApiResult<Value> {
        let pid = selection.pid()?;
        let a = self.app(c, pid).await?;
        ends_no_session(pid)?;
        if restart && on_path("gio").is_none() { return Err(ApiErr::bad("Hunt opens apps with gio, which isn't installed here")); }
        crate::procs::signal_selected(pid, selection.started.or(a["startedAt"].as_i64()), libc::SIGTERM)?;
        let started = a["startedAt"].as_i64();
        let gone = || crate::procs::read(pid).and_then(|p| p.started).map(|s| s as i64 * 1000) != started;
        for _ in 0..40 {
            if gone() { break; }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        if !gone() { return Err(ApiErr::new(409, format!("{} is still running", a["name"].as_str().unwrap_or("")))); }
        if !restart { return Ok(json!({})); }
        let file = a["file"].as_str().unwrap_or("").to_string();
        let opened = tokio::task::spawn_blocking(move || start("gio", &["launch", &file]).and_then(|mut o| o.wait())).await;
        if !matches!(opened, Ok(Ok(s)) if s.success()) { return Err(ApiErr::new(500, "It quit, and didn't open again")); }
        Ok(json!({}))
    }

    async fn force_quit(&self, c: &Ctx, selection: ProcessSelection) -> ApiResult<Value> {
        let main = selection.pid()?;
        let a = self.app(c, main).await?;
        ends_no_session(main)?;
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
        // signal_selected refuses what is surely the session's; for an app's main process, a doubt is enough
        if self.last.lock().unwrap().iter().any(|a| a["pid"] == row["pid"]) { ends_no_session(pid)?; }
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

    fn table(rows: &[(i32, i32, &str, &[&str], i32, &str)]) -> BTreeMap<i32, Seen> {
        rows.iter().map(|&(pid, ppid, exe, argv, tty, cgroup)| (pid, Seen {
            ppid, started: pid as i64, name: basename(exe).into(), tty, exe: Some(exe.into()), cgroup: format!("/user.slice/user-1000.slice/user@1000.service/{cgroup}"),
            argv: if argv.is_empty() { vec![exe.into()] } else { argv.iter().map(|a| a.to_string()).collect() }, ..Default::default()
        })).collect()
    }
    /// each row: the app, its main process, its own processes, what else is listed
    fn rows(list: &[Desktop], seen: &BTreeMap<i32, Seen>) -> Vec<(String, i32, Vec<i32>, Vec<i32>)> {
        let of = |g: &Group, own: bool| g.pids.iter().filter(|p| p.1 == own).map(|p| p.0).collect::<Vec<_>>();
        group(&Known::new(list), seen).iter().map(|g| (list[g.app].id.clone(), g.main, of(g, true), of(g, false))).collect()
    }

    #[test]
    fn the_desktop_itself_is_no_app() {
        let list = [d("org.gnome.Shell", "/usr/bin/gnome-shell", &[], false), d("org.kde.plasmashell", "/usr/bin/plasmashell", &[], false), d("org.freedesktop.Xwayland", "/usr/bin/Xwayland", &[], false), d("own-wm", "/usr/bin/own-wm", &[], true), d("web", "/opt/web/web", &[], true)];
        let seen = table(&[
            (10, 2, "/usr/bin/gnome-shell", &[], 0, "session.slice/org.gnome.Shell@wayland.service"), (11, 10, "/usr/bin/Xwayland", &[], 0, "session.slice/org.gnome.Shell@wayland.service"),
            (12, 2, "/usr/bin/plasmashell", &[], 0, "session.slice/plasma-plasmashell.service"), (13, 2, "/usr/bin/own-wm", &[], 0, "session.slice/wayland-wm@own.service"),
            (14, 2, "/usr/bin/gnome-shell", &[], 0, "app.slice/app-x-1.scope"), (15, 10, "/opt/web/web", &[], 0, "app.slice/app-gnome-web-15.scope"),
        ]);
        assert_eq!(rows(&list, &seen), [("web".to_string(), 15, vec![15], vec![])]);
    }

    #[test]
    fn what_outlives_a_terminal_in_its_unit_is_not_the_terminal() {
        let list = [d("kitty", "/usr/bin/kitty", &[], true), d("org.gnome.Terminal", "/usr/bin/gnome-terminal", &[], true)];
        let mut seen = table(&[
            (10, 2, "/usr/bin/kitty", &[], 0, "app.slice/app-gnome-kitty-10.scope"), (11, 10, "/usr/bin/bash", &[], 5, "app.slice/app-gnome-kitty-10.scope"),
            (12, 2, "/usr/bin/tmux", &["tmux", "new"], 0, "app.slice/app-gnome-kitty-10.scope"), (13, 12, "/usr/bin/vim", &[], 6, "app.slice/app-gnome-kitty-10.scope"),
            (20, 2, "/usr/libexec/gnome-terminal-server", &[], 0, "app.slice/app-org.gnome.Terminal.slice/gnome-terminal-server.service"), (21, 20, "/usr/bin/bash", &[], 7, "app.slice/app-org.gnome.Terminal.slice/vte-spawn-1.scope"),
            (22, 2, "/usr/bin/tmux", &["tmux", "new"], 0, "app.slice/app-org.gnome.Terminal.slice/vte-spawn-1.scope"), (23, 2, "/usr/bin/node", &["node", "server.js"], 0, "app.slice/app-org.gnome.Terminal.slice/vte-spawn-1.scope"),
        ]);
        assert_eq!(rows(&list, &seen), [("kitty".to_string(), 10, vec![10], vec![11, 12, 13]), ("org.gnome.Terminal".to_string(), 20, vec![20], vec![21])]);
        // closed: neither tmux nor the sandbox GTK draws icons in becomes it
        seen.remove(&10);
        seen.insert(14, Seen { cgroup: seen[&12].cgroup.clone(), ..table(&[(14, 2, "/usr/bin/bwrap", &[], 0, "")]).remove(&14).unwrap() });
        assert_eq!(rows(&list, &seen).iter().map(|r| r.1).collect::<Vec<_>>(), [20]);
    }

    #[test]
    fn quit_reaches_the_app_and_not_its_helper() {
        let mut pak = d("org.x.Pak", "/usr/bin/flatpak", &["run", "org.x.Pak"], true);
        pak.file = "/var/lib/flatpak/exports/share/applications/org.x.Pak.desktop".into();
        let list = [d("goland", "/opt/goland/bin/goland", &[], true), d("old-ide", "/opt/old/bin/ide.sh", &[], true), pak, d("google-chrome", "/opt/google/chrome/google-chrome", &[], true)];
        let mut seen = table(&[
            (10, 2, "/opt/goland/bin/goland", &[], 0, "app.slice/app-gnome-goland-10.scope"), (11, 10, "/opt/goland/bin/fsnotifier", &[], 0, "app.slice/app-gnome-goland-10.scope"),
            (20, 2, "/usr/bin/bash", &["/bin/sh", "/opt/old/bin/ide.sh"], 0, "app.slice/app-gnome-old\\x2dide-20.scope"), (21, 20, "/opt/old/jbr/bin/java", &["/opt/old/jbr/bin/java", "Main"], 0, "app.slice/app-gnome-old\\x2dide-20.scope"),
            (22, 21, "/opt/old/bin/fsnotifier", &[], 0, "app.slice/app-gnome-old\\x2dide-20.scope"),
            (30, 2, "/usr/bin/bwrap", &[], 0, "app.slice/app-flatpak-org.x.Pak-30.scope"), (31, 30, "/usr/bin/bwrap", &[], 0, "app.slice/app-flatpak-org.x.Pak-30.scope"), (32, 31, "/usr/bin/python3.12", &["python3", "/app/bin/pak"], 0, "app.slice/app-flatpak-org.x.Pak-30.scope"),
        ]);
        for (pid, f) in [(10, 0), (20, 1), (30, 2)] { seen.get_mut(&pid).unwrap().launched = Some(list[f].file.clone()); }
        for pid in [31, 32] { seen.get_mut(&pid).unwrap().flatpak = Some("org.x.Pak".into()); }
        assert_eq!(rows(&list, &seen), [("goland".to_string(), 10, vec![10, 11], vec![]), ("old-ide".to_string(), 21, vec![20, 21, 22], vec![]), ("org.x.Pak".to_string(), 32, vec![30, 31, 32], vec![])]);
        for (name, yes) in [("java", true), ("python3.12", true), ("goland", false), ("google-chrome", false), ("nodemon", false), ("rubymine", false)] { assert_eq!(launcher(name), yes, "{name}"); }
    }

    #[test]
    fn apps_started_without_a_unit_are_known_by_their_folder() {
        let list = [d("goland", "/opt/goland/bin/goland", &[], true), d("google-chrome", "/opt/google/chrome/google-chrome", &[], true), d("mail", "/opt/google/chrome/google-chrome", &["--app-id=m"], true)];
        let mut seen = table(&[
            (10, 9, "/opt/goland/bin/goland", &[], 3, "session.scope"), (20, 9, "/opt/google/chrome/chrome", &[], 0, "session.scope"), (21, 1, "/opt/google/chrome/chrome_crashpad_handler", &[], 0, "session.scope"),
            (22, 20, "/opt/google/chrome/chrome", &["/opt/google/chrome/chrome --type=renderer --x"], 0, "session.scope"), (30, 9, "/opt/google/chrome/chrome", &["/opt/google/chrome/chrome", "--app-id=m"], 0, "session.scope"),
            (31, 30, "/opt/google/chrome/chrome", &["/opt/google/chrome/chrome", "--type=renderer"], 0, "session.scope"),
        ]);
        seen.get_mut(&22).unwrap().exe = None; // a tab's is closed to others
        assert_eq!(rows(&list, &seen), [("goland".to_string(), 10, vec![10], vec![]), ("google-chrome".to_string(), 20, vec![20, 21, 22], vec![]), ("mail".to_string(), 30, vec![30, 31], vec![])]);
    }

    #[test]
    fn a_program_opened_from_an_app_is_not_a_part_of_it() {
        let list = [d("org.gnome.Nautilus", "/usr/bin/nautilus", &[], true), d("ulauncher", "/usr/bin/ulauncher", &[], true)];
        let seen = table(&[
            (10, 2, "/usr/bin/nautilus", &[], 0, "app.slice/dbus-:1.2-org.gnome.Nautilus@0.service"), (11, 10, "/tmp/.mount_Kdenl/AppRun", &[], 0, "app.slice/dbus-:1.2-org.gnome.Nautilus@0.service"),
            (12, 11, "/tmp/.mount_Kdenl/usr/bin/kdenlive", &[], 0, "app.slice/dbus-:1.2-org.gnome.Nautilus@0.service"), (13, 2, "/usr/bin/vlc", &[], 0, "app.slice/dbus-:1.2-org.gnome.Nautilus@0.service"),
            (20, 2, "/usr/bin/python3.12", &["/usr/bin/python3", "/usr/bin/ulauncher"], 0, "app.slice/app-ulauncher@autostart.service"), (21, 20, "/usr/bin/python3.12", &["python3", "/home/me/bin/notes.py"], 0, "app.slice/app-ulauncher@autostart.service"),
            (22, 20, "/usr/bin/python3.12", &["/usr/bin/python3", "-c", "from multiprocessing.spawn import x"], 0, "app.slice/app-ulauncher@autostart.service"),
        ]);
        assert_eq!(rows(&list, &seen), [("org.gnome.Nautilus".to_string(), 10, vec![10], vec![11, 12, 13]), ("ulauncher".to_string(), 20, vec![20, 22], vec![21])]);
    }

    #[test]
    fn an_entry_that_starts_false_is_not_every_cat_and_sleep() {
        let list = [d("agent", "/usr/bin/false", &[], false)];
        let exe = |n: &str| std::fs::canonicalize(format!("/usr/bin/{n}")).unwrap().to_string_lossy().into_owned();
        let (cat, sleep) = (exe("cat"), exe("sleep"));
        assert_eq!(rows(&list, &table(&[(10, 2, &cat, &["cat"], 0, "session.scope"), (11, 2, &sleep, &["sleep", "9"], 0, "session.scope")])), []);
    }

    #[test]
    fn a_folder_many_programs_share_is_nobodys() {
        for (exe, dir) in [("/opt/x/bin/x", Some("/opt/x")), ("/usr/lib/x/x", Some("/usr/lib/x")), ("/opt/google/chrome/chrome", Some("/opt/google/chrome")), ("/snap/code/12/usr/share/code/code", Some("/snap/code")), ("/app/bin/x", Some("/app")), ("/tmp/.mount_X1/AppRun", Some("/tmp/.mount_X1")),
            ("/usr/bin/x", None), ("/usr/local/bin/x", None), ("/usr/libexec/x", None), ("/usr/lib/x86_64-linux-gnu/x", None), ("/usr/lib/x86_64-linux-gnu/libexec/kf6/x", None), ("/usr/lib/qt6/bin/x", None), ("/opt/x", None), ("/opt/bin/x", None), ("/snap/bin/x", None), ("/bin/x", None), ("/tmp/x", None), ("/home/me/x", None), ("/home/me/Apps/x", None)] {
            assert_eq!(install(Path::new(exe)), dir.map(PathBuf::from), "{exe}");
        }
        assert_eq!([home().join("bin/x"), home().join(".local/bin/x"), home().join("Downloads/x")].map(|p| install(&p)), [None, None, None]);
    }

    #[test]
    fn the_session_is_told_by_name_unit_login_or_screen_and_a_doubt_is_no() {
        let s = |exe: &str, cgroup: &str| Seen { name: basename(exe).into(), exe: Some(exe.into()), cgroup: cgroup.into(), ..Default::default() };
        let app = "/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-x-1.scope";
        for exe in ["/usr/bin/gnome-shell", "/usr/bin/kwin_wayland", "/usr/bin/plasmashell", "/usr/bin/Xwayland", "/usr/libexec/gnome-session-binary"] { assert_eq!(verdict(&s(exe, app), false, Some(false)), Some(true), "{exe}"); }
        assert_eq!(verdict(&s("/opt/x", "/user.slice/session-2.scope"), true, Some(false)), Some(true), "the first process of a login or a desktop's unit");
        assert_eq!(verdict(&s("/opt/x", app), false, Some(true)), Some(true), "holds the screen's socket");
        assert_eq!([verdict(&s("/opt/x", "/user.slice/session-2.scope"), false, Some(false)), verdict(&s("/opt/x", app), false, None)], [Some(false); 2]);
        assert_eq!(verdict(&s("/opt/x", "/user.slice/session-2.scope"), false, None), None);
        for exe in ["/usr/bin/gnome-shell-extension-prefs", "/usr/bin/gnome-text-editor", "/usr/bin/kate"] { assert_eq!(verdict(&s(exe, app), false, Some(false)), Some(false), "{exe}"); }
    }

    #[test]
    fn what_a_desktop_opened_can_be_closed_and_the_desktop_cannot() {
        let names = ["foot", "firefox", "org.gnome.TextEditor", "org.kde.dolphin", "own-wm", "org.kde.plasmashell"];
        let list = names.map(|n| d(n, &format!("/usr/bin/{}", n.rsplit('.').next().unwrap()), &[], true));
        let mut seen = table(&[
            // sway forks twice, so what it opened is systemd's child; Hyprland's stays its own
            (10, 2, "/usr/bin/own-wm", &[], 0, "session.slice/wayland-wm@own.service"), (11, 2, "/usr/bin/foot", &[], 0, "session.slice/wayland-wm@own.service"), (12, 10, "/usr/bin/firefox", &[], 0, "session.slice/wayland-wm@own.service"),
            (13, 11, "/usr/bin/bash", &[], 4, "session.slice/wayland-wm@own.service"), (14, 13, "/usr/bin/node", &["node", "server.js"], 4, "session.slice/wayland-wm@own.service"),
            (20, 2, "/usr/bin/dbus-daemon", &[], 0, "session.slice/dbus.service"), (21, 2, "/usr/bin/TextEditor", &[], 0, "session.slice/dbus.service"),
            (30, 2, "/usr/bin/dolphin", &["/usr/bin/dolphin", "--daemon"], 0, "background.slice/plasma-dolphin.service"), (31, 2, "/usr/bin/plasmashell", &[], 0, "session.slice/plasma-plasmashell.service"),
            (40, 2, "/usr/bin/python3.12", &["/usr/bin/python3", "/usr/bin/qtile", "start"], 0, "session.scope"),
        ]);
        assert_eq!(rows(&list, &seen).iter().map(|r| r.1).collect::<Vec<_>>(), [11, 12, 21, 30]);
        // a session bus and a window manager known by name only, and one no list has
        for pid in [20, 31, 40] { assert_eq!(verdict(&seen[&pid], false, Some(false)), Some(true), "{pid}"); }
        for pid in [11, 12, 13, 14, 21, 30] { assert_eq!(verdict(&seen[&pid], false, Some(false)), Some(false), "{pid}"); }
        assert_eq!(desktop(&seen), HashSet::from([10, 20, 31, 40]));
        seen.remove(&20);
        assert!(!desktop(&seen).contains(&21), "D-Bus' unit says nothing");
        for n in ["xmonad-x86_64-linux", "fluxbox", "icewm-session", "dbus-broker-launch", "gsd-media-keys", "kwin_x11"] { assert!(session_name(n), "{n}"); }
        for n in ["pipewire", "wireplumber", "xdg-desktop-portal", "foot", "node", "gnome-text-editor", "dolphin"] { assert!(!session_name(n), "{n}"); }
    }

    #[test]
    fn a_login_without_a_screen_is_no_session() {
        assert_eq!(seat("UID=1000\nACTIVE=1\nSEAT=seat0\nLEADER=812\nTYPE=wayland\n"), Some(Some(812)));
        assert_eq!(seat("UID=1000\nLEADER=900\nSERVICE=cron\nCLASS=background\n"), None);
        // a real unit: this test's own, where something older runs
        let me = std::process::id() as i32;
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let of = cgroup(me);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let mut late = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!first_in_unit(late.id() as i32, &of));
        for c in [&mut child, &mut late] { c.kill().unwrap(); c.wait().unwrap(); }
    }

    #[test]
    fn web_pages_are_the_apps_and_steams_games_are_not_steams() {
        let list = [d("org.gnome.Epiphany", "/usr/bin/epiphany", &[], true), d("steam", "/home/me/.local/share/Steam/steam.sh", &[], true)];
        let mut seen = table(&[
            (10, 2, "/usr/bin/epiphany", &[], 0, "app.slice/app-gnome-org.gnome.Epiphany-10.scope"), (11, 10, "/usr/bin/bwrap", &[], 0, "app.slice/app-gnome-org.gnome.Epiphany-10.scope"),
            (12, 11, "/usr/libexec/webkitgtk-6.0/WebKitWebProcess", &[], 0, "app.slice/app-gnome-org.gnome.Epiphany-10.scope"), (13, 10, "/usr/lib/qt6/QtWebEngineProcess", &[], 0, "app.slice/app-gnome-org.gnome.Epiphany-10.scope"),
            (20, 2, "/usr/bin/bash", &["bash", "/home/me/.local/share/Steam/steam.sh"], 0, "app.slice/app-gnome-steam-20.scope"), (21, 20, "/home/me/.local/share/Steam/ubuntu12_32/steam", &[], 0, "app.slice/app-gnome-steam-20.scope"),
            (22, 21, "/usr/libexec/srt-bwrap", &[], 0, "app.slice/app-gnome-steam-20.scope"), (23, 22, "/home/me/.local/share/Steam/ubuntu12_64/steamwebhelper", &[], 0, "app.slice/app-gnome-steam-20.scope"),
            (24, 21, "/home/me/.local/share/Steam/steamapps/common/Game/game", &[], 0, "app.slice/app-gnome-steam-20.scope"), (25, 24, "/home/me/.local/share/Steam/steamapps/common/Game/QtWebEngineProcess", &[], 0, "app.slice/app-gnome-steam-20.scope"),
            (26, 24, "/usr/lib/qt6/QtWebEngineProcess", &[], 0, "app.slice/app-gnome-steam-20.scope"),
            // another game, in the system's bwrap, and one GE-Proton runs without a container
            (27, 21, "/home/me/.local/share/Steam/ubuntu12_32/reaper", &[], 0, "app.slice/app-gnome-steam-20.scope"), (28, 27, "/usr/bin/bwrap", &[], 0, "app.slice/app-gnome-steam-20.scope"), (29, 28, "/usr/lib/pressure-vessel/from-host/bin/pv-adverb", &[], 0, "app.slice/app-gnome-steam-20.scope"),
            (30, 21, "/home/me/.local/share/Steam/compatibilitytools.d/GE-Proton10/files/bin/wine64-preloader", &[], 0, "app.slice/app-gnome-steam-20.scope"),
        ]);
        assert_eq!(rows(&list, &seen), [("org.gnome.Epiphany".to_string(), 10, vec![10, 11, 12, 13], vec![]), ("steam".to_string(), 21, vec![20, 21, 23], vec![22, 24, 25, 26, 27, 28, 29, 30])]);
        for p in 20..24 { seen.remove(&p); } // Steam ended and the games go on: they're no Steam
        assert_eq!(rows(&list, &seen).iter().map(|r| r.1).collect::<Vec<_>>(), [10]);
        // Flatpak's Steam opens a game in a sandbox of its own, under the same id
        let id = "com.valvesoftware.Steam";
        let mut pak = d(id, "/usr/bin/flatpak", &["run", id], true);
        pak.file = format!("/var/lib/flatpak/exports/share/applications/{id}.desktop");
        let (steam, game) = ("app.slice/app-flatpak-com.valvesoftware.Steam-40.scope", "app.slice/app-flatpak-com.valvesoftware.Steam-50.scope");
        let mut seen = table(&[
            (40, 2, "/usr/bin/bwrap", &[], 0, steam), (41, 40, "/usr/bin/bwrap", &[], 0, steam), (42, 41, "/home/me/.var/app/com.valvesoftware.Steam/.local/share/Steam/ubuntu12_32/steam", &[], 0, steam),
            (43, 42, "/home/me/.var/app/com.valvesoftware.Steam/.local/share/Steam/ubuntu12_64/steamwebhelper", &[], 0, steam),
            (50, 2, "/usr/bin/bwrap", &[], 0, game), (51, 50, "/usr/bin/bwrap", &[], 0, game), (52, 51, "/usr/lib/pressure-vessel/from-host/bin/pv-adverb", &[], 0, game),
            (53, 52, "/home/me/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/common/Game/game", &[], 0, game),
        ]);
        for pid in [41, 42, 43, 51, 52, 53] { seen.get_mut(&pid).unwrap().flatpak = Some(id.into()); }
        let list = [pak];
        let one = |seen: &BTreeMap<i32, Seen>| { let r = rows(&list, seen); assert_eq!(r.iter().map(|r| r.1).collect::<Vec<_>>(), [42]); assert!(r[0].2.contains(&43) && !r[0].2.iter().chain(&r[0].3).any(|p| *p >= 50)); };
        one(&seen);
        seen.remove(&52); // the game itself comes first in there
        seen.get_mut(&53).unwrap().ppid = 51;
        one(&seen);
    }

    #[test]
    fn the_screens_sockets() {
        let r = "/run/user/1000";
        let is = |p: &str, w: Option<&str>, x: Option<&str>| screen(p, r, w, x);
        assert!(is("/run/user/1000/wayland-0", Some("wayland-0"), Some(":0")) && is("@/tmp/.X11-unix/X0", Some("wayland-0"), Some(":0")) && is("/tmp/.X11-unix/X1", None, Some(":1.0")) && is("/x/way", Some("/x/way"), None));
        assert!(!is("/run/user/1000/wayland-1", Some("wayland-0"), None) && !is("/tmp/.X11-unix/X10", None, Some(":1")) && !is("/run/user/1000/bus", None, None) && !is("/tmp/.X11-unix/X10", None, Some("localhost:10.0")));
        assert!(is("/run/user/1000/wayland-1", None, None) && is("@/tmp/.X11-unix/X7", None, None), "no screen of our own: any");
        // a real one: this process listens as a screen would
        let dir = tempfile::tempdir().unwrap();
        let _held = std::os::unix::net::UnixListener::bind(dir.path().join("s")).unwrap();
        let inode = std::fs::read_to_string("/proc/net/unix").unwrap().lines().find(|l| l.ends_with(dir.path().join("s").to_str().unwrap())).unwrap().split_whitespace().nth(6).unwrap().to_string();
        let me = std::process::id() as i32;
        assert_eq!([holds(me, Some(&HashSet::from([format!("socket:[{inode}]")]))), holds(me, Some(&HashSet::new())), holds(me, None)], [Some(true), Some(false), None]);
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
