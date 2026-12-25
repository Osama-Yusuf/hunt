//! Which agent or app a process is, from its name; and what the repo it runs in is.
use crate::util::{basename, dirname, home};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const AGENTS: &[(&str, &str)] = &[
    ("claude", "Claude Code"), ("codex", "Codex"), ("gemini", "Gemini CLI"), ("aider", "Aider"),
    ("opencode", "opencode"), ("cursor-agent", "Cursor Agent"), ("amp", "Amp"), ("goose", "Goose"),
    ("droid", "Droid"), ("crush", "Crush"), ("qwen", "Qwen Code"), ("kiro", "Kiro"),
];

/// Outermost bundle wins: ".../Visual Studio Code.app/.../Code Helper.app/..." -> "Visual Studio Code"
pub fn app_from_path(p: &str) -> Option<&str> {
    let i = p.find(".app/")?;
    let start = p[..i].rfind('/')? + 1;
    // Python on a Mac runs from a Python.app in its own framework, Apple's inside Xcode: a tool, not an app
    if p[..i].contains(".framework/") || (p[start..i].starts_with("Xcode") && p.contains("/Python3.framework/")) { return None; }
    (start < i).then(|| &p[start..i])
}

pub(crate) fn in_own_bundle(exe: &Path, own_exe: Option<&Path>) -> bool {
    own_exe.and_then(|p| p.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")))
        .is_some_and(|bundle| exe.starts_with(bundle.join("Contents")))
}

fn versionish(s: &str) -> bool {
    let mut parts = s.split('.');
    let first = parts.next().unwrap_or("");
    let rest: Vec<_> = parts.collect();
    !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit()) && !rest.is_empty()
        && rest.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Elsewhere a program can be "C:/Users/me x/claude.exe", and npm ships Linux a "claude.exe" too: from its last folder on, without the ending
#[cfg(not(target_os = "macos"))]
fn program(comm: &str) -> &str {
    let c = if comm.get(1..3) == Some(":/") { &comm[2..] } else { comm };
    let end = c.len().saturating_sub(4);
    if c.get(end..).is_some_and(|e| e.eq_ignore_ascii_case(".exe")) { &c[..end] } else { c }
}
#[cfg(not(target_os = "macos"))]
#[cfg(test)]
#[test]
fn agents_with_an_ending() {
    for c in ["C:/Users/me x/.local/bin/claude.exe", "claude.exe", "/usr/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe", "C:/Users/me/.local/share/claude/versions/2.1.322.EXE"] { assert_eq!(agent_of(c), Some("Claude Code"), "{c}"); }
    assert_eq!((agent_of("C:/Program Files/nodejs/node.exe"), agent_of("é.exe"), agent_of("exe")), (None, None, None));
}

/// Agent name for a process's name, or None. A path is the whole name (it can hold spaces:
/// ".../Application Support/Claude/claude-code/..."); a retitled process is its first word
/// ("claude bg-pty-host"). ".../claude/versions/2.1.322" -> "claude"
pub fn agent_of(comm: &str) -> Option<&'static str> {
    #[cfg(not(target_os = "macos"))]
    let comm = program(comm);
    let c = if comm.starts_with('/') { comm } else { comm.split(' ').next().unwrap_or("") };
    let mut base = basename(c).to_lowercase();
    if versionish(&base) { base = basename(dirname(dirname(c))).to_lowercase(); }
    AGENTS.iter().find(|(k, _)| *k == base).map(|(_, v)| *v)
}

// ── git ─────────────────────────────────────────────────────────────
/// A plain file's text. A project can hold anything: a pipe would never end, and a huge file would fill memory
pub fn text(f: &Path) -> Option<String> {
    let m = std::fs::metadata(f).ok()?;
    if !m.is_file() || m.len() > 1 << 20 { return None; }
    Some(String::from_utf8_lossy(&std::fs::read(f).ok()?).into_owned())
}

/// .git dir for the repo containing dir (worktrees: .git is a file pointing at the real gitdir)
pub fn git_dir(dir: &str) -> Option<PathBuf> {
    let mut d = Path::new(dir);
    loop {
        if d == Path::new("/") || d.as_os_str().is_empty() { return None; }
        let dot = d.join(".git");
        if let Ok(m) = std::fs::metadata(&dot) {
            if m.is_file() {
                let text = text(&dot)?;
                let target = text.trim().trim_start_matches("gitdir:").trim();
                return Some(d.join(target));
            }
            return Some(dot);
        }
        d = d.parent()?;
    }
}

pub fn git_branch(dir: &str) -> Option<String> {
    let head = text(&git_dir(dir)?.join("HEAD"))?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") { Some(b) => b.to_string(), None => head.chars().take(7).collect() })
}

/// https://github.com/owner/repo for the origin remote, or None if it isn't on GitHub
pub fn github_url(dir: &str) -> Option<String> {
    let mut g = git_dir(dir)?;
    if let Some(common) = text(&g.join("commondir")) { g = g.join(common.trim()); } // worktrees keep config in the main repo
    let config = text(&g.join("config"))?;
    let start = config.find("[remote \"origin\"]")?;
    let section = &config[start + 17..];
    let section = &section[..section.find('[').unwrap_or(section.len())];
    let url = section.lines().find_map(|l| { let (k, v) = l.split_once('=')?; (k.trim() == "url").then(|| v.trim().to_string()) })?;
    let i = url.find("github.com")? + 10;
    let rest = url[i..].trim_start_matches([':', '/']);
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, repo) = rest.split_once('/')?;
    (!owner.is_empty() && !repo.is_empty()).then(|| format!("https://github.com/{owner}/{repo}"))
}

// ── Claude Code's own state ─────────────────────────────────────────
// What a Claude Code session is doing. Two sources Claude Code writes itself (checked live, v2.1.322):
//   ~/.claude/sessions/<pid>.json   status from the agent loop: running -> "busy",
//     requires_action -> "waiting" (a permission prompt or a question), idle -> "idle",
//     "shell" = idle with a background shell still running. Not always rewritten: a
//     session can keep saying "busy" for days after its last turn ended.
//   ~/.claude/projects/<cwd with non-alphanumerics as ->/<sessionId>.jsonl   the transcript.
//     Its last turn event says idle (turn_duration, stop_hook_summary, end_turn) or working
//     (a prompt, a tool call or result, an API request). Other lines get appended while idle.
// Whichever changed last wins; only the status file knows about prompts waiting on you.
#[derive(Debug, PartialEq)]
pub enum Turn { Next(String), Status(&'static str, i64) }

fn parse_ts(s: &str) -> Option<i64> {
    // RFC 3339 with milliseconds, like 2026-11-24T08:13:40.605Z
    let b = s.as_bytes();
    if b.len() < 19 { return None; }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    let mut ms = 0i64;
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits: String = frac.chars().take_while(|c| c.is_ascii_digit()).collect();
        rest = &frac[digits.len()..];
        ms = format!("{:0<3}", &digits[..digits.len().min(3)]).parse().unwrap_or(0);
    }
    let offset = match rest.chars().next() {
        Some('Z') | None => 0,
        Some(c @ ('+' | '-')) => { let h: i64 = rest.get(1..3)?.parse().ok()?; let m: i64 = rest.get(4..6)?.parse().ok()?; (h * 60 + m) * if c == '+' { 1 } else { -1 } }
        _ => return None,
    };
    // days from civil (Howard Hinnant)
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 86400 + h * 3600 + mi * 60 + se) - offset * 60) * 1000 + ms)
}
pub fn parse_time(s: &str) -> Option<i64> { parse_ts(s) }

/// The last turn event of a transcript (its last 256 KB)
pub fn last_turn_event(file: &Path) -> Option<Turn> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file).ok()?;
    let size = f.metadata().ok()?.len();
    let len = size.min(256 * 1024);
    f.seek(SeekFrom::Start(size - len)).ok()?;
    let mut buf = Vec::with_capacity(len as usize);
    f.take(len).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    for line in text.split('\n').rev() {
        let Ok(e) = serde_json::from_str::<Value>(line) else { continue }; // the first line is usually cut
        let t = e["type"].as_str().unwrap_or("");
        if t == "continued-in" { if let Some(n) = e["continuedInSessionId"].as_str() { return Some(Turn::Next(n.to_string())); } }
        let Some(at) = e["timestamp"].as_str().and_then(parse_ts) else { continue };
        let sub = e["subtype"].as_str().unwrap_or("");
        if t == "system" && (sub == "turn_duration" || sub == "stop_hook_summary") { return Some(Turn::Status("idle", at)); }
        if t == "assistant" { return Some(Turn::Status(if e["message"]["stop_reason"] == "end_turn" { "idle" } else { "working" }, at)); }
        if t == "user" || t == "api-request" { return Some(Turn::Status("working", at)); }
    }
    None
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Default)]
struct Cached { mtime: i64, d: Value, sid: Option<String>, key: String, state: Value }

/// Background work a session started and hasn't heard back from: subagents and shells it ran
/// in the background. Read from the transcript as it grows: a launch's tool result, then the
/// task notification that ends it. Only launches since this process started count, so a resumed
/// session doesn't carry tasks its last process lost.
#[derive(Default, Clone)]
pub struct Bg { offset: u64, since: i64, live: Vec<(String, &'static str)> }

impl Bg {
    pub fn feed(&mut self, text: &str, since: i64) {
        // plain substring search: transcripts run to tens of MB and this runs on every change
        fn ids<'a>(line: &'a str, marker: &str) -> Vec<&'a str> {
            line.match_indices(marker).map(|(i, _)| {
                let rest = &line[i + marker.len()..];
                &rest[..rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len())]
            }).filter(|id| !id.is_empty()).collect()
        }
        // a byte cap that never splits a character
        fn cap(s: &str, n: usize) -> &str { let mut n = n.min(s.len()); while !s.is_char_boundary(n) { n -= 1; } &s[..n] }
        for line in text.lines() {
            if line.contains("<task-notification>") {
                // each notice: its id, then whether it's a final status
                for (i, _) in line.match_indices("<task-id>") {
                    let rest = &line[i + 9..];
                    let Some(end) = rest.find("</task-id>") else { continue };
                    let id = &rest[..end];
                    let tail = cap(&rest[end..], 4000);
                    if ["<status>completed<", "<status>failed<", "<status>killed<"].iter().any(|s| tail.contains(s)) { self.live.retain(|(x, _)| x != id); }
                }
                continue;
            }
            // stopping one by hand doesn't always leave a notice
            for m in ["\"name\":\"TaskStop\",\"input\":{\"task_id\":\"", "\"name\":\"KillShell\",\"input\":{\"shell_id\":\""] {
                for id in ids(line, m) { self.live.retain(|(x, _)| x != id); }
            }
            if !line.contains("\"tool_result\"") { continue; }
            let at = line.split("\"timestamp\":\"").nth(1).and_then(|t| t.split('"').next()).and_then(parse_ts).unwrap_or(0);
            if at < since { continue; }
            let mut add = |id: &str, kind| if !self.live.iter().any(|(x, _)| x == id) { self.live.push((id.to_string(), kind)); };
            for (i, _) in line.match_indices("\"text\":\"Async agent launched successfully") {
                let rest = cap(&line[i..], 2000);
                if let Some(id) = rest.find("\\nagentId: ").and_then(|k| ids(&rest[k..], "\\nagentId: ").first().copied()) { add(id, "agent"); }
            }
            for id in ids(line, "\"content\":\"Command running in background with ID: ") { add(id, "shell"); }
        }
    }
    pub fn counts(&self) -> (usize, usize) {
        (self.live.iter().filter(|x| x.1 == "agent").count(), self.live.iter().filter(|x| x.1 == "shell").count())
    }
}

/// Reads what the transcript added since the last call (whole lines only)
fn bg_update(bg: &mut Bg, file: &Path, since: i64) {
    use std::io::{BufRead, Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(file) else { return };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    // rewritten, or a new process resumed it (what the old one left out never reports back): start over
    if size < bg.offset || bg.since != since { *bg = Bg { since, ..Bg::default() }; }
    // ponytail: the first look takes only the tail; a task launched further back than that and
    // still running goes uncounted. Transcripts run to hundreds of MB, and there's one per session.
    let skip = bg.offset == 0 && size > FIRST_LOOK;
    let start = if skip { size - FIRST_LOOK } else { bg.offset };
    if size == start || f.seek(SeekFrom::Start(start)).is_err() { return; }
    // a line at a time, so memory is one line however much is new
    let mut r = std::io::BufReader::with_capacity(1 << 16, f.take(size - start));
    let mut line = Vec::new();
    // the cut line at the start of the tail is dropped; till it ends, the next look starts over
    if skip { match r.read_until(b'\n', &mut line) { Ok(n) if line.ends_with(b"\n") => bg.offset = start + n as u64, _ => return } }
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            // a line still being written waits for the next look
            Ok(n) if n > 0 && line.ends_with(b"\n") => { bg.feed(&String::from_utf8_lossy(&line), since); bg.offset += n as u64; }
            _ => break,
        }
    }
}
const FIRST_LOOK: u64 = 32 << 20;

/// Caches each session's status file and transcript tail by mtime and size
#[derive(Default)]
pub struct ClaudeStates { cache: Mutex<HashMap<i32, Cached>>, root: Option<PathBuf>, bg: Mutex<HashMap<PathBuf, Bg>> }

impl ClaudeStates {
    #[cfg(test)]
    pub fn at(root: PathBuf) -> Self { ClaudeStates { cache: Default::default(), root: Some(root), bg: Default::default() } }

    pub fn prune(&self, live: &crate::table::Table) { self.cache.lock().unwrap().retain(|pid, _| live.contains_key(pid)); }

    /// { status: working | needs-you | idle, since, bgShell, name } or Null
    pub fn state(&self, pid: i32) -> Value {
        let root = self.root.clone().unwrap_or_else(|| home().join(".claude"));
        let f = root.join("sessions").join(format!("{pid}.json"));
        let mut cache = self.cache.lock().unwrap();
        let Ok(st) = std::fs::metadata(&f) else { cache.remove(&pid); return Value::Null };
        // mtime and size: two writes in the same millisecond still differ in size
        let mtime = mtime_ms(&st) ^ ((st.len() as i64) << 44);
        let hit = cache.remove(&pid);
        let fresh_d = !matches!(&hit, Some(h) if h.mtime == mtime);
        let d: Value = if fresh_d { std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({})) } else { hit.as_ref().unwrap().d.clone() };
        // a /clear or compaction continues the session in a new transcript; follow the chain
        let dir = d["cwd"].as_str().map(|cwd| root.join("projects").join(cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>()));
        let mut sid = match (&hit, fresh_d) { (Some(h), false) => h.sid.clone(), _ => None }.or_else(|| d["sessionId"].as_str().map(String::from));
        let mut turn = None;
        let mut tst: Option<std::fs::Metadata> = None;
        if let Some(dir) = &dir {
            for _ in 0..20 {
                let Some(s) = sid.clone() else { break };
                let t = dir.join(format!("{s}.jsonl"));
                tst = std::fs::metadata(&t).ok();
                let Some(m) = &tst else { break };
                let key = format!("{mtime}|{}|{}", mtime_ms(m), m.len());
                if let Some(h) = &hit { if h.sid.as_deref() == Some(&s) && h.key == key {
                    let state = h.state.clone();
                    cache.insert(pid, Cached { mtime, d, sid: Some(s), key, state: state.clone() });
                    return state;
                } }
                turn = last_turn_event(&t);
                match &turn { Some(Turn::Next(n)) => { sid = Some(n.clone()); turn = None; } _ => break }
            }
        }
        let key = match &tst { Some(m) => format!("{mtime}|{}|{}", mtime_ms(m), m.len()), None => format!("{mtime}|undefined|undefined") };
        let status = d["status"].as_str().unwrap_or("");
        let file_status = match status { "busy" => Some("working"), "waiting" => Some("needs-you"), "idle" | "shell" => Some("idle"), _ => None };
        let file_at = d["statusUpdatedAt"].as_i64().or_else(|| d["updatedAt"].as_i64()).unwrap_or(0);
        let mut state = match (turn, file_status) {
            (Some(Turn::Status(s, at)), _) if at > file_at + 2000 => json!({ "status": s, "since": at, "bgShell": false }),
            (_, Some(fs)) => json!({ "status": fs, "since": if file_at > 0 { json!(file_at) } else { Value::Null }, "bgShell": status == "shell" }),
            _ => Value::Null,
        };
        if state.is_object() { state["name"] = d.get("name").filter(|v| v.is_string() && v.as_str() != Some("")).cloned().unwrap_or(Value::Null); }
        // subagents and background shells still out, so "idle" can say it isn't quite done
        if let (true, Some(dir), Some(s)) = (state.is_object(), &dir, &sid) {
            let t = dir.join(format!("{s}.jsonl"));
            let mut all = self.bg.lock().unwrap();
            all.retain(|k, _| k.exists());
            let bg = all.entry(t.clone()).or_default();
            bg_update(bg, &t, d["startedAt"].as_i64().unwrap_or(0));
            let (agents, shells) = bg.counts();
            // Claude Code says itself whether a shell is still out once it's idle; trust that over the transcript
            let shells = if status == "idle" { 0 } else { shells.max(usize::from(state["bgShell"] == true)) };
            if agents + shells > 0 { state["bg"] = json!({ "agents": agents, "shells": shells }); }
        }
        cache.insert(pid, Cached { mtime, d, sid, key, state: state.clone() });
        state
    }

    /// The session id Claude Code wrote for this pid
    pub fn session_id(&self, pid: i32) -> Option<String> {
        let root = self.root.clone().unwrap_or_else(|| home().join(".claude"));
        let t = std::fs::read_to_string(root.join("sessions").join(format!("{pid}.json"))).ok()?;
        serde_json::from_str::<Value>(&t).ok()?["sessionId"].as_str().map(String::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))] // no such pipes there
    #[test]
    fn a_project_cannot_hold_up_its_branch() {
        let d = std::env::temp_dir().join(format!("hunt-git-{}", std::process::id()));
        std::fs::create_dir_all(d.join(".git")).unwrap();
        let head = d.join(".git/HEAD");
        assert!(std::process::Command::new("mkfifo").arg(&head).status().unwrap().success());
        assert_eq!(git_branch(&d.to_string_lossy()), None, "a pipe is never opened");
        std::fs::remove_file(&head).unwrap();
        std::fs::write(&head, "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_branch(&d.to_string_lossy()).as_deref(), Some("main"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn agent_of_reads_paths_titles_and_versioned_installs() {
        // the cases test/coding.test.js pinned for the Node version
        assert_eq!(agent_of("/Users/me/Library/Application Support/Claude/claude-code/2.1.331/x/claude.app/Contents/MacOS/claude"), Some("Claude Code"));
        assert_eq!(agent_of("claude bg-pty-host"), Some("Claude Code"));
        assert_eq!(agent_of("/Users/me/.local/share/claude/versions/2.1.322"), Some("Claude Code"));
        assert_eq!(agent_of("/opt/homebrew/bin/codex"), Some("Codex"));
        assert_eq!(agent_of("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"), None);
        assert_eq!(agent_of("/Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper"), None);
        assert_eq!(agent_of("node"), None);
        assert_eq!(agent_of(""), None);
    }

    #[test]
    fn own_bundle_matches_only_the_running_copy() {
        let own = Path::new("/Applications/Hunt 2.app/Contents/MacOS/hunt");
        let helper = Path::new("/Applications/Hunt 2.app/Contents/Helpers/tool");
        assert!(in_own_bundle(helper, Some(own)));
        assert!(!in_own_bundle(Path::new("/Downloads/Hunt 2.app/Contents/Helpers/tool"), Some(own)));
        assert!(!in_own_bundle(helper, Some(Path::new("/tmp/target/debug/hunt"))));
    }

    #[test]
    fn app_from_path_takes_the_outermost_bundle() {
        assert_eq!(app_from_path("/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/x"), Some("Visual Studio Code"));
        assert_eq!(app_from_path("/usr/bin/node"), None);
        assert_eq!(app_from_path("/opt/homebrew/Cellar/python@3.13/3.13.1/Frameworks/Python.framework/Versions/3.13/Resources/Python.app/Contents/MacOS/Python"), None);
        assert_eq!(app_from_path("/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python"), None);
        assert_eq!(app_from_path("/Applications/Xcode.app/Contents/Developer/Applications/Simulator.app/Contents/MacOS/Simulator"), Some("Xcode"));
        assert_eq!(app_from_path("/Applications/Kit.app/Contents/Frameworks/Python.framework/Versions/3/Resources/Python.app/Contents/MacOS/Python"), Some("Kit"));
        assert_eq!(app_from_path("/x/.app/y"), None);
        assert_eq!(app_from_path("/a/foo.app.bar/x.app/y"), Some("x"));
    }

    #[test]
    fn git_branch_and_github_of_a_real_repo() {
        // A repo of our own with a known branch and remote, so CI's detached checkout can't skew it.
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let d = Cleanup(std::env::temp_dir().join(format!("dd-git-real-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&d.0);
        std::fs::create_dir_all(&d.0).unwrap();
        let dir = d.0.to_str().unwrap();
        let git = |args: &[&str]| {
            // No global or system config: hooks, signing and templates there are the developer's, not ours.
            // GIT_DIR and friends (set when tests run under a git hook) would point at another repo.
            let o = std::process::Command::new("git").env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE")
                .args(["-C", dir, "-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
            assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "feature/smoke"]);
        git(&["remote", "add", "origin", "git@github.com:octo/demo.git"]);
        git(&["commit", "-q", "--allow-empty", "-m", "test: empty"]);
        assert_eq!(git_branch(dir).as_deref(), Some("feature/smoke"));
        assert_eq!(github_url(dir).as_deref(), Some("https://github.com/octo/demo"));
        // Detached HEAD, as on a CI checkout: the short commit id.
        let sha = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "--detach"]);
        assert_eq!(git_branch(dir), Some(sha[..7].to_string()));
        assert_eq!(git_branch("/"), None);
    }

    #[test]
    fn github_url_forms() {
        let d = std::env::temp_dir().join(format!("dd-git-{}", std::process::id()));
        std::fs::create_dir_all(d.join(".git")).unwrap();
        for (url, want) in [("git@github.com:me/app.git", Some("https://github.com/me/app")), ("https://github.com/me/app/", Some("https://github.com/me/app")), ("https://gitlab.com/me/app.git", None)] {
            std::fs::write(d.join(".git/config"), format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {url}\n\tfetch = x\n[branch \"main\"]\n")).unwrap();
            assert_eq!(github_url(d.to_str().unwrap()).as_deref(), want, "{url}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_ts("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(parse_ts("2026-11-24T08:13:40.605Z"), Some(1795508020605));
        assert_eq!(parse_ts("2026-11-24T10:13:40.605+02:00"), Some(1795508020605));
        assert_eq!(parse_ts("nope"), None);
    }

    #[test]
    fn bg_counts_launches_until_their_notice() {
        let mut bg = Bg::default();
        let l = |at: &str, body: &str| format!("{{\"type\":\"user\",\"timestamp\":\"{at}\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",{body}}}]}}}}\n");
        let t = l("2026-01-01T00:00:05.000Z", r#""content":[{"type":"text","text":"Async agent launched successfully. (meta)\nagentId: a1b2 (internal)"}]"#)
            + &l("2026-01-01T00:00:06.000Z", r#""content":"Command running in background with ID: bx9. Output""#)
            + &l("2026-01-01T00:00:07.000Z", r#""content":"grep says: Command running in background with ID: zz""#) // quoted, not a launch
            + &l("2026-01-01T00:00:01.000Z", r#""content":"Command running in background with ID: old1""#); // before this process
        bg.feed("{\"tool_result\",\"timestamp\":\"2026-01-01T00:00:09.000Z\",\"text\":\"Async agent launched successfully"/*cut*/, 0); // no id: ignored
        bg.feed(&format!("\"tool_result\" \"text\":\"Async agent launched successfully x{}", "—".repeat(1000)), 0); // multibyte past the cap
        bg.feed(&t, crate::detect::parse_time("2026-01-01T00:00:02.000Z").unwrap());
        assert_eq!(bg.counts(), (1, 1));
        bg.feed(r#"{"type":"queue-operation","content":"<task-notification>\n<task-id>bx9</task-id>\n<status>completed</status>"}"#, 0);
        assert_eq!(bg.counts(), (1, 0));
        bg.feed(r#"{"content":"<task-notification>\n<task-id>a1b2</task-id>\n<status>killed</status>"}"#, 0);
        assert_eq!(bg.counts(), (0, 0));
        bg.feed(&l("2026-01-01T00:00:08.000Z", r#""content":"Command running in background with ID: dev1. Output""#), 0);
        bg.feed(r#"{"message":{"content":[{"type":"tool_use","name":"TaskStop","input":{"task_id":"dev1"}}]}}"#, 0);
        assert_eq!(bg.counts(), (0, 0));
    }

    #[test]
    fn bg_reads_whole_lines_only() {
        let dir = std::env::temp_dir().join(format!("hunt-bgl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("s.jsonl");
        let launch = |id: &str| format!("{{\"tool_result\",\"timestamp\":\"2026-01-01T00:00:05.000Z\",\"content\":\"Command running in background with ID: {id}. x\"}}");
        std::fs::write(&t, format!("{}\n{}", launch("one"), &launch("two")[..40])).unwrap(); // second still being written
        let mut bg = Bg::default();
        bg_update(&mut bg, &t, 1);
        assert_eq!(bg.counts(), (0, 1));
        std::fs::write(&t, format!("{}\n{}\n", launch("one"), launch("two"))).unwrap();
        bg_update(&mut bg, &t, 1);
        assert_eq!(bg.counts(), (0, 2));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bg_starts_over_when_a_new_process_resumes_the_session() {
        let dir = std::env::temp_dir().join(format!("hunt-bg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("s.jsonl");
        std::fs::write(&t, "{\"tool_result\",\"timestamp\":\"2026-01-01T00:00:05.000Z\",\"text\":\"Async agent launched successfully. x\\nagentId: a1 y\"}\n").unwrap();
        let mut bg = Bg::default();
        bg_update(&mut bg, &t, 1);
        assert_eq!(bg.counts(), (1, 0));
        bg_update(&mut bg, &t, parse_ts("2026-01-01T00:00:10.000Z").unwrap()); // resumed later
        assert_eq!(bg.counts(), (0, 0));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn claude_cache_keeps_only_live_pids() {
        let s = ClaudeStates::default();
        s.cache.lock().unwrap().extend([(7, Cached::default()), (8, Cached::default())]);
        s.prune(&crate::table::Table::from([(8, Default::default())]));
        assert_eq!(s.cache.lock().unwrap().keys().copied().collect::<Vec<_>>(), [8]);
    }

    #[test]
    fn claude_state_follows_the_newer_signal() {
        let root = std::env::temp_dir().join(format!("dd-claude-{}", std::process::id()));
        let proj = root.join("projects/-tmp-app");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        let s = ClaudeStates::at(root.clone());
        assert_eq!(s.state(42), Value::Null);
        // the status file says busy; the transcript ended a turn later: idle wins
        std::fs::write(root.join("sessions/42.json"), r#"{"cwd":"/tmp/app","sessionId":"a","status":"busy","updatedAt":1000,"name":"fix"}"#).unwrap();
        std::fs::write(proj.join("a.jsonl"), "{cut\n{\"type\":\"user\",\"timestamp\":\"1970-01-01T00:00:05Z\"}\n{\"type\":\"system\",\"subtype\":\"turn_duration\",\"timestamp\":\"1970-01-01T00:00:09Z\"}\n").unwrap();
        assert_eq!(s.state(42), json!({ "status": "idle", "since": 9000, "bgShell": false, "name": "fix" }));
        // a /clear continued it in transcript b, which is mid-turn
        std::fs::write(proj.join("a.jsonl"), "{\"type\":\"continued-in\",\"continuedInSessionId\":\"b\"}\n").unwrap();
        std::fs::write(proj.join("b.jsonl"), "{\"type\":\"assistant\",\"message\":{\"stop_reason\":\"tool_use\"},\"timestamp\":\"1970-01-01T00:00:20Z\"}\n").unwrap();
        assert_eq!(s.state(42)["status"], "working");
        // a permission prompt, written after the transcript's last event
        std::fs::write(root.join("sessions/42.json"), r#"{"cwd":"/tmp/app","sessionId":"a","status":"waiting","statusUpdatedAt":30000}"#).unwrap();
        assert_eq!(s.state(42), json!({ "status": "needs-you", "since": 30000, "bgShell": false, "name": null }));
        assert_eq!(s.session_id(42).as_deref(), Some("a"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
