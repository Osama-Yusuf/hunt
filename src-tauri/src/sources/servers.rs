//! Dev servers started from Ports: what a project offers to run, and the ones Hunt keeps.
//!
//! Each server has a folder, <data>/servers/<id>/, and a process of its own that outlives Hunt
//! (runner/server.rs). Whether it still runs is asked of the kernel through its lock, so a Hunt
//! that just started finds the ones it left, and a pid from an old file is never signalled.
//! There is no loop here: the port scan looks at the ones that run, and at nothing when none do.
use crate::detect::{app_from_path, git_dir};
use crate::runner::server::{self as keeper, private_dir, read_json, write_json, STARTED};
use crate::state::Ctx;
use crate::table::{Sampler, Table};
use crate::util::{basename, home, now_ms, pid_of, secs, shq, ApiErr, ApiResult, Get};
use regex_lite::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Stopped ones past this are forgotten, oldest first
const KEEP: usize = 30;
const LOG_SHOWN: u64 = 128 * 1024;

struct Run {
    id: String,
    spec: Value,
    state: Value,
    /// the process keeping it, while there is one
    pid: Option<i32>,
    /// the server itself, when it lives on after its keeper was killed
    left: Option<i32>,
    /// the port its last output says something else had
    taken: Option<u16>,
    /// ports seen since it started
    seen: Vec<u16>,
}

#[derive(Default)]
struct Runs { loaded: bool, list: Vec<Run> }

#[derive(Default)]
pub struct Servers { runs: Mutex<Runs>, busy: Mutex<HashSet<String>> }

/// One change at a time per server
struct Busy<'a>(&'a Servers, String);
impl Drop for Busy<'_> { fn drop(&mut self) { self.0.busy.lock().unwrap().remove(&self.1); } }

fn root(c: &Ctx) -> PathBuf { c.data.join("servers") }
fn re(p: &str) -> Regex { Regex::new(p).unwrap() }
fn bad(e: impl std::fmt::Display) -> ApiErr { ApiErr::new(500, e.to_string()) }

fn id_of(dir: &str, command: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{dir}\0{command}")).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Characters that hide or reorder what's shown, or start a second line
fn odd(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'))
}

/// A script as it will run: what would hide or reorder part of it is spelled out
fn visible(s: &str) -> String { s.chars().map(|c| if odd(c.encode_utf8(&mut [0; 4])) { c.escape_unicode().to_string() } else { c.to_string() }).collect() }

/// The folder as the kernel names it, so one folder is one server however it was typed
fn folder(p: &str) -> ApiResult<String> {
    let p = p.trim();
    let full = match p.strip_prefix("~/") { Some(rest) => home().join(rest), None if p == "~" => home(), None => PathBuf::from(p) };
    if !full.is_absolute() || odd(p) { return Err(ApiErr::bad("Pick a folder by its full path")); }
    let real = std::fs::canonicalize(&full).ok().filter(|d| d.is_dir()).ok_or_else(|| ApiErr::gone("That folder doesn't exist"))?;
    real.to_str().filter(|s| !odd(s)).map(String::from).ok_or_else(|| ApiErr::bad("Hunt can't run anything in a folder with a name like that"))
}

fn command(p: &str) -> ApiResult<String> {
    let p = p.trim();
    if p.is_empty() { return Err(ApiErr::bad("Type a command to run")); }
    if p.len() > 2000 { return Err(ApiErr::bad("That command is too long")); }
    if odd(p) { return Err(ApiErr::bad("The command has a line break or a hidden character in it")); }
    Ok(p.to_string())
}

// ── what a project offers ────────────────────────────────────────────
/// A plain file's text. Nothing here is ever run
fn text(f: &Path) -> Option<String> {
    let m = std::fs::metadata(f).ok()?;
    if !m.is_file() || m.len() > 1 << 20 { return None; }
    Some(String::from_utf8_lossy(&std::fs::read(f).ok()?).into_owned())
}

/// What the project says it uses, then its lockfile, here or in a folder above it in the same repo
fn package_manager(dir: &Path) -> &'static str {
    const LOCKS: [(&str, &str); 6] = [("pnpm-lock.yaml", "pnpm"), ("bun.lock", "bun"), ("bun.lockb", "bun"), ("yarn.lock", "yarn"), ("package-lock.json", "npm"), ("npm-shrinkwrap.json", "npm")];
    for d in dir.ancestors() {
        let named = text(&d.join("package.json")).and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| ["pnpm", "bun", "yarn", "npm"].into_iter().find(|m| v["packageManager"].as_str().is_some_and(|p| p.split('@').next() == Some(m))));
        if let Some(m) = named.or_else(|| LOCKS.iter().find(|(f, _)| d.join(f).is_file()).map(|x| x.1)) { return m; }
        if d.join(".git").exists() || d == home() { break; }
    }
    "npm"
}

fn plain_word(s: &str) -> bool { !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_:./@+-".contains(c)) }

/// A Procfile's lines, like foreman runs them: each gets a PORT of its own when it reads one
fn procfile(text: &str, from: &str) -> Vec<Value> {
    let (line, port) = (re(r"^([A-Za-z0-9_-]+):\s*(.+)$"), re(r"\$\{?PORT\b"));
    text.lines().filter_map(|l| line.captures(l.trim())).enumerate().filter_map(|(i, c)| {
        let run = c[2].trim();
        // not foreman's 5000: AirPlay has it on a Mac
        let cmd = if port.is_match(run) { format!("export PORT={}; {run}", 3000 + 100 * i) } else { run.to_string() };
        (!odd(&cmd)).then(|| json!({ "name": &c[1], "command": cmd, "from": from }))
    }).collect()
}

/// How likely a script is to be the server: lower first
fn rank(name: &str) -> usize {
    const FIRST: [&str; 6] = ["dev", "start", "serve", "develop", "preview", "storybook"];
    let head = name.split([':', '-']).next().unwrap_or("");
    FIRST.iter().position(|f| *f == name).or_else(|| FIRST.iter().position(|f| *f == head).map(|i| i + FIRST.len())).unwrap_or(99)
}

fn inspect(dir: &str) -> Value {
    let d = Path::new(dir);
    let mut commands: Vec<Value> = vec![];
    let mut note = None;
    if let Some(t) = text(&d.join("package.json")) {
        match serde_json::from_str::<Value>(&t) {
            Ok(pkg) => {
                let pm = package_manager(d);
                let scripts = pkg["scripts"].as_object().cloned().unwrap_or_default();
                let mut list: Vec<(usize, Value)> = scripts.iter().filter_map(|(name, body)| {
                    let body = body.as_str()?;
                    if name.is_empty() || name.starts_with('-') || odd(name) { return None; }
                    // npm runs these around the script they're named after
                    if ["pre", "post"].iter().any(|p| name.strip_prefix(p).is_some_and(|n| scripts.contains_key(n))) { return None; }
                    let word = if plain_word(name) { name.clone() } else { shq(name) };
                    // what runs around it, so the whole of it is in view
                    let hook = |p: &str| scripts.get(&format!("{p}{name}")).and_then(Value::as_str);
                    let (pre, post) = (hook("pre"), hook("post"));
                    let all: Vec<String> = [pre, Some(body), post].into_iter().flatten().map(visible).collect();
                    // npm and bun always run those; yarn 2 and later doesn't, and pnpm has a setting for it
                    let maybe = matches!(pm, "pnpm" | "yarn") && all.len() > 1;
                    Some((rank(name), json!({ "name": name, "command": format!("{pm} run {word}"), "body": all.join(" && "), "maybe": maybe, "from": "package.json" })))
                }).collect();
                list.sort_by_key(|x| x.0);
                commands.extend(list.into_iter().map(|(r, mut v)| { v["likely"] = json!(r < 99); v }));
                let needs = ["dependencies", "devDependencies"].iter().any(|k| pkg[*k].as_object().is_some_and(|o| !o.is_empty()));
                let installed = d.ancestors().any(|a| a.join("node_modules").is_dir() || a.join(".pnp.cjs").is_file());
                if needs && !installed { note = Some(format!("Its packages aren't installed. Run {pm} install there first.")); }
            }
            Err(_) => note = Some("Its package.json isn't valid JSON, so its scripts can't be listed.".into()),
        }
    }
    for f in ["Procfile.dev", "Procfile"] {
        if let Some(t) = text(&d.join(f)) { commands.extend(procfile(&t, f).into_iter().map(|mut v| { v["likely"] = json!(true); v })); }
    }
    json!({ "dir": dir, "commands": commands, "note": note })
}

/// The port a command asks for, or the one its tool picks when nobody says. Best effort: a wrong
/// guess only means the clash shows in the log instead of before the start
fn guess_port(cmd: &str, body: &str) -> Option<u16> {
    let said = re(r"(?:\bPORT=|--port[= ]|(?:^|\s)-p[= ]?|runserver (?:\S+:)?|http\.server |--bind[= ]\S*:|-b[= ]\S*:|-S \S+:)(\d{2,5})\b");
    for s in [cmd, body] {
        if let Some(p) = said.captures(s).and_then(|c| c[1].parse().ok()).filter(|p| *p > 0) { return Some(p); }
    }
    let all = format!("{cmd} && {body}");
    const TOOLS: [(&str, u16); 17] = [
        (r"next (dev|start)|next$", 3000), (r"react-scripts start", 3000), (r"nuxi? (dev|start)|nuxt$", 3000), (r"rails s(erver)?|bin/rails s", 3000),
        (r"vite preview", 4173), (r"astro (dev|preview)", 4321), (r"ng serve", 4200), (r"storybook dev|start-storybook", 6006), (r"gatsby develop", 8000),
        (r"webpack(-dev-server| serve)", 8080), (r"vue-cli-service serve", 8080), (r"wrangler dev", 8787), (r"hugo serve", 1313), (r"jekyll s", 4000),
        (r"flask run", 5000), (r"uvicorn|manage\.py runserver|http\.server|artisan serve|gunicorn", 8000), (r"vite( dev| serve)?( -|$| &)", 5173),
    ];
    TOOLS.iter().find(|(p, _)| re(&format!(r"(?:^|[\s/])(?:{p})")).is_match(&all)).map(|x| x.1)
}

// ── ports in use ─────────────────────────────────────────────────────
/// Who listens on this port: read from the kernel now, never from the list on the page
fn holder(port: u16) -> Option<Value> {
    let t = Sampler::default().sample();
    let me = unsafe { libc::getuid() };
    let on: Vec<i32> = t.values().filter(|p| p.uid == me && p.nfiles > 0)
        .filter(|p| crate::fds::listening(p.pid, p.nfiles as usize).iter().any(|l| l.port == port)).map(|p| p.pid).collect();
    // a parent and its workers share a socket: the parent
    if let Some(p) = on.iter().map(|p| &t[p]).find(|p| !on.contains(&p.ppid)) {
        let dir = crate::procs::cwd(p.pid).map(|d| d.to_string_lossy().into_owned()).filter(|d| d != "/");
        let exe = crate::procs::exe_path(p.pid).unwrap_or_default();
        let app = app_from_path(&p.comm).or_else(|| app_from_path(&exe));
        // an app or a macOS service isn't in the way by mistake, and stopping one can take much more with it (Docker)
        let ours = dir.is_some() && app.is_none() && !exe.starts_with("/System/") && !super::apps::me(&p.pid.to_string());
        return Some(json!({ "port": port, "pid": p.pid, "started": p.started_at, "name": app.unwrap_or(basename(&p.comm)), "dir": dir, "canStop": ours }));
    }
    // another user's, or macOS's own: it answers, and that's all there is to know
    let answers = |ip: std::net::IpAddr| std::net::TcpStream::connect_timeout(&(ip, port).into(), Duration::from_millis(300)).is_ok();
    (answers(std::net::Ipv4Addr::LOCALHOST.into()) || answers(std::net::Ipv6Addr::LOCALHOST.into())).then(|| json!({ "port": port, "canStop": false }))
}

async fn first_taken(ports: Vec<u16>) -> Option<Value> {
    if ports.is_empty() { return None; }
    tokio::task::spawn_blocking(move || ports.into_iter().find_map(holder)).await.ok()?
}

/// The port the end of a log says was taken; 0 when it doesn't say which
fn taken_in(log: &str) -> Option<u16> {
    let last = log.rfind(STARTED).map_or(log, |i| &log[i..]);
    let said = re(r"(?i)(?:EADDRINUSE|address (?:is )?already in use|port \d+ is (?:already )?in use|port \d+ is already|something is already running on port)");
    let line = last.lines().find(|l| said.is_match(l))?;
    let port = re(r"(?i)port (\d{2,5})\b|:(\d{2,5})\b");
    Some(port.captures(line).and_then(|c| c.get(1).or(c.get(2))?.as_str().parse().ok()).unwrap_or(0))
}

/// Terminal output as plain text: no colour codes, no cursor moves, and a progress bar's last state
pub fn plain(s: &str) -> String {
    let codes = re(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|[\]PX^_][^\x07\x1b\n]*(?:\x07|\x1b\\)?|[ -/]*[0-~])?");
    codes.replace_all(s, "").split('\n').map(|l| {
        let l = l.trim_end_matches('\r');
        l.rsplit('\r').next().unwrap_or(l).chars().filter(|c| *c == '\t' || !odd(c.encode_utf8(&mut [0; 4]))).collect::<String>()
    }).collect::<Vec<_>>().join("\n")
}

/// The end of its output, across the point where the log was last cut
fn log_text(dir: &Path) -> String {
    let read = |n: &str, max: u64| crate::server::tail(&dir.join(n).to_string_lossy(), max).ok();
    let (size, mut out) = read("log", LOG_SHOWN).unwrap_or_default();
    let mut whole = size <= LOG_SHOWN;
    if size < LOG_SHOWN { if let Some((old, before)) = read("log.old", LOG_SHOWN - size) { whole = old <= LOG_SHOWN - size; out = before + &out; } }
    if !whole { out = out.split_once('\n').map(|x| x.1.to_string()).unwrap_or(out); } // the first line starts in its middle
    plain(&out)
}

// ── one server ───────────────────────────────────────────────────────
impl Run {
    /// What it's doing now. The lock first: what's written once it is free is final
    fn look(&mut self, dir: &Path) {
        self.pid = keeper::holder(dir);
        if let Some(s) = read_json(&dir.join("state.json")) { self.state = s; }
        self.taken = None;
        // by its start time: the number alone could be anybody's by now
        self.left = self.state["child"].as_i64().map(|p| p as i32)
            .filter(|p| self.pid.is_none() && self.state["childStarted"].is_u64() && crate::procs::read(*p).is_some_and(|x| x.uid == unsafe { libc::getuid() } && json!(x.started) == self.state["childStarted"]));
        if self.pid.is_none() && matches!(self.state.str_of("status"), "crashed" | "gaveup") { self.taken = taken_in(&log_text(dir)); }
    }
    fn status(&self) -> &str {
        let s = self.state.str_of("status");
        if self.left.is_some() { return "running"; }
        // it says it runs and nobody keeps it: the Mac restarted, or its keeper was killed
        if self.pid.is_none() && !matches!(s, "exited" | "crashed" | "gaveup") { "stopped" } else { s }
    }
    fn on(&self) -> bool { self.pid.is_some() || self.left.is_some() }
    fn child(&self) -> Option<i32> { self.on().then_some(())?; self.state["child"].as_i64().map(|p| p as i32) }
    fn name(&self) -> &str { basename(self.spec.str_of("dir")) }
    fn json(&self) -> Value {
        json!({ "id": self.id, "name": self.name(), "dir": self.spec["dir"], "command": self.spec["command"], "restart": self.spec["restart"], "ports": self.spec["ports"],
            "status": self.status(), "since": self.state["since"], "code": self.state["code"], "signal": self.state["signal"], "error": self.state["error"],
            "failures": self.state["failures"], "retryAt": self.state["retryAt"], "taken": self.taken })
    }
}

/// The server Hunt started that this process belongs to. By its process group or by who started it
pub fn owner<'a>(pid: i32, t: &Table, runs: &'a [(i32, String)]) -> Option<&'a str> {
    if runs.is_empty() { return None; }
    let of = |p: i32| runs.iter().find(|r| r.0 == p).map(|r| r.1.as_str());
    if let Some(id) = of(unsafe { libc::getpgid(pid) }) { return Some(id); }
    let mut cur = pid;
    for _ in 0..40 {
        if let Some(id) = of(cur) { return Some(id); }
        cur = t.get(&cur)?.ppid;
        if cur <= 1 { break; }
    }
    None
}

impl Servers {
    /// Before each port scan: how the running ones are doing. Returns their pids, and what to say
    /// about the ones that just crashed for good
    pub fn refresh(&self, c: &Ctx) -> (Vec<(i32, String)>, Vec<(String, String)>) {
        if c.demo { return Default::default(); }
        let mut runs = self.loaded(c);
        let mut news = vec![];
        for r in runs.list.iter_mut().filter(|r| r.on()) {
            r.look(&root(c).join(&r.id));
            if r.on() { continue; }
            match r.status() {
                "gaveup" => news.push((format!("{} keeps crashing", r.name()), format!("Hunt stopped restarting it: {}", r.spec.str_of("command")))),
                "crashed" => news.push((format!("{} crashed", r.name()), r.spec.str_of("command").to_string())),
                _ => {}
            }
        }
        (Self::children(&runs), news)
    }

    fn children(runs: &Runs) -> Vec<(i32, String)> { runs.list.iter().filter_map(|r| Some((r.child()?, r.id.clone()))).collect() }

    /// The same as of now: one that just started has no process in what the last scan read.
    /// Only the state, so the next refresh still sees a crash as news
    fn children_now(&self, c: &Ctx) -> Vec<(i32, String)> {
        let mut runs = self.runs.lock().unwrap();
        for r in runs.list.iter_mut().filter(|r| r.pid.is_some()) {
            if let Some(s) = read_json(&root(c).join(&r.id).join("state.json")) { r.state = s; }
        }
        Self::children(&runs)
    }

    /// Read from disk once, at the first look
    fn loaded(&self, c: &Ctx) -> std::sync::MutexGuard<'_, Runs> {
        let mut runs = self.runs.lock().unwrap();
        if !runs.loaded {
            runs.loaded = true;
            for e in std::fs::read_dir(root(c)).into_iter().flatten().flatten() {
                let (dir, id) = (e.path(), e.file_name().to_string_lossy().into_owned());
                let Some(spec) = read_json(&dir.join("spec.json")).filter(|s| id == id_of(s.str_of("dir"), s.str_of("command"))) else { continue };
                let seen = spec["ports"].as_array().into_iter().flatten().filter_map(|p| p.as_u64().map(|p| p as u16)).collect();
                let mut r = Run { id, spec, state: Value::Null, pid: None, left: None, taken: None, seen };
                r.look(&dir);
                runs.list.push(r);
            }
            runs.list.sort_by_key(|r| -r.spec["createdAt"].as_i64().unwrap_or(0));
        }
        runs
    }

    /// After each port scan: remember which ports each server took, for the next start
    pub fn note_ports(&self, c: &Ctx, ports: &[Value]) {
        for (id, port) in ports.iter().filter_map(|p| Some((p["run"].as_str()?, p["port"].as_u64()? as u16))) {
            let mut runs = self.runs.lock().unwrap();
            let Some(r) = runs.list.iter_mut().find(|r| r.id == id) else { continue };
            // past 49152 macOS hands them out: a different one next time
            if r.seen.contains(&port) || r.seen.len() >= 8 || port >= 49152 { continue; }
            r.seen.push(port);
            r.seen.sort();
            r.spec["ports"] = json!(r.seen);
            let _ = write_json(&root(c).join(id).join("spec.json"), &r.spec);
        }
    }

    /// For the page; None when there's nothing to show, so an unused feature adds nothing
    pub fn list(&self, c: &Ctx) -> Option<Value> {
        let list: Vec<Value> = if c.demo {
            c.demo_data.get("servers")["runs"].as_array().cloned().unwrap_or_default().into_iter().map(|mut r| { r.as_object_mut().unwrap().remove("log"); r }).collect()
        } else { self.loaded(c).list.iter().map(Run::json).collect() };
        (!list.is_empty()).then(|| json!(list))
    }

    fn hold(&self, id: &str) -> ApiResult<Busy<'_>> {
        if !self.busy.lock().unwrap().insert(id.to_string()) { return Err(ApiErr::new(409, "Hunt is already working on that server")); }
        Ok(Busy(self, id.to_string()))
    }

    /// Runs `f` on a server Hunt knows
    fn with<T>(&self, c: &Ctx, id: &str, f: impl FnOnce(&mut Run) -> T) -> ApiResult<T> {
        self.loaded(c).list.iter_mut().find(|r| r.id == id).map(f).ok_or_else(|| ApiErr::gone("Hunt doesn't know that server any more"))
    }

    /// Ask its keeper to stop it and everything it started. False when it isn't running.
    /// The pid is the one holding the lock at this moment, checked against when it says it started
    fn ask_stop(&self, c: &Ctx, id: &str) -> ApiResult<bool> {
        let dir = root(c).join(id);
        let started = self.with(c, id, |r| { r.look(&dir); r.state["started"].as_u64() })?;
        let Some(pid) = keeper::holder(&dir) else { return Ok(false) };
        if started.is_none() || crate::procs::start_time(pid) != started { return Err(ApiErr::new(409, "It's still starting. Try again in a moment")); }
        if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 { return Err(bad(format!("Couldn't stop it: {}", std::io::Error::last_os_error()))); }
        Ok(true)
    }

    /// Killing part of a server Hunt keeps, or its keeper, stops the server: anything less, and it
    /// would come back as a crash or live on unseen. Ok once that process is gone. None when it isn't
    /// one of those
    pub fn stop_owner(&self, c: &Ctx, pid: i32, started: Option<i64>) -> Option<ApiResult<()>> {
        let runs = self.children_now(c);
        let same = || crate::procs::read(pid).is_some_and(|p| p.started.map(|s| s as i64 * 1000) == started);
        let keeps = self.runs.lock().unwrap().list.iter().find(|r| r.pid == Some(pid)).map(|r| r.id.clone());
        let id = match &keeps { Some(id) => id, None => owner(pid, &c.table(), &runs)? };
        // Hunt's own helpers can't be killed by hand, but ending a keeper is only a stop
        let known = if keeps.is_none() { crate::procs::check_selected(pid, started) } else if same() { Ok(()) } else { Err(ApiErr::gone("That process is gone")) };
        Some(known.and_then(|()| tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(async {
            self.stop(c, id).await?;
            // a keeper lets go of its lock just before it's gone
            let until = Instant::now() + secs(1);
            while same() {
                if Instant::now() > until { return Err(ApiErr::new(500, "It didn't stop")); }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok(())
        }))))
    }

    async fn stop(&self, c: &Ctx, id: &str) -> ApiResult<()> {
        let dir = root(c).join(id);
        if self.ask_stop(c, id)? {
            let until = Instant::now() + secs(12);
            while keeper::holder(&dir).is_some() {
                if Instant::now() > until { return Err(ApiErr::new(504, "It didn't stop")); }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        let look = || self.with(c, id, |r| { r.look(&dir); r.left });
        // its keeper was killed: the same end from here, on a process just checked
        if let Some(child) = look()? {
            tokio::task::spawn_blocking(move || keeper::end_group(child, vec![])).await.map_err(bad)?;
            if look()?.is_some() { return Err(ApiErr::new(504, "It didn't stop")); }
        }
        c.poke_ports();
        Ok(())
    }

    /// Start `command` in `dir`. When the port it's expected to use is taken, nothing starts and the
    /// answer says who has it; `stop` (that same answer, sent back) ends that first, `anyway` doesn't ask
    async fn start(&self, c: &Ctx, dir: String, command: String, restart: bool, p: &Value) -> ApiResult<Value> {
        let id = id_of(&dir, &command);
        let _busy = self.hold(&id)?;
        let run_dir = root(c).join(&id);
        if keeper::holder(&run_dir).is_some() || self.with(c, &id, |r| { r.look(&run_dir); r.on() }).unwrap_or(false) { return Err(ApiErr::new(409, "That server is already running")); }
        let (known, taken, created) = self.with(c, &id, |r| (r.spec["ports"].clone(), r.taken, r.spec["createdAt"].clone())).unwrap_or_default();
        if p["anyway"] != true {
            let mut want: Vec<u16> = known.as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u16)).collect();
            if want.is_empty() {
                let (d, cmd) = (dir.clone(), command.clone());
                want.extend(tokio::task::spawn_blocking(move || {
                    let body = inspect(&d)["commands"].as_array().into_iter().flatten().find(|x| x["command"] == cmd.as_str()).map(|x| x.str_of("body").to_string());
                    guess_port(&cmd, &body.unwrap_or_default())
                }).await.map_err(bad)?);
            }
            want.extend(taken.filter(|p| *p > 0 && !want.contains(p)));
            if let Some(mut held) = first_taken(want.clone()).await {
                if p["stop"]["pid"].is_null() || p["stop"]["pid"] != held["pid"] || p["stop"]["started"] != held["started"] { return Ok(json!({ "conflict": self.describe(c, held) })); }
                self.end_holder(c, &held).await?;
                let until = Instant::now() + secs(7);
                loop {
                    let Some(h) = first_taken(want.clone()).await else { break };
                    held = h;
                    if Instant::now() > until || held["pid"] != p["stop"]["pid"] {
                        held["after"] = json!(true); // the page says that something took it again, or didn't let go
                        return Ok(json!({ "conflict": self.describe(c, held) }));
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
        let created = if created.is_null() { json!(now_ms()) } else { created };
        let spec = json!({ "dir": dir, "command": command, "restart": restart, "ports": known, "createdAt": created });
        self.launch(c, &id, spec).await?;
        Ok(json!({ "id": id }))
    }

    /// A port's holder, and which of Hunt's servers it is when it's one
    fn describe(&self, c: &Ctx, mut held: Value) -> Value {
        let runs = self.children_now(c);
        if let Some(id) = pid_of(&held["pid"]).and_then(|p| owner(p, &c.table(), &runs)) { held["run"] = json!(id); held["canStop"] = json!(true); }
        held
    }

    async fn end_holder(&self, c: &Ctx, held: &Value) -> ApiResult<()> {
        let held = self.describe(c, held.clone());
        if held["canStop"] != true { return Err(ApiErr::bad("Hunt won't stop that one")); }
        if let Some(id) = held["run"].as_str() { return self.stop(c, id).await; }
        crate::procs::signal_selected(pid_of(&held["pid"]).unwrap_or(0), held["started"].as_i64(), libc::SIGTERM)
    }

    async fn launch(&self, c: &Ctx, id: &str, spec: Value) -> ApiResult<()> {
        let dir = root(c).join(id);
        let failed = |e: std::io::Error| ApiErr::new(500, format!("Couldn't start it: {e}"));
        private_dir(&dir).and_then(|_| write_json(&dir.join("spec.json"), &spec)).map_err(failed)?;
        let token = format!("{:x}-{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos(), std::process::id());
        // it forks and this one ends at once; tokio reaps it
        let mut child = keeper_command(&dir, &token).map_err(failed)?;
        let until = Instant::now() + secs(5);
        while read_json(&dir.join("state.json")).is_none_or(|s| s.str_of("token") != token) {
            if Instant::now() > until {
                let _ = child.start_kill();
                if let Some(late) = keeper::holder(&dir) { unsafe { libc::kill(late, libc::SIGTERM); } }
                return Err(ApiErr::new(500, "Couldn't start it: Hunt's helper didn't answer"));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut run = Run { id: id.into(), spec, state: Value::Null, pid: None, left: None, taken: None, seen: vec![] };
        run.look(&dir);
        let mut runs = self.loaded(c);
        match runs.list.iter_mut().find(|r| r.id == id) { Some(r) => *r = run, None => runs.list.insert(0, run) }
        while runs.list.len() > KEEP {
            let Some(i) = runs.list.iter().enumerate().filter(|(_, r)| !r.on() && !self.busy.lock().unwrap().contains(&r.id)).min_by_key(|(_, r)| r.state["since"].as_i64()).map(|x| x.0) else { break };
            let old = runs.list.remove(i);
            let _ = std::fs::remove_dir_all(root(c).join(&old.id));
        }
        drop(runs);
        c.poke_ports();
        Ok(())
    }

    /// Folders Hunt already knows: what runs, what agents work in and those repos' worktrees, what ran before
    fn folders(&self, c: &Ctx) -> Value {
        let mut out: Vec<(String, &str)> = vec![];
        let own = self.loaded(c).list.iter().map(|r| r.spec.str_of("dir").to_string()).collect::<Vec<_>>();
        out.extend(own.into_iter().map(|d| (d, "Started here before")));
        out.extend(c.ports().iter().filter(|p| p["appName"].is_null()).map(|p| (p.str_of("scriptPath").to_string(), "Running now")));
        out.extend(c.sources.coding.last().iter().map(|a| (a.str_of("cwd").to_string(), "Agent's folder")));
        let repos: HashSet<PathBuf> = out.iter().filter_map(|(d, _)| std::fs::canonicalize(git_dir(d)?).ok())
            .map(|g| g.ancestors().find(|a| a.file_name().is_some_and(|n| n == ".git")).unwrap_or(&g).to_path_buf()).collect();
        let mut trees: Vec<String> = repos.iter().filter_map(|g| std::fs::read_dir(g.join("worktrees")).ok()).flatten().flatten()
            .filter_map(|e| Some(text(&e.path().join("gitdir"))?.trim().strip_suffix("/.git")?.to_string())).collect();
        trees.sort();
        out.extend(trees.into_iter().map(|d| (d, "Worktree")));
        out.extend(c.settings.get()["history"].as_array().into_iter().flatten().map(|h| (h.str_of("scriptPath").to_string(), "Ran before")));
        const PROJECT: [&str; 10] = ["package.json", "Procfile", "Procfile.dev", ".git", "manage.py", "pyproject.toml", "go.mod", "Cargo.toml", "Gemfile", "deno.json"];
        let (mut seen, home) = (HashSet::new(), home());
        out.retain(|(d, _)| {
            let p = Path::new(d);
            p.is_absolute() && p != home && !odd(d) && seen.insert(d.trim_end_matches('/').to_string()) && PROJECT.iter().any(|f| p.join(f).exists())
        });
        json!(out.into_iter().take(40).map(|(path, why)| json!({ "path": path, "why": why })).collect::<Vec<_>>())
    }

    pub fn quiet(_: &str) -> bool { true } // nothing polls this one

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        let id = p.str_of("id");
        source_action! { name;
            "folders" => Ok(json!({ "folders": tokio::task::block_in_place(|| self.folders(c)) })),
            "inspect" => {
                let dir = folder(p.str_of("dir"))?;
                let mut out = tokio::task::block_in_place(|| inspect(&dir));
                // what it ran last, so starting it again is one press
                let last = self.loaded(c).list.iter().filter(|r| r.spec["dir"] == dir.as_str()).max_by_key(|r| r.state["since"].as_i64())
                    .map(|r| json!({ "command": r.spec["command"], "restart": r.spec["restart"] }));
                out["last"] = json!(last);
                Ok(out)
            }
            "start" if id.is_empty() => self.start(c, folder(p.str_of("dir"))?, command(p.str_of("command"))?, p["restart"] == true, p).await,
            "start" | "restart" => {
                let spec = self.with(c, id, |r| r.spec.clone())?;
                let dir = folder(spec.str_of("dir"))?;
                if dir != spec.str_of("dir") { return Err(ApiErr::gone("That folder has moved")); }
                if name == "restart" { let _busy = self.hold(id)?; self.stop(c, id).await?; }
                self.start(c, dir, command(spec.str_of("command"))?, spec["restart"] == true, p).await
            }
            "stop" => { let _busy = self.hold(id)?; self.stop(c, id).await?; Ok(json!({})) }
            "keep" => {
                let dir = root(c).join(id);
                self.with(c, id, |r| { r.spec["restart"] = json!(p["on"] == true); write_json(&dir.join("spec.json"), &r.spec) })?.map_err(bad)?;
                c.poke_ports();
                Ok(json!({}))
            }
            "remove" => {
                let _busy = self.hold(id)?;
                let dir = root(c).join(id);
                // only a folder of a server Hunt knows
                if self.with(c, id, |r| { r.look(&dir); r.on() })? { return Err(ApiErr::new(409, "Stop it first")); }
                std::fs::remove_dir_all(&dir).map_err(bad)?;
                self.loaded(c).list.retain(|r| r.id != id);
                c.poke_ports();
                Ok(json!({}))
            }
            "log" => {
                self.with(c, id, |_| ())?;
                let dir = root(c).join(id);
                Ok(json!({ "file": dir.join("log"), "text": tokio::task::block_in_place(|| log_text(&dir)) }))
            }
        }
    }
}

#[cfg(not(test))]
fn keeper_command(dir: &Path, token: &str) -> std::io::Result<tokio::process::Child> {
    // its own name in Activity Monitor and ps
    tokio::process::Command::new(std::env::current_exe()?).arg0("hunt-server").arg("run-server").arg(dir).arg(token)
        .current_dir(dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
}

#[cfg(test)]
use tests::keeper_command;

#[cfg(test)]
#[path = "servers_tests.rs"]
mod tests;
