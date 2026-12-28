//! Terminal multiplexer sessions: tmux, zellij, screen, herdr and Rex, in one list.
//! Every adapter returns sessions in the same shape; shared details (agents, ports,
//! branch, idle) are filled in afterwards from the process table.
//!
//! Output formats are taken from each tool's source or checked live:
//!   tmux 3.7c    list-sessions/list-panes -F, "=name" exact targets   (checked live)
//!   screen 4.00  "-ls" rows "\t<pid>.<name>\t(Detached)", exits 1      (checked live)
//!   Rex          "ls --json", "block ls --json", AppleScript show      (checked live)
//!   zellij       sessions.rs print_sessions, --no-formatting           (source, v0.46)
//!   herdr        session.rs SessionInfo, api/schema/panes.rs PaneInfo  (source, v0.9.5)
//!   herdr-core   `hc ls --json`, `hc get <t> --json`                   (checked live)
use crate::detect::{agent_of, git_branch, github_url};
use crate::sources::TermSpec;
use crate::state::Ctx;
use crate::util::{find_bin, now_ms, run, secs, ApiErr, ApiResult, Get, Out};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mux { Tmux, Zellij, Screen, Herdr, Rex }
#[cfg(target_os = "macos")]
const MUXES: [Mux; 5] = [Mux::Tmux, Mux::Zellij, Mux::Screen, Mux::Herdr, Mux::Rex];
/// Rex is a Mac app; on Linux `rex` is a deployment tool, which must not be started
#[cfg(not(target_os = "macos"))]
const MUXES: [Mux; 4] = [Mux::Tmux, Mux::Zellij, Mux::Screen, Mux::Herdr];

impl Mux {
    fn key(self) -> &'static str {
        match self { Mux::Tmux => "tmux", Mux::Zellij => "zellij", Mux::Screen => "screen", Mux::Herdr => "herdr", Mux::Rex => "rex" }
    }
    fn label(self) -> &'static str {
        match self { Mux::Tmux => "tmux", Mux::Zellij => "Zellij", Mux::Screen => "screen", Mux::Herdr => if core() { "Herdr" } else { "herdr" }, Mux::Rex => "Rex" }
    }
    pub(super) fn bin(self) -> Option<String> {
        match self {
            Mux::Herdr => find_bin("herdr").or_else(|| find_bin("hc")),
            Mux::Rex => find_bin("rex").or_else(|| {
                let p = crate::util::home().join("Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex");
                p.exists().then(|| p.to_string_lossy().into_owned())
            }),
            m => find_bin(m.key()),
        }
    }
    fn can_attach(self) -> bool { self != Mux::Rex }
    fn can_kill(self) -> bool { self != Mux::Rex }
    fn can_rename(self) -> bool { self == Mux::Tmux }
    fn can_show(self, attached: Option<bool>) -> bool {
        self == Mux::Rex || (matches!(self, Mux::Tmux | Mux::Herdr) && attached == Some(true))
    }
}

/// The Herdr desktop app ships herdr-core, `hc`, instead of the herdr TUI
fn core() -> bool { find_bin("herdr").is_none() && find_bin("hc").is_some() }

/// One session as an adapter reads it; enrich() adds the shared details
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Raw {
    pub mux: Option<Mux>,
    pub id: String,
    pub name: String,
    pub state: String,
    pub attached: Option<bool>,
    pub created_at: Option<i64>,
    pub last_active: Option<i64>,
    pub windows: Option<usize>,
    pub panes: Option<usize>,
    pub cwd: Option<String>,
    pub root_pids: Vec<i32>,
    pub targets: Vec<String>,
    pub rex_windows: HashMap<String, String>,
    pub herdr_socket: Option<String>,
    pub hc_name: Option<String>,
    /// set when the multiplexer itself knows its agents (herdr)
    pub agents: Option<Vec<String>>,
    pub agent_status: Option<String>,
}

/// A session from the latest scan: what actions accept, and what coding.rs reads
#[derive(Debug, Clone)]
pub struct Session { pub raw: Raw, pub public: Value }

#[derive(Default)]
pub struct Sessions {
    last: Mutex<Vec<Session>>,
    /// herdr-core terminal -> (shell pid, created): neither changes, so asked once
    hc_fixed: Mutex<HashMap<String, (Option<i32>, Option<i64>)>>,
    /// the screen binary that found no sessions, and the socket folder it named
    no_screens: Mutex<Option<(String, PathBuf)>>,
}

fn lines(s: &str) -> impl Iterator<Item = &str> { s.split('\n').filter(|l| !l.is_empty()) }
pub(super) fn json_of(o: &Out) -> Option<Value> { if o.code == 0 { serde_json::from_str(&o.stdout).ok() } else { None } }

const STATE_RANK: fn(&str) -> u8 = |s| match s { "needs-you" => 3, "working" => 2, "idle" => 1, _ => 0 };
fn status_rank(s: &str) -> Option<u8> { match s { "blocked" => Some(4), "working" => Some(3), "done" => Some(2), "idle" => Some(1), "unknown" => Some(0), _ => None } }

impl Sessions {
    pub fn last(&self) -> Vec<Session> { self.last.lock().unwrap().clone() }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { return Ok(c.demo_data.get("sessions")); }
        let results = futures_util::future::join_all(MUXES.map(|m| async move {
            let Some(bin) = m.bin() else { return (m, false, None, vec![]) };
            match self.list(m, &bin).await {
                Ok(mut sessions) => {
                    if m == Mux::Herdr && !sessions.is_empty() {
                        let viewers = super::focus::herdr_viewers(&c.table(), &bin, sessions.iter());
                        for s in &mut sessions {
                            if viewers.iter().any(|v| v.session == s.id) { s.attached = Some(true); }
                        }
                    }
                    (m, true, None, sessions)
                }
                Err(e) => (m, true, Some(e), vec![]),
            }
        })).await;
        let t = c.table();
        let kids = crate::table::children(&t);
        let ports = c.ports();
        let idle_hours = c.settings.get()["idleAfterHours"].as_f64().unwrap_or(0.0);
        let mut last = vec![];
        crate::util::aside(|| for (_, _, _, list) in &results {
            for r in list {
                let mut r = r.clone();
                if r.mux == Some(Mux::Screen) { r.created_at = r.root_pids.first().and_then(|p| t.get(p)).and_then(|p| p.started_at); }
                last.push(Session { public: enrich(c, &r, &t, &kids, &ports, idle_hours), raw: r });
            }
        });
        let out = json!({
            "sessions": last.iter().map(|s| s.public.clone()).collect::<Vec<_>>(),
            "muxes": results.iter().map(|(m, available, error, _)| {
                let mut v = json!({ "mux": m.key(), "label": m.label(), "available": available });
                if let Some(e) = error { v["error"] = json!(e); }
                v
            }).collect::<Vec<_>>(),
        });
        *self.last.lock().unwrap() = last;
        Ok(out)
    }

    async fn list(&self, m: Mux, bin: &str) -> Result<Vec<Raw>, String> {
        let mut v = match m {
            Mux::Tmux => tmux_list(bin).await,
            Mux::Zellij => Ok(zellij_parse(&run(bin, &["list-sessions", "--no-formatting"], secs(10)).await.stdout, now_ms())),
            Mux::Screen => Ok(self.screen_list(bin).await),
            Mux::Herdr => if bin.ends_with("/hc") { self.hc_list(bin).await } else { herdr_list(bin).await },
            Mux::Rex => rex_list(bin).await,
        }?;
        for r in &mut v { r.mux = Some(m); }
        Ok(v)
    }

    /// Every session has a file in screen's socket folder, so while that stays empty there's no
    /// need to start screen, which every Mac has and few people use
    async fn screen_list(&self, bin: &str) -> Vec<Raw> {
        let none = self.no_screens.lock().unwrap().as_ref().is_some_and(|(b, dir)| b == bin && std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none()));
        if none { return vec![]; }
        let out = run(bin, &["-ls"], secs(10)).await.stdout;
        *self.no_screens.lock().unwrap() = lines(&out).find_map(|l| l.trim().strip_prefix("No Sockets found in ")?.strip_suffix('.')).map(|d| (bin.into(), d.into()));
        screen_parse(&out)
    }

    async fn hc_list(&self, bin: &str) -> Result<Vec<Raw>, String> {
        let Some(d) = json_of(&run(bin, &["ls", "--json"], secs(10)).await) else { return Ok(vec![]) }; // core not running
        let list = d["terminals"].as_array().cloned().unwrap_or_default();
        self.hc_fixed.lock().unwrap().retain(|k, _| list.iter().any(|t| t.str_of("address") == k));
        let mut out = vec![];
        for t in list {
            let addr = t.str_of("address").to_string();
            let known = self.hc_fixed.lock().unwrap().get(&addr).copied();
            let (pid, created) = match known {
                Some(x) => x,
                None => {
                    let g = json_of(&run(bin, &["get", &addr, "--json"], secs(10)).await).unwrap_or(json!({}));
                    let x = (g["pid"].as_i64().map(|p| p as i32), g["created_ms"].as_i64());
                    self.hc_fixed.lock().unwrap().insert(addr.clone(), x);
                    x
                }
            };
            out.push(hc_session(&t, pid, created));
        }
        Ok(out)
    }

    /// Only sessions from a scan; the list may be stale if nobody was watching, so rescan once
    pub(super) async fn find(&self, c: &Ctx, p: &Value) -> ApiResult<Session> {
        let get = || self.last.lock().unwrap().iter().find(|s| s.raw.mux.map(Mux::key) == Some(p.str_of("mux")) && s.raw.id == p.str_of("id")).cloned();
        if get().is_none() { let _ = self.scan(c).await; }
        get().ok_or_else(|| ApiErr::gone("That session is gone"))
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        let s = self.find(c, p).await?;
        let m = s.raw.mux.unwrap();
        let bin = m.bin().ok_or_else(|| ApiErr::gone("That session is gone"))?;
        let id = s.raw.id.as_str();
        let r = source_action! { name;
            "kill" => {
                if !m.can_kill() { return Err(ApiErr::bad(format!("{} sessions can't be closed from Hunt", m.label()))); }
                let args: Vec<String> = match m {
                    Mux::Tmux => vec!["kill-session".into(), "-t".into(), tmux_word(&format!("={id}"))],
                    Mux::Zellij => vec![if s.raw.state == "exited" { "delete-session" } else { "kill-session" }.into(), id.into()],
                    Mux::Screen => vec!["-S".into(), id.into(), "-X".into(), "quit".into()],
                    Mux::Herdr if bin.ends_with("/hc") => vec!["kill".into(), id.into()],
                    Mux::Herdr => vec!["session".into(), if s.raw.state == "running" { "stop" } else { "delete" }.into(), id.into()],
                    Mux::Rex => unreachable!(),
                };
                (run(&bin, &args.iter().map(String::as_str).collect::<Vec<_>>(), secs(10)).await, "Could not close the session")
            }
            "rename" => {
                if !m.can_rename() { return Err(ApiErr::bad(format!("{} sessions can't be renamed from Hunt", m.label()))); }
                // tmux turns . and : into _ (they separate window and pane); say so instead
                let new = p.str_of("name").trim();
                if new.is_empty() || new.chars().count() > 100 || new.contains(['.', ':', '\n']) { return Err(ApiErr::bad("Names need 1 to 100 characters, without . or :")); }
                if self.last.lock().unwrap().iter().any(|x| x.raw.mux == Some(m) && x.raw.id == new) { return Err(ApiErr::new(409, format!("There's already a session called {new}"))); }
                (run(&bin, &["rename-session", "-t", &tmux_word(&format!("={id}")), &tmux_word(new)], secs(10)).await, "Could not rename the session")
            }
            "show" => {
                if !m.can_show(s.raw.attached) { return Err(ApiErr::bad("Not supported")); }
                return super::focus::session(c, &s.raw, None, super::focus::Action::Show).await;
            }
        };
        let (out, fallback) = r;
        if out.code != 0 {
            let msg = [out.stderr.trim(), out.stdout.trim()].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string();
            return Err(ApiErr::new(500, if msg.is_empty() { fallback.to_string() } else { msg }));
        }
        Ok(json!({}))
    }

    /// The attach command for the in-app terminal (or Terminal.app)
    pub async fn terminal(&self, c: &Ctx, p: &Value) -> ApiResult<Option<TermSpec>> {
        let s = self.find(c, p).await?;
        let Some(m) = s.raw.mux.filter(|m| m.can_attach()) else { return Ok(None) };
        let bin = m.bin().ok_or_else(|| ApiErr::gone("The session command is unavailable"))?;
        prepare_attach(m, &bin, &s.raw, p.str_of("target")).await.map(Some)
    }
}

async fn prepare_attach(m: Mux, bin: &str, s: &Raw, target: &str) -> ApiResult<TermSpec> {
    if m == Mux::Herdr && !target.is_empty() {
        super::focus::focus_herdr_pane(bin, s, Some(target)).await?;
    }
    Ok(TermSpec { args: attach_args(m, bin, s, target), file: bin.into(), ..Default::default() })
}

/// Both external focus and an in-app attach select the window before its pane.
pub(super) fn append_tmux_selection(args: &mut Vec<String>, id: &str, pane: &str) {
    let Some((window, _)) = pane.split_once('.') else { return };
    if !args.is_empty() { args.push(";".into()); }
    args.extend(["select-window".into(), "-t".into(), format!("={id}:{window}"),
         ";".into(), "select-pane".into(), "-t".into(), format!("={id}:{pane}")]);
}

/// A name as tmux's arguments take it: one that ends in ; would end the command there, and the rest of its
/// target could be another session's name
pub(crate) fn tmux_word(name: &str) -> String { name.strip_suffix(';').map_or(name.into(), |s| format!("{s}\\;")) }

fn attach_args(m: Mux, bin: &str, s: &Raw, target: &str) -> Vec<String> {
    let id = s.id.clone();
    match m {
        // target: "window.pane" inside this session, only if it exists
        Mux::Tmux => {
            let mut a = vec!["-u".into(), "attach-session".into(), "-t".into(), tmux_word(&format!("={id}"))]; // the page draws UTF-8
            if s.targets.iter().any(|t| t == target) {
                append_tmux_selection(&mut a, &id, target);
            }
            a
        }
        Mux::Zellij => vec!["attach".into(), id], // also resurrects an exited session
        Mux::Screen => vec!["-x".into(), id],     // -x joins even if attached elsewhere
        Mux::Herdr if bin.ends_with("/hc") => vec!["attach".into(), id],
        Mux::Herdr => vec!["session".into(), "attach".into(), id], // starts a stopped session
        Mux::Rex => vec![],
    }
}

/// Agents, ports and branch come from the processes under the session's panes
fn enrich(c: &Ctx, s: &Raw, t: &crate::table::Table, kids: &HashMap<i32, Vec<i32>>, ports: &[Value], idle_hours: f64) -> Value {
    let m = s.mux.unwrap();
    let tree: HashSet<i32> = s.root_pids.iter().flat_map(|p| crate::table::tree(*p, kids)).collect();
    let agent_pids = || tree.iter().filter_map(|pid| t.get(pid).and_then(|p| agent_of(&p.comm)).map(|a| (*pid, a)));
    let agents: Vec<String> = s.agents.clone().unwrap_or_else(|| {
        let mut v: Vec<String> = vec![];
        let mut pids: Vec<_> = agent_pids().collect();
        pids.sort();
        for (_, a) in pids { if !v.iter().any(|x| x == a) { v.push(a.to_string()); } }
        v
    });
    // the most urgent Claude Code in it decides; the multiplexer's own status when there's none
    let mut states: Vec<Value> = agent_pids().filter(|(_, a)| *a == "Claude Code").map(|(pid, _)| c.claude.state(pid)).filter(|v| v["status"].is_string()).collect();
    states.sort_by_key(|v| std::cmp::Reverse(STATE_RANK(v.str_of("status"))));
    let agent_state = states.into_iter().next().or_else(|| {
        let st = match s.agent_status.as_deref()? { "blocked" => "needs-you", "working" => "working", "done" | "idle" => "idle", _ => return None };
        Some(json!({ "status": st, "since": null }))
    });
    let cwd = s.cwd.clone().or_else(|| s.root_pids.first().and_then(|p| crate::procs::cwd(*p)).map(|p| p.to_string_lossy().into_owned()));
    let mut ps: Vec<u64> = ports.iter().filter(|p| p.str_of("pid").parse::<i32>().is_ok_and(|pid| tree.contains(&pid))).filter_map(|p| p["port"].as_u64()).collect();
    ps.sort();
    ps.dedup();
    let quiet = s.last_active.map(|a| now_ms() - a);
    // nobody attached and no output for the idle threshold
    let idle = s.state == "running" && s.attached == Some(false) && idle_hours > 0.0 && quiet.is_some_and(|q| q as f64 >= idle_hours * 3_600_000.0);
    let mut v = json!({
        "mux": m.key(), "id": s.id, "name": s.name, "state": s.state, "attached": s.attached, "createdAt": s.created_at,
        "key": format!("{}:{}", m.key(), s.id), "cwd": cwd,
        "branch": cwd.as_deref().and_then(git_branch), "github": cwd.as_deref().and_then(github_url),
        "agents": agents, "agentState": agent_state, "ports": ps, "idle": idle,
        "canOpen": m.can_attach(), "canShow": m.can_show(s.attached), "canKill": m.can_kill(), "canRename": m.can_rename(),
    });
    // fields an adapter doesn't know stay out, as in the JS
    if let Some(x) = s.last_active { v["lastActive"] = json!(x); }
    if let Some(x) = s.windows { v["windows"] = json!(x); }
    if let Some(x) = s.panes { v["panes"] = json!(x); }
    if let Some(x) = &s.agent_status { v["agentStatus"] = json!(x); } else if m == Mux::Herdr { v["agentStatus"] = Value::Null; }
    v
}

// ── tmux ─────────────────────────────────────────────────────────────
// Targets use "=name": a bare name also matches other sessions by prefix.
// Fields are tab-separated because session names may contain spaces.
async fn tmux_list(bin: &str) -> Result<Vec<Raw>, String> {
    // -u: opened from Finder there's no UTF-8 locale, and tmux would print tabs and é as _
    // one command for both lists, told apart by their first letter
    let r = run(bin, &["-u", "list-sessions", "-F", "s#{session_name}\t#{session_created}\t#{session_activity}\t#{session_attached}\t#{session_windows}", ";",
        "list-panes", "-a", "-F", "p#{session_name}\t#{window_index}.#{pane_index}\t#{pane_pid}\t#{pane_current_path}\t#{window_active}\t#{pane_active}"], secs(10)).await;
    if r.code != 0 { return Ok(vec![]); } // no tmux server running
    let of = |kind: char| lines(&r.stdout).filter_map(|l| l.strip_prefix(kind)).collect::<Vec<_>>().join("\n");
    Ok(tmux_parse(&of('s'), &of('p')))
}

pub fn tmux_parse(sessions: &str, panes: &str) -> Vec<Raw> {
    let mut by: HashMap<&str, Vec<(&str, i32, &str, bool)>> = HashMap::new();
    for l in lines(panes) {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() < 6 { continue; }
        by.entry(f[0]).or_default().push((f[1], f[2].parse().unwrap_or(0), f[3], f[4] == "1" && f[5] == "1"));
    }
    lines(sessions).filter_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() < 5 { return None; }
        let list = by.get(f[0]).cloned().unwrap_or_default();
        let n = |s: &str| s.parse::<i64>().unwrap_or(0);
        Some(Raw {
            id: f[0].into(), name: f[0].into(), state: "running".into(),
            attached: Some(n(f[3]) > 0),
            created_at: Some(n(f[1]) * 1000),
            last_active: Some(n(f[2]) * 1000), // last output in any pane
            windows: Some(n(f[4]) as usize), panes: Some(list.len()),
            cwd: list.iter().find(|x| x.3).or(list.first()).map(|x| x.2.to_string()).filter(|c| !c.is_empty()),
            root_pids: list.iter().filter(|x| x.1 > 0).map(|x| x.1).collect(),
            targets: list.iter().filter(|x| x.1 > 0).map(|x| x.0.to_string()).collect(),
            ..Default::default()
        })
    }).collect()
}

// ── zellij ───────────────────────────────────────────────────────────
// "<name> [Created <humantime> ago] <suffix>", suffix "(current)", "(EXITED - attach to
// resurrect)" or empty. No sessions: exit 1, message on stderr. No pids are exposed.
pub fn zellij_parse(out: &str, now: i64) -> Vec<Raw> {
    lines(out).filter_map(|l| {
        let (name, rest) = l.split_once(" [Created ")?;
        let (age, suffix) = rest.split_once(" ago]")?;
        let age = humantime_ms(age);
        Some(Raw {
            id: name.into(), name: name.into(),
            state: if suffix.contains("EXITED") { "exited" } else { "running" }.into(),
            // rounded so the value doesn't drift between scans
            created_at: age.map(|a| ((now as f64 - a) / 60000.0).round() as i64 * 60000),
            ..Default::default()
        })
    }).collect()
}

/// humantime's format_duration: "1year 2months 3days 4h 5m 6s 7ms" (units from its source)
pub fn humantime_ms(text: &str) -> Option<f64> {
    let unit = |u: &str| -> Option<f64> {
        Some(match u { "year" => 31557600000.0, "month" => 2630016000.0, "day" => 86400000.0, "h" => 3600000.0, "m" => 60000.0, "s" => 1000.0, "ms" => 1.0, "us" => 0.001, "ns" => 0.000001, _ => return None })
    };
    let (mut total, mut matched) = (0.0, 0);
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() { i += 1; continue; }
        let s = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        let n: f64 = text[s..i].parse().ok()?;
        let u0 = i;
        while i < b.len() && b[i].is_ascii_lowercase() { i += 1; }
        if u0 == i { continue; }
        let u = &text[u0..i];
        // exact unit first: stripping the plural s would turn ms into m
        let ms = unit(u).or_else(|| unit(u.strip_suffix('s')?))?;
        total += n * ms;
        matched += 1;
    }
    (matched > 0).then_some(total)
}

// ── GNU screen ───────────────────────────────────────────────────────
// Rows: "\t<pid>.<name>\t[(<date>)\t](Attached|Detached)". Exits 1 even with sessions.
pub fn screen_parse(out: &str) -> Vec<Raw> {
    lines(out).filter(|l| l.starts_with('\t')).filter_map(|l| {
        let parts: Vec<&str> = l.split('\t').filter(|x| !x.is_empty()).collect();
        let (pid, name) = parts.first()?.split_once('.')?;
        let pid: i32 = pid.parse().ok().filter(|_| pid.bytes().all(|b| b.is_ascii_digit()))?;
        if name.is_empty() { return None; }
        Some(Raw {
            id: parts[0].into(), name: name.into(), state: "running".into(),
            attached: Some(parts.last()?.to_lowercase().contains("attached")),
            root_pids: vec![pid],
            ..Default::default()
        })
    }).collect()
}

// ── herdr ────────────────────────────────────────────────────────────
// session list --json: {"sessions":[{name, default, running, connection_error?, socket_path, session_dir}]}
// pane list (always JSON): response envelope holding PaneInfo records
//   {pane_id, tab_id, focused, cwd?, foreground_cwd?, agent?, display_agent?, agent_status}
// Not verified against a running herdr TUI (only herdr-core is installed here).
async fn herdr_list(bin: &str) -> Result<Vec<Raw>, String> {
    let r = run(bin, &["session", "list", "--json"], secs(10)).await;
    if r.code != 0 { return Ok(vec![]); }
    let d: Value = serde_json::from_str(&r.stdout).map_err(|e| e.to_string())?;
    let mut out = vec![];
    // the default session always appears; when it isn't running it's not a session yet
    for s in d["sessions"].as_array().cloned().unwrap_or_default().iter().filter(|s| s.bool_of("running") || !s.bool_of("default")) {
        let name = s.str_of("name");
        let panes = if s.bool_of("running") { json_of(&run(bin, &["--session", name, "pane", "list"], secs(10)).await).map(|v| find_panes(&v)) } else { None };
        out.push(herdr_session(s, panes.as_deref()));
    }
    Ok(out)
}

pub fn herdr_session(s: &Value, panes: Option<&[Value]>) -> Raw {
    let running = s.bool_of("running");
    let mut r = Raw { attached: s["attached"].as_bool(), id: s.str_of("name").into(), name: s.str_of("name").into(), state: if running { "running" } else { "stopped" }.into(), ..Default::default() };
    if !running { return r; }
    let panes = panes.unwrap_or(&[]);
    let focused = panes.iter().find(|x| x.bool_of("focused")).or(panes.first());
    let mut tabs: Vec<String> = panes.iter().map(|x| x["tab_id"].to_string()).collect();
    tabs.sort();
    tabs.dedup();
    let mut agents: Vec<String> = vec![];
    for p in panes {
        let a = [p.str_of("display_agent"), p.str_of("agent")].into_iter().find(|x| !x.is_empty());
        if let Some(a) = a { if !agents.iter().any(|x| x == a) { agents.push(a.into()); } }
    }
    r.herdr_socket = s["socket_path"].as_str().map(String::from);
    r.targets = panes.iter().filter_map(|p| p["pane_id"].as_str().map(String::from)).collect();
    r.panes = Some(panes.len());
    r.windows = Some(tabs.len());
    r.cwd = focused.and_then(|f| [f.str_of("foreground_cwd"), f.str_of("cwd")].into_iter().find(|x| !x.is_empty())).map(String::from);
    r.agents = Some(agents);
    // the most urgent pane decides: blocked > working > done > idle
    r.agent_status = panes.iter().map(|x| x.str_of("agent_status")).filter(|s| status_rank(s).is_some()).max_by_key(|s| status_rank(s)).map(String::from);
    r
}

/// The pane array's key inside the envelope isn't documented: take the array of pane records
pub fn find_panes(node: &Value) -> Vec<Value> {
    match node {
        Value::Array(a) if a.iter().all(|x| x.get("pane_id").is_some()) => a.clone(),
        Value::Array(a) => a.iter().flat_map(find_panes).collect(),
        Value::Object(o) => o.values().map(find_panes).find(|f| !f.is_empty()).unwrap_or_default(),
        _ => vec![],
    }
}

// herdr-core: ls --json {"terminals":[{address, agent, cwd, state, status, turn, where: "Space / tab"}]}
pub fn hc_session(t: &Value, pid: Option<i32>, created: Option<i64>) -> Raw {
    let addr = t.str_of("address");
    let agent = t["agent"].as_str().filter(|a| !a.is_empty()).map(|a| agent_of(a.strip_suffix("-code").unwrap_or(a)).map(String::from).unwrap_or_else(|| a.to_string()));
    let st = t.str_of("state");
    let status = t.str_of("status");
    Raw {
        attached: t["attached"].as_bool(), id: addr.into(), name: [t.str_of("where"), addr].into_iter().find(|x| !x.is_empty()).unwrap_or("").into(),
        hc_name: t["name"].as_str().filter(|name| !name.is_empty()).map(String::from),
        state: if st == "live" { "running".into() } else { st.into() },
        created_at: created, cwd: t["cwd"].as_str().filter(|x| !x.is_empty()).map(String::from),
        root_pids: pid.into_iter().collect(),
        agents: agent.map(|a| vec![a]),
        agent_status: status_rank(status).map(|_| status.to_string()),
        ..Default::default()
    }
}

// ── Rex ──────────────────────────────────────────────────────────────
// No attach: Rex is its own terminal app, so sessions open there. --autostart=false
// keeps Hunt from starting Rex's server just by looking.
async fn rex_list(bin: &str) -> Result<Vec<Raw>, String> {
    let Some(d) = json_of(&run(bin, &["ls", "--json", "--short=false", "--autostart=false"], secs(10)).await) else { return Ok(vec![]) }; // Rex isn't running
    let mut out = vec![];
    for s in d["sessions"].as_array().cloned().unwrap_or_default() {
        let id = s.str_of("session_id");
        let blocks = run(bin, &["block", "ls", "-s", id, "--json", "--short=false", "--autostart=false"], secs(10)).await;
        let blocks = json_of(&blocks).and_then(|b| b["blocks"].as_array().cloned()).unwrap_or_default();
        out.push(rex_session(&s, &blocks));
    }
    Ok(out)
}

// The session's tab as the server has it: the focused pane of its active window.
/// The focused block of the active window, and that window
pub(super) fn rex_active_block(inspect: &Value) -> Option<(String, String)> {
    let w = inspect["windows"].as_array()?.iter().find(|w| w["window_id"] == inspect["active_window_id"])?;
    Some((w["focused_block_id"].as_str()?.to_owned(), w["window_id"].as_str()?.to_owned()))
}

fn rex_session(session: &Value, blocks: &[Value]) -> Raw {
    let rex_windows: HashMap<_, _> = blocks.iter().filter_map(|block| {
        Some((block["block_id"].as_str()?.to_owned(), block["window_id"].as_str()?.to_owned()))
    }).collect();
    Raw {
        id: session.str_of("session_id").into(), name: session.str_of("label").into(), state: "running".into(),
        windows: Some(rex_windows.values().collect::<HashSet<_>>().len()), panes: Some(blocks.len()),
        rex_windows, ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn show_in_terminal_requires_a_viewer() {
        for mux in [Mux::Tmux, Mux::Herdr] {
            assert!(!mux.can_show(None));
            assert!(!mux.can_show(Some(false)));
            assert!(mux.can_show(Some(true)));
        }
        assert!(Mux::Rex.can_show(None));
    }

    #[tokio::test]
    async fn open_here_focuses_the_requested_herdr_pane_before_attach() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hunt-herdr-attach-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let bin = dir.join("herdr");
        // Stand-in CLI records argv. It has no connection to a terminal.
        std::fs::write(&bin, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let s = Raw { id: "a b".into(), targets: vec!["w1:p2".into()], ..Default::default() };
        let spec = prepare_attach(Mux::Herdr, bin.to_str().unwrap(), &s, "w1:p2").await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("herdr.args")).unwrap(), "--session\na b\nagent\nfocus\nw1:p2\n");
        assert_eq!(spec.args, ["session", "attach", "a b"]);
        assert!(prepare_attach(Mux::Herdr, bin.to_str().unwrap(), &s, "gone").await.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn humantime() {
        assert_eq!(humantime_ms("2h 3m 5s"), Some((2 * 3600000 + 3 * 60000 + 5000) as f64));
        assert_eq!(humantime_ms("1day 4h"), Some((86400000 + 4 * 3600000) as f64));
        assert_eq!(humantime_ms("3months"), Some(3.0 * 2630016000.0));
        assert_eq!(humantime_ms("soon"), None);
        assert_eq!(humantime_ms("5ms"), Some(5.0));
    }
    #[test]
    fn panes_in_any_envelope() {
        assert_eq!(find_panes(&json!({ "id": "r", "result": { "type": "pane_list", "panes": [{ "pane_id": "w1:p1" }] } })), vec![json!({ "pane_id": "w1:p1" })]);
        assert_eq!(find_panes(&json!({ "result": { "workspaces": [] } })), Vec::<Value>::new());
    }
    #[test]
    fn parses_each_tool() {
        let t = tmux_parse("api\t1700000000\t1700000100\t0\t2\nweb x\t1700000000\t1700000000\t1\t1\n",
            "api\t0.0\t101\t/a\t1\t0\napi\t1.0\t102\t/b\t1\t1\nweb x\t0.0\t103\t/c\t1\t1\n");
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].cwd.as_deref(), t[0].root_pids.clone(), t[0].attached, t[0].panes), (Some("/b"), vec![101, 102], Some(false), Some(2)));
        assert_eq!((t[1].name.as_str(), t[1].attached, t[1].created_at), ("web x", Some(true), Some(1700000000000)));

        let z = zellij_parse("main [Created 2h 3m ago] (current)\nold [Created 1day ago] (EXITED - attach to resurrect)\nnoise\n", 1_000_000_000_000);
        assert_eq!(z.iter().map(|x| (x.name.as_str(), x.state.as_str())).collect::<Vec<_>>(), [("main", "running"), ("old", "exited")]);
        assert_eq!(z[0].created_at.unwrap() % 60000, 0);

        let s = screen_parse("There are screens on:\n\t4242.dev\t(Detached)\n\t77.a.b\t(11/26/2026 10:00:00 AM)\t(Attached)\n2 Sockets in /tmp.\n");
        assert_eq!(s.iter().map(|x| (x.id.as_str(), x.name.as_str(), x.attached)).collect::<Vec<_>>(), [("4242.dev", "dev", Some(false)), ("77.a.b", "a.b", Some(true))]);

        let h = herdr_session(&json!({ "name": "w", "running": true }), Some(&[
            json!({ "pane_id": "1", "tab_id": 1, "cwd": "/x", "agent": "claude", "agent_status": "working" }),
            json!({ "pane_id": "2", "tab_id": 2, "focused": true, "foreground_cwd": "/y", "display_agent": "Codex", "agent_status": "blocked" }),
        ]));
        assert_eq!((h.cwd.as_deref(), h.windows, h.agent_status.as_deref(), h.agents.clone().unwrap().len()), (Some("/y"), Some(2), Some("blocked"), 2));

        let c = hc_session(&json!({ "address": "t3", "agent": "claude-code", "where": "store / pay", "state": "live", "status": "blocked" }), Some(9), Some(5));
        assert_eq!((c.name.as_str(), c.state.as_str(), c.agents.clone(), c.root_pids.clone()), ("store / pay", "running", Some(vec!["Claude Code".to_string()]), vec![9]));
    }
    /// A command that notes each start in a file, then prints this
    fn counted(dir: &std::path::Path, prints: &str) -> (String, impl Fn() -> usize + use<>) {
        use std::os::unix::fs::PermissionsExt;
        let (bin, log) = (dir.join("cmd"), dir.join("starts"));
        std::fs::write(&bin, format!("#!/bin/sh\necho x >> '{}'\nprintf '{prints}'\n", log.display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        (bin.to_string_lossy().into(), move || std::fs::read_to_string(&log).map_or(0, |s| s.lines().count()))
    }
    #[tokio::test]
    async fn screen_starts_only_when_its_socket_folder_has_something() {
        let dir = tempfile::tempdir().unwrap();
        let sockets = dir.path().join("sockets");
        std::fs::create_dir(&sockets).unwrap();
        let (bin, starts) = counted(dir.path(), &format!("No Sockets found in {}.\\n\\n", sockets.display()));
        let s = Sessions::default();
        for _ in 0..3 { assert!(s.screen_list(&bin).await.is_empty()); }
        assert_eq!(starts(), 1);
        std::fs::write(sockets.join("42.work"), "").unwrap();
        let _ = counted(dir.path(), "There is a screen on:\\n\\t42.work\\t(Detached)\\n1 Socket in x.\\n");
        for n in 2..4 { assert_eq!(s.screen_list(&bin).await[0].name, "work"); assert_eq!(starts(), n); }
        std::fs::remove_dir_all(&sockets).unwrap();
        s.screen_list(&bin).await;
        assert_eq!(starts(), 4, "a missing folder says nothing, so ask");
    }
    /// The real tmux on a socket of its own, with no locale, as when Hunt is opened from Finder
    #[tokio::test]
    async fn tmux_names_survive_a_missing_locale() {
        use std::os::unix::fs::PermissionsExt;
        let Some(real) = crate::util::find_bin("tmux") else { return };
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("tmux");
        std::fs::write(&bin, format!("#!/bin/sh\nexec env -i PATH=/usr/bin:/bin HOME='{0}' '{real}' -S '{0}/s' -f /dev/null \"$@\"\n", dir.path().display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bin = bin.to_string_lossy();
        let made = run(&bin, &["new-session", "-d", "-s", "café", "sleep 30"], secs(10)).await;
        let list = tmux_list(&bin).await.unwrap();
        run(&bin, &["kill-server"], secs(10)).await;
        assert_eq!(made.code, 0, "{}", made.stderr);
        assert_eq!(list.iter().map(|s| (s.name.as_str(), s.root_pids.len())).collect::<Vec<_>>(), [("café", 1)]);
    }
    /// tmux takes a ; at the end of an argument for the end of the command: "=api;" meant the session api
    #[tokio::test]
    async fn a_name_that_ends_in_a_semicolon_is_only_its_own_session() {
        use std::os::unix::fs::PermissionsExt;
        let Some(real) = crate::util::find_bin("tmux") else { return };
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("tmux");
        std::fs::write(&bin, format!("#!/bin/sh\nexec '{real}' -S '{}/s' -f /dev/null \"$@\"\n", dir.path().display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bin = bin.to_string_lossy();
        for name in ["api", "api\\;", "keep"] { assert_eq!(run(&bin, &["new-session", "-d", "-s", name, "sleep 30"], secs(10)).await.code, 0); }
        let names = || async { let mut v: Vec<String> = tmux_list(&bin).await.unwrap().into_iter().map(|s| s.name).collect(); v.sort(); v };
        let before = names().await;
        let renamed = run(&bin, &["rename-session", "-t", &tmux_word("=api;"), &tmux_word("web;")], secs(10)).await;
        let between = names().await;
        let killed = run(&bin, &["kill-session", "-t", &tmux_word("=web;")], secs(10)).await;
        let after = names().await;
        run(&bin, &["kill-server"], secs(10)).await;
        assert_eq!(before, ["api", "api;", "keep"]);
        assert_eq!((renamed.code, killed.code), (0, 0), "{}{}", renamed.stderr, killed.stderr);
        assert_eq!((between, after), (vec!["api".to_string(), "keep".into(), "web;".into()], vec!["api".to_string(), "keep".into()]));
        assert_eq!(attach_args(Mux::Tmux, "tmux", &Raw { id: "api;".into(), ..Default::default() }, ""), ["-u", "attach-session", "-t", "=api\\;"]);
    }
    #[tokio::test]
    async fn tmux_lists_sessions_and_panes_in_one_start() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, starts) = counted(dir.path(), "spanes\\t1\\t2\\t1\\t1\\nssp ace\\t3\\t4\\t0\\t1\\nppanes\\t0.0\\t42\\t/a\\t1\\t1\\npsp ace\\t1.0\\t43\\t/b\\t1\\t1\\n");
        let v = tmux_list(&bin).await.unwrap();
        assert_eq!(v.iter().map(|s| (s.name.as_str(), s.root_pids[0], s.cwd.as_deref().unwrap())).collect::<Vec<_>>(), [("panes", 42, "/a"), ("sp ace", 43, "/b")]);
        assert_eq!(starts(), 1);
    }
    #[test]
    fn rex_keeps_block_to_window_mapping() {
        let s = rex_session(&json!({"session_id":"session:s","label":"project"}), &[
            json!({"block_id":"block:a", "window_id":"window:one"}),
            json!({"block_id":"block:b", "window_id":"window:one"}),
            json!({"block_id":"block:c", "window_id":"window:two"}),
        ]);
        assert_eq!(s.windows, Some(2));
        assert_eq!(s.rex_windows["block:b"], "window:one");
        assert_eq!(s.rex_windows["block:c"], "window:two");
        let inspect = json!({"session_id": "session:s", "active_window_id": "window:two", "windows": [
            {"window_id": "window:one", "focused_block_id": "block:a"}, {"window_id": "window:two", "focused_block_id": "block:c"}]});
        assert_eq!(rex_active_block(&inspect), Some(("block:c".into(), "window:two".into())));
        assert_eq!(rex_active_block(&json!({})), None);
    }

    #[test]
    fn tmux_pid_and_target_stay_paired() {
        let sessions = tmux_parse("app space\t1\t2\t1\t1", "app space\t0.0\t-\t/a\t1\t0\napp space\t0.1\t42\t/a\t1\t1");
        assert_eq!(sessions[0].root_pids, [42]);
        assert_eq!(sessions[0].targets, ["0.1"]);
    }

    #[test]
    fn tmux_attach_picks_a_pane_only_if_it_exists() {
        let s = Raw { id: "api".into(), targets: vec!["1.0".into()], ..Default::default() };
        assert_eq!(attach_args(Mux::Tmux, "tmux", &s, "1.0"), ["-u", "attach-session", "-t", "=api", ";", "select-window", "-t", "=api:1", ";", "select-pane", "-t", "=api:1.0"]);
        assert_eq!(attach_args(Mux::Tmux, "tmux", &s, "9.9; kill-server"), ["-u", "attach-session", "-t", "=api"]);
    }
}
