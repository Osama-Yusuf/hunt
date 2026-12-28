//! Agents tab: every coding agent running on this Mac (Claude Code, Codex, OpenCode...),
//! what it's doing and where it lives, so you can jump straight to it.
//!
//! An agent is a process whose name is a known CLI agent and whose parent isn't one
//! (that skips Claude Code's own helpers and sub-processes). Where it lives comes from
//! its ancestors: a multiplexer pane Hunt already lists (tmux pane, Herdr terminal),
//! else the terminal app it runs in (Ghostty, iTerm...). Claude Code's state is its own:
//! ~/.claude/sessions/<pid>.json (see detect::ClaudeStates).
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
use crate::detect::{agent_of, app_from_path, git_branch};
use crate::state::Ctx;
use crate::table::Table;
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
use crate::util::{basename, now_ms, pid_of, round1, run, secs, ApiErr, ApiResult};
#[cfg(not(target_os = "macos"))]
use crate::other::libc;
#[cfg(target_os = "macos")]
use super::worktrees;
#[cfg(not(target_os = "macos"))]
#[path = "../other/coding.rs"]
mod elsewhere;
use regex_lite::Regex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
pub struct Coding {
    last: Mutex<Vec<Value>>,
    /// Worktrees: when listed and the list (read by a remove without waiting on a listing)
    wt: Mutex<(i64, Vec<Value>)>,
    /// each repo's merged PRs from GitHub; held while listing, so listings don't overlap
    prs: tokio::sync::Mutex<HashMap<String, (i64, HashMap<String, String>)>>,
}

/// Skip app binaries named like an agent (Claude.app itself, Claude Code's own helper app), but not the
/// agents desktop apps bundle: Claude's under Application Support/Claude/claude-code/, Codex's in Codex.app's Resources
fn bundled(comm: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    comm.contains(".app/") && !R.get_or_init(|| Regex::new(r"/claude-code/[^/]+/|/Codex\.app/Contents/Resources/").unwrap()).is_match(comm)
}

#[cfg(target_os = "macos")]
fn agent(p: &crate::table::Proc) -> Option<&'static str> { agent_of(&p.comm).filter(|a| *a != "Claude Code" || !service(p.pid)) }
/// `claude daemon run`, Claude Code's service for background sessions: only its arguments tell it from a session
#[cfg(target_os = "macos")]
fn service(pid: i32) -> bool { crate::procs::argv(pid).is_some_and(|a| a.get(1).is_some_and(|x| x == "daemon")) }
#[cfg(not(target_os = "macos"))]
use elsewhere::agent;

fn is_agent(t: &Table, pid: i32) -> bool {
    t.get(&pid).is_some_and(|p| !bundled(&p.comm) && !p.comm.contains(" bg-") && agent(p).is_some())
}

/// Agents: agent processes whose parent isn't one, by pid
pub fn agent_pids(t: &Table) -> Vec<i32> {
    let mut v: Vec<i32> = t.keys().copied().filter(|pid| is_agent(t, *pid) && !is_agent(t, t[pid].ppid)).collect();
    v.sort();
    v
}

/// Kids by pid in pid order, so a tree walk lists processes in a stable order
fn children(t: &Table) -> HashMap<i32, Vec<i32>> {
    let mut k = crate::table::children(t);
    for v in k.values_mut() { v.sort(); }
    k
}

/// The process right under the terminal app on the way up from `pid`: it holds the tab's own tty.
/// A broken chain (a parent gone mid-scan) falls back to `pid` itself
fn tab_root(t: &Table, pid: i32, app: i32) -> i32 {
    let mut cur = pid;
    for _ in 0..40 {
        match t.get(&cur) { Some(p) if p.ppid == app => return cur, Some(p) if p.ppid > 1 => cur = p.ppid, _ => break }
    }
    pid
}

/// Where it lives: the multiplexer pane above it, else the terminal app, else how it was left
pub fn where_of(t: &Table, pid: i32, panes: &HashMap<i32, Value>) -> Value {
    // Claude Code's background sessions run under its own helper app; keep climbing past it
    // to the session that started it, so Jump lands in that session's terminal
    let (mut w, mut bg) = (None, false);
    let mut cur = Some(pid);
    for _ in 0..40 {
        let Some(c) = cur.filter(|c| *c != 1) else { break };
        if w.is_some() { break; }
        if let Some(pane) = panes.get(&c) { w = Some(pane.clone()); }
        else {
            match t.get(&c).and_then(|p| app_from_path(&p.comm)) {
                Some("ClaudeCode") => bg = true,
                Some(app) if c != pid => w = Some(json!({ "app": app, "pid": c.to_string() })),
                _ => {}
            }
        }
        cur = t.get(&c).map(|p| p.ppid);
    }
    if bg { let mut x = w.unwrap_or(json!({})); x["background"] = json!(true); return x; }
    w.unwrap_or_else(|| {
        // no pane, no terminal app: its parent is gone or it was started by a script
        let parent = t.get(&pid).and_then(|p| t.get(&p.ppid));
        json!({ "detached": parent.is_none(), "parent": parent.map(|p| basename(&p.comm).to_string()).filter(|x| !x.is_empty()) })
    })
}

#[cfg(target_os = "macos")]
fn agent_location(t: &Table, pid: i32, panes: &HashMap<i32, Value>, sessions: &[super::sessions::Session]) -> Value {
    let location = where_of(t, pid, panes);
    if location["mux"].is_string() { return location; }
    let Some((s, target)) = super::focus::process_pane(t, pid, sessions, location["app"].as_str()) else { return location };
    let mut pane = json!({ "mux": s.public["mux"], "id": s.raw.id, "name": s.raw.name, "target": target });
    if location["background"] == true { pane["background"] = json!(true); }
    pane
}

fn bad(msg: impl Into<String>) -> ApiErr { ApiErr::bad(msg) }

impl Coding {
    /// Folders something is working in now: agents' and dev servers'
    #[cfg(target_os = "macos")]
    fn busy(&self, c: &Ctx) -> Vec<String> {
        let mut v: Vec<String> = self.last().iter().filter_map(|a| a["cwd"].as_str().map(String::from)).collect();
        v.extend(c.ports().iter().filter_map(|p| p["scriptPath"].as_str().map(String::from)));
        v
    }

    pub fn last(&self) -> Vec<Value> { self.last.lock().unwrap().clone() }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { return Ok(c.demo_data.get("coding")); }
        let t = c.table();
        let kids = children(&t);
        #[cfg(not(target_os = "macos"))]
        let kids = elsewhere::apart(&t, kids);
        #[cfg(target_os = "macos")]
        let (panes, sessions) = {
        // shell pid of each multiplexer pane Hunt lists -> the session (and tmux pane)
        let mut panes: HashMap<i32, Value> = HashMap::new();
        let sessions = c.sources.sessions.last();
        for s in &sessions {
            for (i, pid) in s.raw.root_pids.iter().enumerate() {
                panes.insert(*pid, json!({ "mux": s.public["mux"], "id": s.public["id"], "name": s.public["name"], "target": s.raw.targets.get(i) }));
            }
        }
        (panes, sessions)
        };
        let mut by_pid: HashMap<String, Vec<u64>> = HashMap::new();
        for p in c.ports() { if let (Some(pid), Some(port)) = (p["pid"].as_str(), p["port"].as_u64()) { by_pid.entry(pid.into()).or_default().push(port); } }
        let last: Vec<Value> = crate::util::aside(|| agent_pids(&t).into_iter().map(|pid| {
            let p = &t[&pid];
            // everything it started: servers, shells, MCP servers
            let tree = crate::table::tree(pid, &kids);
            let agent = agent(p).unwrap_or("Agent");
            let claude = agent == "Claude Code";
            let state = if claude { c.claude.state(pid) } else { Value::Null };
            let state = if state.is_object() { state } else { Value::Null };
            let cwd = crate::procs::cwd(pid).map(|d| d.to_string_lossy().into_owned());
            let name = state["name"].as_str().filter(|n| !n.is_empty()).map(String::from)
                .unwrap_or_else(|| cwd.as_deref().map(|d| basename(d).to_string()).unwrap_or_else(|| agent.to_string()));
            #[cfg(target_os = "macos")]
            let place = agent_location(&t, pid, &panes, &sessions);
            #[cfg(not(target_os = "macos"))]
            let place = elsewhere::where_of(&t, pid);
            let mut ports: Vec<u64> = tree.iter().flat_map(|x| by_pid.get(&x.to_string()).cloned().unwrap_or_default()).collect();
            ports.sort();
            ports.dedup();
            let sum = |f: fn(&crate::table::Proc) -> f64| round1(tree.iter().filter_map(|x| t.get(x)).map(f).sum());
            json!({
                "pid": pid.to_string(), "agent": agent, "name": name, "state": state,
                "branch": cwd.as_deref().and_then(git_branch), "cwd": cwd,
                "sessionId": if claude { c.claude.session_id(pid) } else { None },
                "where": place, "startedAt": p.started_at,
                "cpu": sum(|p| p.cpu), "memMB": sum(|p| p.mem_mb),
                "processes": tree.len(),
                "pids": tree.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
                "ports": ports,
            })
        }).collect());
        *self.last.lock().unwrap() = last.clone();
        Ok(json!({ "agents": last }))
    }

    async fn find(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let pid = pid_of(&p["pid"]).map(|x| x.to_string()).unwrap_or_default();
        let get = || self.last.lock().unwrap().iter().find(|a| a["pid"] == json!(pid)).cloned();
        if get().is_none() { let _ = self.scan(c).await; }
        get().ok_or_else(|| ApiErr::gone("That agent is gone"))
    }

    pub(super) fn quiet(name: &str) -> bool {
        name == "worktrees"
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        #[cfg(target_os = "macos")]
        let here = || Ok(json!({ "here": true }));
        source_action! { name;
            #[cfg(target_os = "macos")]
            // Jump: the terminal tab it lives in. { here: true } when there's none to go to (Hunt opens it itself)
            "focus" => {
                let a = self.find(c, p).await?;
                let w = &a["where"];
                if let Some(mux) = w["mux"].as_str() {
                    if !matches!(mux, "tmux" | "herdr" | "rex") { return here(); }
                    let s = c.sources.sessions.find(c, w).await?;
                    return super::focus::session(c, &s.raw, w["target"].as_str(), super::focus::Action::Jump).await;
                }
                let app = w["app"].as_str().ok_or_else(|| bad("Could not identify the terminal app"))?;
                // the tab's tty is the one under the terminal app; wrappers like atuin pty-proxy give the agent an inner one
                let tab = pid_of(&a["pid"]).zip(pid_of(&w["pid"])).map(|(pid, app)| tab_root(&c.table(), pid, app).to_string()).unwrap_or_default();
                let mut tty = None;
                for pid in [tab.as_str(), a["pid"].as_str().unwrap_or("")] { // no tty up there: the agent's own
                    let ps = run("/bin/ps", &["-o", "tty=", "-p", pid], secs(5)).await;
                    tty = Some(ps.stdout.trim()).filter(|t| t.starts_with("ttys")).map(|t| format!("/dev/{t}"));
                    if tty.is_some() { break; }
                }
                super::focus::app(app, a["cwd"].as_str(), a["name"].as_str().unwrap_or(""), tty.as_deref()).await?;
                Ok(json!({}))
            }
            #[cfg(target_os = "macos")]
            "worktrees" => {
                if c.demo { return Ok(json!({ "worktrees": [] })); }
                let mut prs = self.prs.lock().await;
                if p["fresh"] == true || now_ms() - self.wt.lock().unwrap().0 > 30_000 {
                    let busy = self.busy(c);
                    let mut dirs = busy.clone();
                    dirs.extend(tokio::task::spawn_blocking(worktrees::transcript_dirs).await.unwrap_or_default());
                    let repos = worktrees::repos(&dirs).await;
                    let list = worktrees::list(&repos, &busy, &mut prs, now_ms()).await;
                    *self.wt.lock().unwrap() = (now_ms(), list);
                }
                drop(prs);
                Ok(json!({ "worktrees": self.wt.lock().unwrap().1 }))
            }
            #[cfg(target_os = "macos")]
            "worktreeRemove" => {
                if c.demo { return Err(bad("Not in the demo")); }
                let w = self.wt.lock().unwrap().1.iter().find(|w| w["path"] == p["path"]).cloned().ok_or_else(|| ApiErr::gone("List the worktrees again"))?;
                worktrees::remove(&w, &self.busy(c)).await.map_err(bad)?;
                self.wt.lock().unwrap().1.retain(|x| x["path"] != w["path"]);
                Ok(json!({}))
            }
            "stop" => {
                match self.find(c, p).await {
                    Ok(a) => stop_agent(&a, p)?,
                    Err(_) if pid_of(&p["pid"]).is_some_and(process_exited) => {}
                    Err(e) => return Err(e),
                }
                Ok(json!({}))
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn process_exited(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) }
}
#[cfg(not(target_os = "macos"))]
fn process_exited(pid: i32) -> bool { crate::procs::read(pid).is_none() }

fn stop_agent(a: &Value, p: &Value) -> ApiResult<()> {
    let pid = pid_of(&a["pid"]).ok_or_else(|| bad("Invalid PID"))?;
    let sig = if p["force"].as_bool().unwrap_or(false) { libc::SIGKILL } else { libc::SIGTERM };
    let started = match &p["startedAt"] {
        Value::Null => a["startedAt"].as_i64(),
        Value::String(s) => s.parse().ok(),
        value => value.as_i64(),
    };
    #[cfg(target_os = "macos")]
    let sent = crate::procs::with_selected(pid, started, || super::apps::signal(pid, sig));
    #[cfg(target_os = "linux")]
    let sent = crate::procs::signal_selected(pid, started, sig);
    #[cfg(windows)]
    let sent = elsewhere::stop(pid, started, sig);
    sent
        .or_else(|e| if process_exited(pid) { Ok(()) } else { Err(e) })
}

#[cfg(test)]
mod tests {
    #[test]
    fn tab_root_climbs_past_a_pty_wrapper() {
        use crate::table::Proc;
        let t: Table = [(87717, 86975), (86975, 86590), (86590, 86589), (86589, 86586)]
            .into_iter().map(|(pid, ppid)| (pid, Proc { pid, ppid, ..Default::default() })).collect();
        assert_eq!(super::tab_root(&t, 87717, 86586), 86589);
        assert_eq!(super::tab_root(&t, 86589, 86586), 86589);
        assert_eq!(super::tab_root(&t, 87717, 999), 87717); // never reaches the app: the agent's own tty
    }

    use super::*;
    use crate::table::Proc;
    #[cfg(target_os = "macos")]
    #[test]
    fn stop_rejects_reused_agent_pid() {
        let mut child = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let agent = json!({ "pid": child.id().to_string(), "startedAt": now_ms() });
        let result = stop_agent(&agent, &json!({ "startedAt": 1 }));
        let _ = child.kill();
        child.wait().unwrap();
        assert!(result.is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn round3_home_string_rejects_reused_agent_pid() {
        let mut child = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let pid = child.id() as i32;
        let started = crate::procs::start_time(pid).unwrap() * 1000;
        let agent = json!({ "pid": pid, "startedAt": started });
        let result = stop_agent(&agent, &json!({ "startedAt": "1" }));
        let _ = child.kill();
        child.wait().unwrap();
        assert!(result.is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn round3_exited_agent_is_already_stopped() {
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let agent = json!({ "pid": child.id(), "startedAt": 1 });
        child.wait().unwrap();
        stop_agent(&agent, &json!({})).unwrap();
    }

    fn table(rows: &[(i32, i32, &str)]) -> Table {
        rows.iter().map(|(pid, ppid, comm)| (*pid, Proc { pid: *pid, ppid: *ppid, comm: comm.to_string(), ..Default::default() })).collect()
    }
    #[test]
    fn agents_bundled_in_desktop_apps_count_the_apps_hosting_them_do_not() {
        let s = "/Users/me/Library/Application Support/Claude/claude-code/2.1.331/5cdc5c10ac5c/claude.app/Contents/MacOS/claude";
        let t = table(&[
            (100, 1, "/Applications/Claude.app/Contents/MacOS/Claude"),
            (101, 100, "/Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper"),
            (102, 101, s), // Claude desktop's Code tab
            (200, 1, "/Applications/Codex.app/Contents/MacOS/Codex"),
            (201, 200, "/Applications/Codex.app/Contents/Resources/codex"), // Codex desktop
            (300, 1, "/Users/me/.local/share/claude/ClaudeCode.app/Contents/MacOS/claude"), // Claude Code's own helper
            (400, 1, "claude"), // a terminal session
            (401, 400, "claude bg-pty-host"), // its helper: part of session 400
            (500, 1, "/Users/me/.local/share/claude/versions/2.1.322"), // the native install
        ]);
        assert_eq!(agent_pids(&t), [102, 201, 400, 500]);
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn claude_codes_service_is_not_an_agent_and_its_sessions_are() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["daemon", "session"] { std::fs::write(dir.path().join(f), "").unwrap(); }
        // stand-ins that wait on their input, with the arguments a service and a session have
        let run = |arg: &str| std::process::Command::new("/bin/cat").args([arg, "-"]).current_dir(dir.path())
            .stdin(std::process::Stdio::piped()).spawn().unwrap();
        let mut both = [run("daemon"), run("session")];
        let [service, session] = [&both[0], &both[1]].map(|c| c.id() as i32);
        let claude = "/Users/me/.local/bin/claude";
        let found = agent_pids(&table(&[(service, 1, claude), (session, service, claude)]));
        for c in &mut both { c.kill().unwrap(); c.wait().unwrap(); }
        assert_eq!(found, [session]);
    }
    #[test]
    fn where_it_lives() {
        let t = table(&[
            (10, 1, "/Applications/Ghostty.app/Contents/MacOS/ghostty"), (11, 10, "/bin/zsh"), (12, 11, "claude"),
            (20, 1, "/bin/zsh"), (21, 20, "codex"),
            (30, 1, "/x/ClaudeCode.app/Contents/MacOS/claude"), (31, 30, "claude"),
            (41, 999, "codex"),
        ]);
        let panes = HashMap::from([(20, json!({ "mux": "tmux", "id": "api", "name": "api", "target": "0.0" }))]);
        assert_eq!(where_of(&t, 12, &panes), json!({ "app": "Ghostty", "pid": "10" }));
        assert_eq!(where_of(&t, 21, &panes)["target"], "0.0");
        assert_eq!(where_of(&t, 31, &panes), json!({ "background": true }));
        assert_eq!(where_of(&t, 41, &panes), json!({ "detached": true, "parent": null }));
        assert_eq!(where_of(&table(&[(5, 4, "codex"), (4, 1, "/usr/bin/make")]), 5, &panes), json!({ "detached": false, "parent": "make" }));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn ghostty_titles() {
        use super::super::focus::title_score;
        assert_eq!(title_score("✳ storefront", "storefront"), 10);
        assert!(title_score("store", "storefront") > title_score("zsh", "storefront"));
    }
}
