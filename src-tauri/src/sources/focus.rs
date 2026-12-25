//! Select the inner pane, then show the terminal that owns the interactive client.
use super::sessions::{append_tmux_selection, json_of, rex_active_block, Mux, Raw, Session};
use crate::detect::app_from_path;
use crate::procs::{self, TerminalEnv};
use crate::state::Ctx;
use crate::table::Table;
use crate::util::{basename, run, secs, ApiErr, ApiResult, Out};
use serde_json::{json, Value};

/// Where a terminal window's own ttys live
#[cfg(target_os = "macos")]
const TTY: &str = "/dev/tty";
#[cfg(not(target_os = "macos"))]
const TTY: &str = "/dev/pts/";

fn pane_host_matches(host: Option<&str>, mux: Option<Mux>) -> bool {
    match mux {
        Some(Mux::Herdr) => matches!(host, None | Some("Herdr")),
        Some(Mux::Rex) => matches!(host, None | Some("Rex" | "Rex Server")),
        _ => false,
    }
}

fn has_pane_sessions(sessions: &[Session], host: Option<&str>) -> bool {
    sessions.iter().any(|s| pane_host_matches(host, s.raw.mux))
}

// A wrapper may clear its child's environment. Stop at the hosting app so its own
// launch environment cannot point us back to a different terminal.
pub(super) fn process_pane<'a>(table: &crate::table::Table, mut pid: i32, sessions: &'a [Session], host: Option<&str>) -> Option<(&'a Session, Option<String>)> {
    if !has_pane_sessions(sessions, host) { return None; }
    for _ in 0..40 {
        let p = table.get(&pid)?;
        if pid <= 1 { break; }
        if let Some(pane) = environment_pane(&procs::terminal_env(pid), sessions, host) { return Some(pane); }
        pid = p.ppid;
        if table.get(&pid).and_then(|p| app_from_path(&p.comm)).is_some() { break; }
    }
    None
}

// A GUI launched from someone's terminal can inherit all three pane identifiers.
fn environment_pane<'a>(env: &TerminalEnv, sessions: &'a [Session], host: Option<&str>) -> Option<(&'a Session, Option<String>)> {
    if pane_host_matches(host, Some(Mux::Herdr)) {
        if let Some(pane) = herdr_environment_pane(env, sessions) { return Some(pane); }
    }
    if !pane_host_matches(host, Some(Mux::Rex)) { return None; }
    let block = env.rex_block.as_ref()?;
    let s = sessions.iter().find(|s| s.raw.mux == Some(Mux::Rex) && s.raw.rex_windows.contains_key(block))?;
    Some((s, Some(block.clone())))
}

fn herdr_environment_pane<'a>(env: &TerminalEnv, sessions: &'a [Session]) -> Option<(&'a Session, Option<String>)> {
    if let Some(id) = &env.hc_terminal {
        if let Some(s) = sessions.iter().find(|s| s.raw.mux == Some(Mux::Herdr) && s.raw.id == *id && s.raw.herdr_socket.is_none()) {
            return Some((s, None));
        }
    }
    // Pane IDs are only unique within a Herdr server.
    let target = env.herdr_pane.as_ref()?;
    let s = sessions.iter().find(|s| s.raw.mux == Some(Mux::Herdr)
        && s.raw.targets.contains(target)
        && (env.herdr_socket.is_some() && s.raw.herdr_socket == env.herdr_socket
            || env.herdr_socket.is_none() && env.herdr_session.as_ref() == Some(&s.raw.id)))?;
    Some((s, Some(target.clone())))
}

fn checked(out: Out, message: &str) -> ApiResult<()> {
    if out.code == 0 { return Ok(()); }
    let detail = out.stderr.trim();
    Err(ApiErr::bad(if detail.is_empty() { message.to_owned() } else { format!("{message}: {detail}") }))
}

async fn show_app(host: &str, exact: bool, execute: impl AsyncFn(&str, &[&str], std::time::Duration) -> Out) -> ApiResult<()> {
    if exact { return Ok(()); }
    if matches!(host, "Rex" | "Rex Server") { return activate_rex(execute).await; }
    checked(execute("/usr/bin/open", &["-a", host], secs(10)).await, "Could not show the terminal app")
}

const REX_APP: &str = "com.superlogical.rex";

// By bundle id first: "Rex" also names the server's helper app.
async fn activate_rex(execute: impl AsyncFn(&str, &[&str], std::time::Duration) -> Out) -> ApiResult<()> {
    if execute("/usr/bin/open", &["-b", REX_APP], secs(10)).await.code == 0 { return Ok(()); }
    checked(execute("/usr/bin/open", &["-a", "Rex"], secs(10)).await, "Could not show Rex")
}

async fn rex(s: &Raw, block: Option<&str>) -> ApiResult<RexTab> {
    show_rex(s, block, Mux::Rex.bin().as_deref(), run).await
}

// The Rex.app on this Mac: a connected app client on the local unix socket. Remote apps
// connect over the network, so their success would say nothing about the screen in front of the user.
fn local_rex_app(clients: &str) -> Option<String> {
    let d: Value = serde_json::from_str(clients).ok()?;
    let mut apps = d["clients"].as_array()?.iter().filter(|c| c["info"]["kind"] == "app" && c["info"]["platform"] == "macos"
        && c["principal"]["transport"] == "unix" && c["connection_state"] == "connected");
    let one = apps.next()?["client_id"].as_str()?.to_owned();
    apps.next().is_none().then_some(one)
}

#[derive(Debug, PartialEq)]
enum RexTab { Selected, RemoteControlOff, Unknown }

// Rex.app's refusal reads "... is not accepting actions. Turn on Remote Control in its Settings
// under General." Only that phrase: a timeout or other error could be anything, and wrong advice
// is worse than none.
fn remote_control_off(stderr: &str) -> bool {
    let e = stderr.to_lowercase();
    e.contains("not accepting actions")
}

async fn show_rex(s: &Raw, block: Option<&str>, bin: Option<&str>, execute: impl AsyncFn(&str, &[&str], std::time::Duration) -> Out) -> ApiResult<RexTab> {
    let id = &s.id;
    // No target (Sessions' Show in Rex): the session's active tab, asked for now rather than on every scan.
    let active = match (block, bin) {
        (None, Some(bin)) => json_of(&execute(bin, &["session", "inspect", id, "--json", "--autostart=false"], secs(10)).await).and_then(|d| rex_active_block(&d)),
        _ => None,
    };
    let pane = match block { Some(block) => s.rex_windows.get_key_value(block), None => active.as_ref().map(|(block, window)| (block, window)) };
    let mut tab = RexTab::Unknown;
    if let (Some(bin), Some((block, window))) = (bin, pane) {
        let (tab_args, clients_args) = (["focus", "-s", id, "--autostart=false", "--", window], ["client", "ls", "--json", "--autostart=false"]);
        let (focused, clients) = tokio::join!(execute(bin, &tab_args, secs(10)), execute(bin, &clients_args, secs(3)));
        if focused.code == 0 {
            // The app keeps its own selected tab, so server focus alone leaves it where it was.
            // Only this client action picks the tab, and it needs Rex's Remote Control setting.
            // A failed pane focus still leaves the right tab worth selecting, so both run together.
            let app = (clients.code == 0).then(|| local_rex_app(&clients.stdout)).flatten();
            let (session, window_arg) = (format!("session_id={id}"), format!("window_id={window}"));
            let pane_args = ["block", "focus", "-s", id, "-w", window, "--autostart=false", "--", block];
            let select = async {
                let app = app?;
                // A silent app costs up to 1.5s here; Rex's refusal comes back at once.
                Some(execute(bin, &["-C", &app, "do", "--autostart=false", "--timeout=1.5s", "session.select", &session, &window_arg], secs(3)).await)
            };
            let (_, out) = tokio::join!(execute(bin, &pane_args, secs(10)), select);
            if let Some(out) = out {
                if out.code == 0 { tab = RexTab::Selected } else if remote_control_off(&out.stderr) { tab = RexTab::RemoteControlOff }
            }
        }
    }
    // 'show' brings the session's window forward (unminimized), on the tab the app last showed:
    // the one just selected, if session.select worked.
    let script = format!("tell application id \"{REX_APP}\" to show (first session whose id ends with (\"/\" & item 1 of argv))");
    let shown = execute("/usr/bin/osascript", &["-e", "on run argv", "-e", &script, "-e", "end run", id], secs(10)).await.code == 0;
    // Rex raising itself from an Apple event loses to Hunt under macOS cooperative
    // activation and lands second in the window order, so activate it from here every time.
    match activate_rex(execute).await {
        Err(e) if tab == RexTab::Selected || shown => eprintln!("rex jump: session on screen, activation failed: {e:?}"),
        r => r?,
    }
    Ok(tab)
}

#[derive(Clone, Copy)]
pub(super) enum Action { Show, Jump }

impl Action {
    fn allows_tmux_client(self, session: &str, requested: &str) -> bool {
        session == requested || matches!(self, Self::Jump)
    }
}

pub(super) async fn session(c: &Ctx, s: &Raw, target: Option<&str>, action: Action) -> ApiResult<Value> {
    if s.mux == Some(Mux::Tmux) && target.is_some_and(|v| !s.targets.iter().any(|t| t == v)) { return Err(ApiErr::gone("That pane is gone")); }
    let shown = match s.mux {
        Some(Mux::Rex) => if rex(s, target).await? == RexTab::RemoteControlOff { return Ok(json!({"tab": false, "reason": "remote-control"})) } else { true },
        Some(Mux::Tmux) => tmux(c, &s.id, target, action).await?,
        Some(Mux::Herdr) => herdr(c, s, target).await?,
        _ => return Err(ApiErr::bad("Cannot show this session")),
    };
    Ok(if shown { json!({}) } else { json!({"here":true}) })
}

#[derive(Clone, Copy)]
struct Client<'a> { pid: i32, tty: &'a str, session: &'a str }

async fn tmux_client<'a, F: Future<Output = bool>>(output: &'a str, id: &str, action: Action, raise: impl Fn(i32, &'a str, &'a str) -> F) -> Option<Client<'a>> {
    let mut clients: Vec<_> = output.lines().filter_map(|line| {
        let mut fields = line.splitn(3, '\t');
        let pid = fields.next()?.parse::<i32>().ok().filter(|p| *p > 0)?;
        let tty = fields.next()?.trim();
        if !tty.starts_with("/dev/tty") { return None; }
        Some(Client { pid, tty, session: fields.next()? })
    }).filter(|client| action.allows_tmux_client(client.session, id)).collect();
    clients.sort_by_key(|client| client.session != id);
    for client in clients {
        if raise(client.pid, client.session, client.tty).await { return Some(client); }
    }
    None
}

async fn tmux(c: &Ctx, id: &str, pane: Option<&str>, action: Action) -> ApiResult<bool> {
    let bin = Mux::Tmux.bin().ok_or_else(|| ApiErr::gone("tmux is unavailable"))?;
    let list = run(&bin, &["-u", "list-clients", "-F", "#{client_pid}\t#{client_tty}\t#{session_name}"], secs(10)).await;
    let client = tmux_client(&list.stdout, id, action, |pid, session, tty| async move {
        show_client(c, pid, session, Some(tty)).await.unwrap_or(false)
    }).await;
    let Some(client) = client else { return Ok(false) };
    let args = tmux_focus_args(&client, id, pane);
    if !args.is_empty() {
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        checked(run(&bin, &args, secs(10)).await, "Could not select the tmux target")?;
    }
    Ok(true)
}

fn tmux_focus_args(client: &Client<'_>, id: &str, pane: Option<&str>) -> Vec<String> {
    let mut args = vec![];
    if client.session != id {
        args.extend(["switch-client".into(), "-c".into(), client.tty.into(), "-t".into(), format!("={id}:")]);
    }
    if let Some(pane) = pane { append_tmux_selection(&mut args, id, pane); }
    args
}

fn hc_attach_target<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut args = args.strip_prefix(&["attach"])?.iter().copied();
    let mut target = None;
    while let Some(arg) = args.next() {
        match arg {
            "--json" | "--observe" => {}
            "--history" => { args.next()?.parse::<usize>().ok()?; }
            flag if flag.starts_with("--history=") => { flag.strip_prefix("--history=")?.parse::<usize>().ok()?; }
            "--" => {
                let id = target.or_else(|| args.next())?;
                return args.next().is_none().then_some(id);
            }
            value if !value.starts_with('-') && target.is_none() => target = Some(value),
            _ => return None,
        }
    }
    target
}

fn herdr_client<'a>(args: &'a [String], core: bool, env_session: Option<&'a str>) -> Option<&'a str> {
    let args: Vec<_> = args.iter().skip(1).map(String::as_str).collect();
    if core { return hc_attach_target(&args); }
    match args.as_slice() {
        ["session", "attach", name] | ["--session", name] | ["--session", name, "client"] => Some(*name),
        [] | ["client"] => Some(env_session.unwrap_or("default")),
        [flag] | [flag, "client"] => flag.strip_prefix("--session="),
        _ => None,
    }
}

fn herdr_executable(bin: &str, comm: &str, name: &str) -> bool {
    let executable = basename(bin);
    [basename(comm), name].iter().any(|&n| n == executable || (executable == "hc" && n == "herdr-core"))
}

pub(super) struct HerdrViewer {
    pub session: String,
    pid: i32,
    tty: String,
}

fn herdr_viewer_id<'a>(target: &str, core: bool, sessions: impl Iterator<Item = &'a Raw> + Clone) -> Option<&'a str> {
    let sessions = sessions.filter(|s| s.mux == Some(Mux::Herdr));
    if let Some(s) = sessions.clone().find(|s| s.id == target) { return Some(&s.id); }
    if !core || target.is_empty() { return None; }
    let mut named = sessions.filter(|s| s.hc_name.as_deref().unwrap_or(&s.name) == target);
    let session = named.next()?;
    named.next().is_none().then_some(&session.id)
}

pub(super) fn herdr_viewers<'a>(table: &Table, bin: &str, sessions: impl Iterator<Item = &'a Raw> + Clone) -> Vec<HerdrViewer> {
    let core = basename(bin) == "hc";
    let mut viewers: Vec<_> = table.values().filter(|p| herdr_executable(bin, &p.comm, &p.name)).filter_map(|p| {
        let argv = procs::argv(p.pid)?;
        let env = procs::terminal_env(p.pid);
        let target = herdr_client(&argv, core, env.herdr_session.as_deref())?;
        let session = herdr_viewer_id(target, core, sessions.clone())?;
        let tty = crate::fds::describe(p.pid, &[0, 1]).into_iter().filter_map(|fd| fd.path)
            .find(|path| path.starts_with(TTY))?;
        Some(HerdrViewer { session: session.to_owned(), pid: p.pid, tty })
    }).collect();
    viewers.sort_by_key(|v| v.pid);
    viewers
}

pub(super) async fn focus_herdr_pane(bin: &str, s: &Raw, target: Option<&str>) -> ApiResult<()> {
    if let Some(args) = herdr_focus_args(bin, s, target)? {
        checked(run(bin, &args, secs(10)).await, "Could not focus the Herdr pane")?;
    }
    Ok(())
}

fn herdr_focus_args<'a>(bin: &str, s: &'a Raw, target: Option<&'a str>) -> ApiResult<Option<[&'a str; 5]>> {
    let Some(pane) = target.filter(|_| basename(bin) != "hc") else { return Ok(None) };
    if !s.targets.iter().any(|t| t == pane) { return Err(ApiErr::gone("That pane is gone")); }
    Ok(Some(["--session", &s.id, "agent", "focus", pane]))
}

async fn herdr(c: &Ctx, s: &Raw, target: Option<&str>) -> ApiResult<bool> {
    let bin = Mux::Herdr.bin().ok_or_else(|| ApiErr::gone("Herdr is unavailable"))?;
    let selected = focus_herdr_pane(&bin, s, target).await;
    // Even a stale inner pane may still have a live viewer we can raise.
    let sessions = c.sources.sessions.last();
    for viewer in herdr_viewers(&c.table(), &bin, sessions.iter().map(|s| &s.raw)).iter().filter(|v| v.session == s.id) {
        if show_client(c, viewer.pid, &s.id, Some(&viewer.tty)).await.unwrap_or(false) { return Ok(true); }
    }
    if basename(&bin) == "hc" { return Ok(show_hc_terminal(&s.id, run).await); }
    selected.map(|_| false)
}

async fn show_hc_terminal(id: &str, execute: impl AsyncFn(&str, &[&str], std::time::Duration) -> Out) -> bool {
    execute("herdr-app", &["do", "pane.focus", "--terminal", id], secs(10)).await.code == 0
        && show_app("Herdr", false, execute).await.is_ok()
}

async fn show_client(c: &Ctx, pid: i32, name: &str, tty: Option<&str>) -> ApiResult<bool> {
    let table = c.table();
    let mut rex_host = false;
    let mut current = table.get(&pid).map(|p| p.ppid).unwrap_or(1);
    for _ in 0..40 {
        let Some(p) = table.get(&current) else { break };
        if current == std::process::id() as i32 || matches!(p.name.as_str(), "sshd" | "sshd-session" | "sshd-auth")
            || basename(&p.comm) == "tmux: server" { return Ok(false); }
        if let Some(host) = app_from_path(&p.comm) {
            if crate::detect::in_own_bundle(p.comm.as_ref(), std::env::current_exe().ok().as_deref()) { return Ok(false); }
            if matches!(host, "Rex" | "Rex Server") { rex_host = true; break; }
            let cwd = procs::cwd(pid);
            app(host, cwd.as_deref().and_then(|p| p.to_str()), name, tty).await?;
            return Ok(true);
        }
        current = p.ppid;
    }
    let sessions = c.sources.sessions.last();
    if let Some((s, Some(block))) = process_pane(&table, pid, &sessions, Some("Rex")) {
        rex(&s.raw, Some(&block)).await?; // ponytail: no Remote Control hint from inside tmux/herdr viewers
        return Ok(true);
    }
    if rex_host { show_app("Rex", false, run).await?; }
    Ok(rex_host)
}

pub(super) async fn app(host: &str, cwd: Option<&str>, name: &str, tty: Option<&str>) -> ApiResult<()> {
    let exact = if host == "Ghostty" { focus_ghostty(cwd, name).await }
        else { focus_tty(host, tty).await };
    show_app(host, exact, run).await
}

async fn focus_tty(host: &str, tty: Option<&str>) -> bool {
    if let Some(tty) = tty {
        let script = match host {
            "Terminal" => Some(r#"on run argv
tell application "Terminal"
repeat with w in windows
repeat with t in tabs of w
if tty of t is item 1 of argv then
set selected of t to true
set index of w to 1
activate
return
end if
end repeat
end repeat
end tell
error "Terminal tab is gone"
end run"#),
            "iTerm2" | "iTerm" => Some(r#"on run argv
tell application id "com.googlecode.iterm2"
repeat with w in windows
repeat with t in tabs of w
repeat with s in sessions of t
if tty of s is item 1 of argv then
select w
select t
select s
activate
return
end if
end repeat
end repeat
end repeat
end tell
error "iTerm session is gone"
end run"#),
            _ => None,
        };
        if let Some(script) = script {
            return run("/usr/bin/osascript", &["-e", script, tty], secs(10)).await.code == 0;
        }
    }
    false
}

/// How much of `title` (leading punctuation dropped) matches the start of `want`
pub(super) fn title_score(title: &str, want: &str) -> usize {
    let t = title.to_lowercase();
    let t = t.trim_start_matches(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'));
    t.chars().zip(want.chars()).take_while(|(a, b)| a == b).count()
}

/// Ghostty 1.3's AppleScript lists terminals with a title and folder, not a tty or pid, so
/// the agent's tab is the one in its folder; several there -> the title closest to its name
async fn focus_ghostty(cwd: Option<&str>, name: &str) -> bool {
    // three lists, each joined by linefeeds, the lists split by a record-separator marker
    let r = run("/usr/bin/osascript", &["-e", "tell application \"Ghostty\" to set {i, d, n} to {id, working directory, name} of every terminal",
        "-e", "set AppleScript's text item delimiters to linefeed", "-e", "return (i as text) & \"\u{241E}\" & (d as text) & \"\u{241E}\" & (n as text)"], secs(5)).await;
    if r.code != 0 { return false; }
    let parts: Vec<Vec<&str>> = r.stdout.strip_suffix('\n').unwrap_or(&r.stdout).split('\u{241E}').map(|x| x.split('\n').collect()).collect();
    let (ids, dirs, names) = (parts.first().cloned().unwrap_or_default(), parts.get(1).cloned().unwrap_or_default(), parts.get(2).cloned().unwrap_or_default());
    let want = name.to_lowercase();
    let mut terms: Vec<(&str, &str)> = ids.iter().enumerate().filter(|(k, _)| dirs.get(*k).copied() == cwd).map(|(k, id)| (*id, names.get(k).copied().unwrap_or(""))).collect();
    if terms.is_empty() { return false; }
    terms.sort_by_key(|(_, title)| std::cmp::Reverse(title_score(title, &want)));
    run("/usr/bin/osascript", &["-e", "on run argv", "-e", "tell application \"Ghostty\" to focus (first terminal whose id is (item 1 of argv))", "-e", "end run", terms[0].0], secs(5)).await.code == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hc_desktop_requires_terminal_selection_and_activation() {
        for (select, activate) in [(1, 0), (0, 1), (0, 0)] {
            let shown = show_hc_terminal("t7", async |file, args, _| {
                let code = match file {
                    "herdr-app" => {
                        assert_eq!(args, ["do", "pane.focus", "--terminal", "t7"]);
                        select
                    }
                    "/usr/bin/open" if select == 0 => {
                        assert_eq!(args, ["-a", "Herdr"]);
                        activate
                    }
                    _ => panic!("unexpected command"),
                };
                Out { code, ..Default::default() }
            }).await;
            assert_eq!(shown, select == 0 && activate == 0);
        }
    }

    #[test]
    fn show_only_allows_clients_displaying_the_requested_tmux_session() {
        assert!(Action::Show.allows_tmux_client("app", "app"));
        assert!(!Action::Show.allows_tmux_client("app tests", "app"));
        assert!(Action::Jump.allows_tmux_client("app tests", "app"));
    }

    #[tokio::test]
    async fn tmux_raises_current_session_before_switching_to_target() {
        let selected = tmux_client("2\t/dev/ttys002\tcurrent", "target", Action::Jump, async |pid, session, tty| {
            (pid, session, tty) == (2, "current", "/dev/ttys002")
        }).await.unwrap();
        assert_eq!(tmux_focus_args(&selected, "target", None),
            ["switch-client", "-c", "/dev/ttys002", "-t", "=target:"]);
    }

    #[test]
    fn hc_viewer_names_resolve_to_canonical_addresses() {
        let terminal = |id: &str, name: &str, location: &str| Raw { mux: Some(Mux::Herdr), ..super::super::sessions::hc_session(
            &json!({"address": id, "name": name, "where": location}), None, None) };
        let sessions = [terminal("t1", "build", "work / tab"), terminal("t2", "t1", "work / tab"),
            terminal("t3", "", "legacy"), terminal("t4", "shared", ""), terminal("t5", "shared", "")];
        let resolve = |target| herdr_viewer_id(target, true, sessions.iter());
        assert_eq!(resolve("build"), Some("t1"));
        assert_eq!(resolve("t1"), Some("t1"));
        assert_eq!(resolve("legacy"), Some("t3"));
        assert_eq!(resolve("shared"), None);
        assert_eq!(resolve("missing"), None);
        assert_eq!(herdr_viewer_id("build", false, sessions.iter()), None);
    }

    #[tokio::test]
    async fn rex_session_show_selects_its_active_tab() {
        let s = Raw { id: "session:s".into(), ..Default::default() }; // the tab opened after the last scan
        let tab = std::sync::Mutex::new(None);
        show_rex(&s, None, Some("rex"), async |_, args, _| {
            if args.get(2) == Some(&"do") { *tab.lock().unwrap() = Some(args[7].to_owned()); }
            let stdout = if args[0] == "session" {
                assert_eq!(args[..3], ["session", "inspect", "session:s"]);
                json!({"active_window_id": "window:a", "windows": [{"window_id": "window:a", "focused_block_id": "block:a"}]}).to_string()
            } else if args[0] == "client" { json!({"clients": [{"client_id": "c", "info": {"kind": "app", "platform": "macos"}, "principal": {"transport": "unix"}, "connection_state": "connected"}]}).to_string() } else { String::new() };
            Out { stdout, ..Default::default() }
        }).await.unwrap();
        assert_eq!(tab.lock().unwrap().as_deref(), Some("window_id=window:a"));
    }

    #[tokio::test]
    async fn rex_jump_selects_tab_then_activates_rex() {
        let sid = "session:01a23081-c06f-72c3-a19b-e4e20fd47af1";
        let s = Raw { id: sid.into(), rex_windows: [("block:b".into(), "window:w".into())].into(), ..Default::default() };
        let app = |id: &str, transport: &str| json!({"client_id": id, "info": {"kind": "app", "platform": "macos"}, "principal": {"transport": transport}, "connection_state": "connected"});
        let local = json!({"clients": [app("client:remote", "tcp"), {"client_id": "client:cli", "principal": {"transport": "unix"}}, app("client:mac", "unix"), {"client_id": "client:gone", "info": {"kind": "app", "platform": "macos"}, "principal": {"transport": "unix"}, "connection_state": "disconnected"}]}).to_string();
        // (focus, block, do, show, open -b, open -a) exit codes -> calls made, jump result
        let sel = vec!["focus", "client", "block", "do", "osascript", "open"];
        let short = vec!["focus", "client", "osascript", "open"];
        let both = vec!["focus", "client", "osascript", "open", "open"];
        for (focus, block, select, show, open_b, open_a, want, ok) in [
            (0, 0, 0, 0, 0, 0, sel.clone(), true),
            (0, 0, 0, 1, 1, 1, [&sel[..], &["open"]].concat(), true),
            (0, 1, 0, 0, 0, 0, sel.clone(), true),
            (0, 0, 1, 0, 0, 0, sel.clone(), true),
            (0, 0, 1, 1, 1, 1, [&sel[..], &["open"]].concat(), false),
            (1, 0, 0, 0, 0, 0, short.clone(), true),
            (1, 0, 0, 1, 0, 0, short.clone(), true),
            (1, 0, 0, 1, 1, 0, both.clone(), true),
            (1, 0, 0, 0, 1, 1, both.clone(), true),
            (1, 0, 0, 1, 1, 1, both.clone(), false),
        ] {
            let calls = std::sync::Mutex::new(vec![]);
            let result = show_rex(&s, Some("block:b"), Some("rex"), async |file, args, _| {
                let name = if file == "rex" { if args[0] == "-C" { args[2] } else { args[0] } } else { basename(file) };
                calls.lock().unwrap().push(name.to_owned());
                let (code, stdout) = match name {
                    "focus" => (focus, String::new()),
                    "block" => (block, String::new()),
                    "client" => (0, local.clone()),
                    "do" => {
                        assert_eq!(args[..2], ["-C", "client:mac"]);
                        assert_eq!(args[5..], ["session.select", &format!("session_id={sid}"), "window_id=window:w"]);
                        (select, "Rex.app is not accepting actions. Turn on Remote Control in its Settings under General.".into())
                    }
                    "osascript" => { assert!(args[3].contains(REX_APP)); (show, String::new()) }
                    "open" if args == ["-b", REX_APP] => (open_b, String::new()),
                    "open" => { assert_eq!(args, ["-a", "Rex"]); (open_a, String::new()) }
                    _ => (0, String::new()),
                };
                Out { code, stderr: if code == 0 { String::new() } else { stdout.clone() }, stdout, ..Default::default() }
            }).await;
            assert_eq!(*calls.lock().unwrap(), want);
            assert_eq!(result.is_ok(), ok);
            // only Rex's own Remote Control refusal asks for the hint
            if ok { assert_eq!(result.unwrap() == RexTab::RemoteControlOff, focus == 0 && select == 1); }
        }
        // Rex's own refusal flags it; a timeout or any other error is not proof of Remote Control
        assert!(remote_control_off("Rex.app is NOT accepting actions."));
        for other in ["", "timed out", "unknown client", "connection refused"] { assert!(!remote_control_off(other)); }
        let two = json!({"clients": [{"client_id": "a", "info": {"kind": "app", "platform": "macos"}, "principal": {"transport": "unix"}, "connection_state": "connected"},
            {"client_id": "b", "info": {"kind": "app", "platform": "macos"}, "principal": {"transport": "unix"}, "connection_state": "connected"}]}).to_string();
        assert_eq!(local_rex_app(&two), None);
    }

    #[test]
    fn env_walk_requires_a_session_compatible_with_host() {
        let session = |mux| Session { raw: Raw { mux: Some(mux), ..Default::default() }, public: Value::Null };
        assert!(!has_pane_sessions(&[], None));
        assert!(!has_pane_sessions(&[session(Mux::Tmux)], None));
        for (mux, host) in [(Mux::Herdr, "Herdr"), (Mux::Rex, "Rex"), (Mux::Rex, "Rex Server")] {
            let sessions = [session(mux)];
            assert!(has_pane_sessions(&sessions, None));
            assert!(has_pane_sessions(&sessions, Some(host)));
            assert!(!has_pane_sessions(&sessions, Some("Ghostty")));
            let other = if mux == Mux::Herdr { "Rex" } else { "Herdr" };
            assert!(!has_pane_sessions(&sessions, Some(other)));
        }
    }

    #[tokio::test]
    async fn tmux_only_uses_a_client_it_can_raise_preferring_the_target_session() {
        let clients = "bad\n1\t/dev/ttys001\tapp\n2\t/dev/ttys002\tapp tests\n3\t\tno tty";
        let selected = tmux_client(clients, "app tests", Action::Jump, async |_, _, _| true).await.unwrap();
        assert_eq!(selected.pid, 2);
        assert!(tmux_focus_args(&selected, "app tests", None).is_empty());
        assert_eq!(tmux_focus_args(&selected, "app tests", Some("1.2"))[0], "select-window");
        assert!(tmux_client(clients, "other", Action::Jump, async |_, _, _| false).await.is_none());
        assert!(tmux_client(clients, "app", Action::Jump, async |_, _, _| false).await.is_none());
        assert_eq!(tmux_client(clients, "other", Action::Jump, async |pid, _, _| pid == 2).await.unwrap().pid, 2);
        assert!(tmux_client("garbage", "app", Action::Jump, async |_, _, _| true).await.is_none());
    }

    #[tokio::test]
    async fn missing_exact_target_raises_the_host_app() {
        for (host, expected) in [("Rex Server", "-b com.superlogical.rex"), ("Rex", "-b com.superlogical.rex"), ("Herdr", "Herdr"), ("Terminal", "Terminal"),
            ("iTerm2", "iTerm2"), ("kitty", "kitty"), ("WezTerm", "WezTerm"), ("Visual Studio Code", "Visual Studio Code")] {
            let called = std::cell::Cell::new(false);
            show_app(host, false, async |file, args, _| {
                assert_eq!(file, "/usr/bin/open");
                let want = if expected.starts_with("-b") { expected.to_owned() } else { format!("-a {expected}") };
                assert_eq!(args.join(" "), want);
                called.set(true);
                Out::default()
            }).await.unwrap();
            assert!(called.get());
        }
        show_app("Ghostty", true, async |_, _, _| panic!("already focused")).await.unwrap();
    }

    #[test]
    fn pane_ids_are_scoped_to_their_server() {
        let herdr = |id: &str| Session { raw: Raw {
            mux: Some(Mux::Herdr), id: id.into(), targets: vec!["w1:p1".into()],
            herdr_socket: Some(format!("/{id}")), ..Default::default()
        }, public: Value::Null };
        let rex = Session { raw: Raw { mux: Some(Mux::Rex), id: "session:a".into(),
            rex_windows: [("block:b".into(), "window:c".into())].into(), ..Default::default()
        }, public: Value::Null };
        let hc = Session { raw: Raw { mux: Some(Mux::Herdr), id: "t2".into(), ..Default::default() }, public: Value::Null };
        let sessions = [rex, herdr("first"), herdr("second"), hc];
        let mut env = TerminalEnv { rex_block: Some("block:b".into()), ..Default::default() };
        assert_eq!(environment_pane(&env, &sessions, None).unwrap().0.raw.id, "session:a");
        env.hc_terminal = Some("t2".into());
        let (core, target) = environment_pane(&env, &sessions, None).unwrap();
        assert_eq!(core.raw.id, "t2");
        assert_eq!(target, None);
        env.hc_terminal = None;
        env.herdr_pane = Some("w1:p1".into());
        env.herdr_socket = Some("/second".into());
        assert_eq!(environment_pane(&env, &sessions, None).unwrap().0.raw.id, "second");
        env.herdr_socket = Some("/gone".into());
        assert_eq!(environment_pane(&env, &sessions, None).unwrap().0.raw.id, "session:a");
    }

    #[test]
    fn inherited_herdr_identifiers_cannot_override_a_gui_host() {
        let sessions = [
            Session { raw: Raw { mux: Some(Mux::Herdr), id: "t7".into(), ..Default::default() }, public: Value::Null },
            Session { raw: Raw { mux: Some(Mux::Herdr), herdr_socket: Some("/sock".into()), targets: vec!["p4".into()], ..Default::default() }, public: Value::Null },
        ];
        for env in [TerminalEnv { hc_terminal: Some("t7".into()), ..Default::default() },
            TerminalEnv { herdr_socket: Some("/sock".into()), herdr_pane: Some("p4".into()), ..Default::default() }] {
            assert!(environment_pane(&env, &sessions, Some("Visual Studio Code")).is_none());
            assert!(environment_pane(&env, &sessions, Some("Rex")).is_none());
            assert!(environment_pane(&env, &sessions, Some("Herdr")).is_some());
        }
    }

    #[test]
    fn stale_herdr_identifiers_fall_through_to_rex() {
        let sessions = [Session { raw: Raw { mux: Some(Mux::Rex), rex_windows: [("block:b".into(), "window:c".into())].into(),
            ..Default::default() }, public: Value::Null }];
        for (hc, pane) in [(Some("old"), None), (None, Some("old")), (Some("old"), Some("old"))] {
            let env = TerminalEnv { hc_terminal: hc.map(String::from), herdr_pane: pane.map(String::from),
                rex_block: Some("block:b".into()), ..Default::default() };
            assert_eq!(environment_pane(&env, &sessions, None).unwrap().1.as_deref(), Some("block:b"));
        }
    }

    #[test]
    fn hc_symlink_matches_the_herdr_core_process() {
        assert!(herdr_executable("/bin/hc", "/bin/herdr-core", "herdr-core"));
        assert!(!herdr_executable("/bin/herdr", "/bin/herdr-core", "herdr-core"));
    }

    #[test]
    fn hc_viewer_options_preserve_the_explicit_target() {
        for args in [
            vec!["attach", "--history", "25", "--observe", "--json", "t7"],
            vec!["attach", "--observe", "t7"], vec!["attach", "--json", "t7"],
            vec!["attach", "t7", "--history=10"], vec!["attach", "--", "t7"],
        ] { assert_eq!(hc_attach_target(&args), Some("t7")); }
        for args in [vec!["attach", "--history", "25"], vec!["attach", "--history", "t7"], vec!["get", "t7"]] {
            assert_eq!(hc_attach_target(&args), None);
        }
    }

    #[test]
    fn hc_never_receives_a_tui_pane_focus_command() {
        let s = Raw { id: "t7".into(), targets: vec!["p1".into()], ..Default::default() };
        assert_eq!(herdr_focus_args("/bin/hc", &s, Some("p1")).unwrap(), None);
        assert_eq!(herdr_focus_args("/bin/herdr", &s, Some("p1")).unwrap(), Some(["--session", "t7", "agent", "focus", "p1"]));
    }

    #[test]
    fn herdr_matches_viewers_only_in_the_target_session() {
        let matches = |args: &[&str], core, id| herdr_client(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), core, None) == Some(id);
        assert!(matches(&["herdr", "session", "attach", "a b"], false, "a b"));
        assert!(matches(&["herdr"], false, "default"));
        assert!(!matches(&["herdr", "--session", "a", "server"], false, "a"));
        assert!(!matches(&["herdr", "--session", "a"], false, "b"));
        assert!(matches(&["hc", "attach", "t1"], true, "t1"));
        assert!(!matches(&["hc", "get", "t1"], true, "t1"));
    }
}
