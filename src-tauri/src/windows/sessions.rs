//! The Sessions tab on Windows: tmux inside WSL. Windows itself has no terminal whose sessions
//! outlive their window, so without WSL there is nothing to list and page.rs leaves the tab out.
//!
//! Only distributions that already run are asked. Asking one keeps it awake, and WSL stops an idle
//! one after 15 s to give its memory back, so one with no sessions is asked every 30 s only.
use crate::sources::TermSpec;
use crate::state::Ctx;
use crate::util::{now_ms, run_env, secs, ApiErr, ApiResult, Get, Out};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ};

#[derive(Debug, Clone, Default, PartialEq)]
struct Session { name: String, created: i64, active: i64, attached: bool, windows: usize, panes: usize, cwd: Option<String>, agents: Vec<&'static str> }

/// What one distribution last said
#[derive(Clone)]
struct Answer { at: Instant, sessions: Result<Vec<Session>, Trouble> }
#[derive(Clone, Debug, PartialEq)]
enum Trouble { NoTmux, Other(String) }

#[derive(Default)]
pub struct Sessions {
    answers: Mutex<HashMap<String, Answer>>,
    looked: Mutex<Option<(Instant, Value)>>,
}

fn wsl() -> String { format!("{}\\System32\\wsl.exe", std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())) }

/// The distributions this user has, from where WSL keeps them. Without WSL, wsl.exe is a stub that
/// offers to install it, so it isn't run to find out. Docker's and Podman's own aren't the user's.
pub fn distributions() -> Vec<String> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (mut out, mut key): (Vec<String>, HKEY) = (vec![], null_mut());
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(r"Software\Microsoft\Windows\CurrentVersion\Lxss").as_ptr(), 0, KEY_READ, &mut key) } != 0 { return out; }
    for i in 0.. {
        let (mut id, mut n) = ([0u16; 256], 256u32);
        if unsafe { RegEnumKeyExW(key, i, id.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) } != 0 { break; }
        let (mut name, mut bytes) = ([0u16; 512], 1024u32);
        if unsafe { RegGetValueW(key, id.as_ptr(), wide("DistributionName").as_ptr(), RRF_RT_REG_SZ, null_mut(), name.as_mut_ptr().cast(), &mut bytes) } != 0 { continue; }
        out.push(String::from_utf16_lossy(&name[..(bytes as usize / 2).saturating_sub(1)]));
    }
    unsafe { RegCloseKey(key) };
    out.retain(|d| !["docker-desktop", "rancher-desktop", "podman-"].iter().any(|x| d.starts_with(x)));
    out
}

/// tmux in a distribution, each argument passed as it is: no shell reads them
fn tmux(distro: &str, args: &[&str]) -> Vec<String> {
    ["--distribution", distro, "--exec", "tmux", "-u"].iter().chain(args).map(|s| s.to_string()).collect()
}
/// A name as tmux's arguments take it: one that ends in ; would end the command there
fn word(name: &str) -> String { name.strip_suffix(';').map_or(name.into(), |s| format!("{s}\\;")) }
async fn ask(args: &[String]) -> Out { run_env(&wsl(), &args.iter().map(String::as_str).collect::<Vec<_>>(), secs(15), &[("WSL_UTF8", "1")]).await }

async fn list(distro: &str) -> Result<Vec<Session>, Trouble> {
    let o = ask(&tmux(distro, &["list-sessions", "-F", "s#{session_name}\t#{session_created}\t#{session_activity}\t#{session_attached}\t#{session_windows}", ";",
        "list-panes", "-a", "-F", "p#{session_name}\t#{window_active}#{pane_active}\t#{pane_current_command}\t#{pane_current_path}"])).await;
    if o.code == 0 { Ok(parse(&o.stdout)) } else { said(&o) }
}

/// tmux fails when its server isn't running, which only means there are no sessions
fn said(o: &Out) -> Result<Vec<Session>, Trouble> {
    let all = format!("{}\n{}", o.stderr, o.stdout);
    if all.contains("no server running") || all.contains("error connecting to") { return Ok(vec![]); }
    Err(if all.contains("exec") && all.contains("No such file") { Trouble::NoTmux } else { Trouble::Other(all.trim().lines().next().unwrap_or("tmux didn't answer").into()) })
}

/// Why WSL couldn't say what runs. When nothing does, it says so in the user's language and fails too,
/// so only an answer that never came or one with WSL's own error code counts
fn no_answer(o: &Out) -> Option<String> {
    let all = format!("{}\n{}", o.stderr, o.stdout).replace('\0', "");
    (o.code != 0 && (o.stdout.is_empty() && !o.stderr.is_empty() || all.contains("Wsl/"))).then(|| all.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn parse(out: &str) -> Vec<Session> {
    let mut all: Vec<Session> = vec![];
    for l in out.lines() {
        let (kind, f) = (l.get(..1).unwrap_or(""), l.get(1..).unwrap_or("").split('\t').collect::<Vec<_>>());
        let n = |i: usize| f[i].parse::<i64>().unwrap_or(0);
        match kind {
            "s" if f.len() == 5 => all.push(Session { name: f[0].into(), created: n(1) * 1000, active: n(2) * 1000, attached: n(3) > 0, windows: n(4) as usize, ..Default::default() }),
            "p" if f.len() == 4 => {
                let Some(s) = all.iter_mut().find(|s| s.name == f[0]) else { continue };
                s.panes += 1;
                if (f[1] == "11" || s.cwd.is_none()) && !f[3].is_empty() { s.cwd = Some(f[3].into()); }
                if let Some(a) = crate::detect::agent_of(f[2]) { if !s.agents.contains(&a) { s.agents.push(a); } }
            }
            _ => {}
        }
    }
    all
}

impl Sessions {
    pub fn quiet(_: &str) -> bool { false }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { return Ok(c.demo_data.get("sessions")); }
        if let Some((at, v)) = &*self.looked.lock().unwrap() {
            let some = v["sessions"].as_array().is_some_and(|s| !s.is_empty());
            if at.elapsed() < Duration::from_secs(if some { 5 } else { 30 }) || c.settings.tab_hidden("sessions") { return Ok(v.clone()); }
        }
        let have = distributions();
        // it says so in words when none runs, so only names it could mean count; an old wsl.exe answers in UTF-16
        let o = if have.is_empty() { Out::default() } else { ask(&["--list", "--running", "--quiet"].map(String::from)).await };
        let (out, trouble) = (o.stdout.replace('\0', ""), no_answer(&o));
        let running: Vec<String> = have.into_iter().filter(|d| out.lines().any(|l| l.trim() == d)).collect();
        self.answers.lock().unwrap().retain(|d, _| running.contains(d));
        for d in &running {
            let known = self.answers.lock().unwrap().get(d).is_some_and(|a| a.sessions.as_ref().map_or(true, Vec::is_empty) && a.at.elapsed() < Duration::from_secs(29));
            if known { continue; }
            let sessions = list(d).await;
            self.answers.lock().unwrap().insert(d.clone(), Answer { at: Instant::now(), sessions });
        }
        let idle_hours = c.settings.get()["idleAfterHours"].as_f64().unwrap_or(0.0);
        let (mut sessions, mut muxes) = (vec![], vec![]);
        if let Some(e) = trouble { muxes.push(json!({ "mux": "wsl", "label": "WSL", "available": true, "error": e })); }
        for d in &running {
            let Some(a) = self.answers.lock().unwrap().get(d).cloned() else { continue };
            let mut m = json!({ "mux": format!("tmux:{d}"), "label": format!("tmux · {d}"), "available": a.sessions != Err(Trouble::NoTmux) });
            if let Err(Trouble::Other(e)) = &a.sessions { m["error"] = json!(e); }
            muxes.push(m);
            for s in a.sessions.unwrap_or_default() {
                let idle = !s.attached && idle_hours > 0.0 && (now_ms() - s.active) as f64 >= idle_hours * 3_600_000.0;
                sessions.push(json!({
                    "mux": format!("tmux:{d}"), "id": s.name, "name": s.name, "key": format!("tmux:{d}:{}", s.name), "state": "running", "attached": s.attached,
                    "createdAt": s.created, "lastActive": s.active, "windows": s.windows, "panes": s.panes, "cwd": s.cwd, "branch": null, "github": null,
                    "agents": s.agents, "agentState": null, "ports": [], "idle": idle, "canOpen": true, "canShow": false, "canKill": true, "canRename": true,
                }));
            }
        }
        let v = json!({ "sessions": sessions, "muxes": muxes });
        *self.looked.lock().unwrap() = Some((Instant::now(), v.clone()));
        Ok(v)
    }

    /// Ask again now, whatever was known
    async fn rescan(&self, c: &Ctx) {
        self.answers.lock().unwrap().clear();
        *self.looked.lock().unwrap() = None;
        let _ = self.scan(c).await;
    }

    /// The distribution and the name of a session from the last scan, or from a new one
    async fn find(&self, c: &Ctx, p: &Value) -> ApiResult<(String, String)> {
        let get = || {
            let d = p.str_of("mux").strip_prefix("tmux:")?;
            let s = self.answers.lock().unwrap().get(d)?.sessions.as_ref().ok()?.iter().find(|s| s.name == p.str_of("id"))?.name.clone();
            Some((d.to_string(), s))
        };
        if get().is_none() { self.rescan(c).await; }
        get().ok_or_else(|| ApiErr::gone("That session is gone"))
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        if !matches!(name, "kill" | "rename") { return Err(crate::sources::unknown()); }
        let (distro, id) = self.find(c, p).await?;
        let target = word(&format!("={id}"));
        let o = if name == "kill" { ask(&tmux(&distro, &["kill-session", "-t", &target])).await } else {
            // tmux turns . and : into _ (they separate window and pane); say so instead
            let new = p.str_of("name").trim();
            if new.is_empty() || new.chars().count() > 100 || new.contains(['.', ':']) || new.chars().any(char::is_control) { return Err(ApiErr::bad("Names need 1 to 100 characters, without . or :")); }
            ask(&tmux(&distro, &["rename-session", "-t", &target, "--", &word(new)])).await
        };
        self.rescan(c).await;
        if o.code == 0 { return Ok(json!({})); }
        Err(ApiErr::new(500, [o.stderr.trim(), o.stdout.trim(), "tmux couldn't do that"].into_iter().find(|s| !s.is_empty()).unwrap()))
    }

    /// Attaches in Hunt's own terminal
    pub async fn terminal(&self, c: &Ctx, p: &Value) -> ApiResult<Option<TermSpec>> {
        let (distro, id) = self.find(c, p).await?;
        Ok(Some(TermSpec { file: wsl(), args: tmux(&distro, &["attach-session", "-t", &word(&format!("={id}"))]), ..Default::default() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tmux_and_tells_no_sessions_from_no_tmux() {
        let s = parse("sdev\t1700000000\t1700000100\t1\t2\nsmy work\t1700000000\t1700000000\t0\t1\npdev\t01\tzsh\t/tmp\npdev\t11\tclaude\t/home/me/app\npmy work\t11\tnode\t/srv\npgone\t11\tsh\t/\n");
        assert_eq!(s[0], Session { name: "dev".into(), created: 1700000000000, active: 1700000100000, attached: true, windows: 2, panes: 2, cwd: Some("/home/me/app".into()), agents: vec!["Claude Code"] });
        assert_eq!((s.len(), s[1].name.as_str(), s[1].attached, s[1].panes), (2, "my work", false, 1));
        let e = |stderr: &str| said(&Out { code: 1, stderr: stderr.into(), ..Default::default() });
        assert_eq!(e("no server running on /tmp/tmux-1000/default"), Ok(vec![]));
        assert_eq!(e("error connecting to /tmp/tmux-0/default (No such file or directory)"), Ok(vec![]));
        assert_eq!(e("<3>WSL (12 - Relay) ERROR: CreateProcessCommon:818: execvpe(tmux) failed: No such file or directory"), Err(Trouble::NoTmux));
        assert_eq!(e("timed out"), Err(Trouble::Other("timed out".into())));
    }

    #[test]
    fn tells_nothing_running_from_wsl_failing() {
        let o = |code, stdout: &str, stderr: &str| no_answer(&Out { code, stdout: stdout.into(), stderr: stderr.into() });
        assert_eq!((o(0, "Ubuntu\r\n", ""), o(-1, "There are no running distributions.\r\n", "")), (None, None));
        assert_eq!(o(-1, "", "timed out").as_deref(), Some("timed out"));
        assert_eq!(o(-1, "Catastrophic failure\r\nError code: Wsl/Service/E_UNEXPECTED\r\n", "").as_deref(), Some("Catastrophic failure Error code: Wsl/Service/E_UNEXPECTED"));
    }

    #[test]
    fn a_semicolon_at_the_end_stays_in_the_name() {
        assert_eq!(["=foo;", "a;b", ";", r"x\;", ""].map(word), [r"=foo\;", "a;b", r"\;", r"x\\;", ""]);
    }
}
