//! What the Agents tab asks of Linux and Windows: which programs are an agent and which are only
//! named like one, the terminal it runs in, and on Windows how to end all of it.
use crate::detect::agent_of;
use crate::procs;
use crate::table::{Proc, Table};
use crate::util::basename;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Terminals by their program's name, as on disk
const TERMINALS: &[(&str, &str)] = &[
    ("gnome-terminal-server", "GNOME Terminal"), ("ptyxis-agent", "Ptyxis"), ("ptyxis", "Ptyxis"), ("kgx", "GNOME Console"), ("gnome-console", "GNOME Console"), ("konsole", "Konsole"), ("yakuake", "Yakuake"),
    ("xfce4-terminal", "Xfce Terminal"), ("mate-terminal", "MATE Terminal"), ("tilix", "Tilix"), ("terminator", "Terminator"), ("xterm", "xterm"), ("foot", "foot"), ("kitty", "kitty"), ("alacritty", "Alacritty"),
    ("ghostty", "Ghostty"), ("wezterm-gui", "WezTerm"), ("windowsterminal", "Windows Terminal"), ("mintty", "mintty"), ("tabby", "Tabby"), ("warp", "Warp"), ("code", "VS Code"), ("code-insiders", "VS Code Insiders"),
    ("codium", "VSCodium"), ("cursor", "Cursor"), ("windsurf", "Windsurf"), ("zed-editor", "Zed"), ("zed", "Zed"), ("tmux", "tmux"), ("screen", "screen"), ("zellij", "Zellij"), ("sshd", "SSH"), ("sshd-session", "SSH"),
];

/// "sshd: me@pts/0", "C:/Program Files/Microsoft VS Code/Code.exe" -> "sshd", "code"
fn program(comm: &str) -> String {
    let path = comm.starts_with('/') || comm.get(1..3) == Some(":/");
    let n = if path { basename(comm) } else { comm.split([' ', ':']).next().unwrap_or("") }.to_lowercase();
    n.strip_suffix(".exe").map(String::from).unwrap_or(n)
}

/// { app } when a terminal Hunt knows is above it, { detached } when it has none at all, else {}: it isn't known
pub fn where_of(t: &Table, pid: i32) -> Value {
    let mut cur = t.get(&pid).map(|p| p.ppid);
    for _ in 0..40 {
        let Some(p) = cur.and_then(|c| t.get(&c)) else { break };
        let name = program(&p.comm);
        if let Some((_, app)) = TERMINALS.iter().find(|(k, _)| *k == name) { return json!({ "app": app, "pid": p.pid.to_string() }); }
        cur = Some(p.ppid);
    }
    if no_tty(pid) { json!({ "detached": true }) } else { json!({}) }
}

/// No controlling terminal: the fifth field after the name in its stat
#[cfg(target_os = "linux")]
fn no_tty(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| Some(s[s.rfind(')')? + 1..].split_whitespace().nth(4)? == "0")).unwrap_or(false)
}
/// Windows doesn't say which console a process of ours is on
#[cfg(windows)]
fn no_tty(_: i32) -> bool { false }

/// Agents npm installs that Node itself runs, by the file it is given. Those that bring a program of
/// their own are left out: the script only starts that one, which has the agent's name.
const SCRIPTS: &[(&str, &str)] = &[
    ("@google/gemini-cli/", "Gemini CLI"), ("@qwen-code/qwen-code/", "Qwen Code"),
    ("@anthropic-ai/claude-code/cli.js", "Claude Code"), ("@sourcegraph/amp/dist/main.js", "Amp"),
];

/// The agent a process is. The name says it, unless it's a desktop app's or Claude Code's own helper
pub fn agent(p: &Proc) -> Option<&'static str> {
    if let Some(a) = agent_of(&p.comm) { return (!is_app(p) && !background(p)).then_some(a); }
    if !["node", "nodejs", "bun"].iter().any(|r| p.name.eq_ignore_ascii_case(r)) { return None; }
    let argv = procs::argv(p.pid)?;
    let file = procs::cwd(p.pid).unwrap_or_default().join(argv.iter().skip(1).find(|a| !a.starts_with('-'))?);
    // npm starts it through a link on Linux, and as .bin/../@google/... on Windows
    script(&std::fs::canonicalize(&file).unwrap_or(file).to_string_lossy().replace('\\', "/"))
}

/// By the package the file is in: the last node_modules on its path, so what an agent depends on isn't one
fn script(file: &str) -> Option<&'static str> {
    let (_, inside) = file.rsplit_once("/node_modules/")?;
    SCRIPTS.iter().find(|(k, _)| inside.starts_with(k)).map(|(_, a)| *a)
}

/// Claude Code's service for background sessions and what that runs. A session starts it, but it serves them all
/// and goes on after that one ends
fn background(p: &Proc) -> bool { agent_of(&p.comm) == Some("Claude Code") && (p.comm.contains(" bg-") || procs::argv(p.pid).is_some_and(|a| helper(&a))) }
/// Windows shows no title a process gave itself, so what it was started with says it
fn helper(argv: &[String]) -> bool { argv.get(1).is_some_and(|a| a.starts_with("--bg-") || a == "daemon") }

/// Without that service among what a session started: Windows never gives a process another parent
pub fn apart(t: &Table, mut kids: HashMap<i32, Vec<i32>>) -> HashMap<i32, Vec<i32>> {
    for v in kids.values_mut() { v.retain(|k| !t.get(k).is_some_and(background)); }
    kids
}

/// Claude.exe and Codex.exe are also the desktop apps. Those are window programs, and the agents
/// they bring are console ones: the program file says which.
#[cfg(windows)]
fn is_app(p: &Proc) -> bool { subsystem(&p.comm) == Some(2) }
/// Kiro and Goose are too. The apps are built on Chromium, whose files lie beside the program
#[cfg(not(windows))]
fn is_app(p: &Proc) -> bool { procs::exe_path(p.pid).is_some_and(|e| chromium(std::path::Path::new(&e))) }
#[cfg(not(windows))]
fn chromium(exe: &std::path::Path) -> bool { exe.parent().is_some_and(|d| d.join("resources/app.asar").exists() || d.join("chrome_100_percent.pak").exists()) }

/// What ends with an agent, parents first. A window it opened (an editor, say) may hold unsaved work, so that
/// is left alone, with all under it, and so is a program whose file can't be read. Windows itself still closes one
/// that what started it tied to itself, as Node does
#[cfg(windows)]
fn ends_with(t: &Table, pid: i32) -> Vec<i32> {
    let kids = apart(t, crate::table::children(t));
    let (mut all, mut i) = (vec![pid], 0);
    while let Some(p) = all.get(i) {
        let more = kids.get(p).into_iter().flatten().filter(|k| subsystem(&t[*k].comm) == Some(3));
        all.extend(more.copied().collect::<Vec<_>>());
        i += 1;
    }
    all
}

/// Windows ends a process at once, and one that is ended can't stop what it started. So Hunt does, each checked
/// again right before it
#[cfg(windows)]
pub fn stop(pid: i32, started: Option<i64>, sig: i32) -> crate::util::ApiResult<()> {
    let t = crate::table::Sampler::default().sample();
    let all = ends_with(&t, pid);
    procs::signal_selected(pid, started, sig)?;
    let mut kept = Ok(());
    for x in &all[1..] {
        let started = t[x].started_at;
        if let Err(e) = procs::signal_selected(*x, started, sig) {
            // many end by themselves once their parent is gone, and one that is just ending can't be ended
            let gone = || procs::read(*x).is_none_or(|p| p.started.map(|s| s as i64 * 1000) != started);
            if !(0..20).any(|_| gone() || { std::thread::sleep(std::time::Duration::from_millis(50)); false }) { kept = kept.and(Err(e)); }
        }
    }
    kept
}

/// IMAGE_OPTIONAL_HEADER.Subsystem: 2 for a window program, 3 for a console one. None when it can't be read
#[cfg(windows)]
fn subsystem(exe: &str) -> Option<u16> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(exe).ok()?;
    let mut b = [0u8; 4];
    f.seek(SeekFrom::Start(0x3c)).ok()?;
    f.read_exact(&mut b).ok()?;
    f.seek(SeekFrom::Start(u32::from_le_bytes(b) as u64)).ok()?;
    let mut h = [0u8; 94]; // "PE\0\0", the file header (20 bytes), and 68 into the optional one
    f.read_exact(&mut h).ok()?;
    (&h[..4] == b"PE\0\0").then(|| u16::from_le_bytes([h[92], h[93]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_above_an_agent() {
        let t: Table = [
            (10, 1, "/usr/libexec/gnome-terminal-server"), (11, 10, "bash"), (12, 11, "claude"),
            (20, 1, "sshd: me@pts/0"), (21, 20, "-bash"), (22, 21, "codex"),
            (30, 1, "C:/Program Files/Microsoft VS Code/Code.exe"), (31, 30, "C:/Windows/System32/cmd.exe"), (32, 31, "C:/x/opencode.exe"),
        ].into_iter().map(|(pid, ppid, c)| (pid, Proc { pid, ppid, comm: c.into(), ..Default::default() })).collect();
        assert_eq!([12, 22, 32].map(|p| where_of(&t, p)["app"].clone()), ["GNOME Terminal", "SSH", "VS Code"]);
        assert_eq!(where_of(&t, 999_999_999), json!({}), "gone: nothing is claimed");
    }

    #[test]
    fn agents_node_runs() {
        for (f, a) in [
            ("C:/Users/me x/AppData/Roaming/npm/node_modules/@google/gemini-cli/bundle/gemini.js", Some("Gemini CLI")),
            ("/home/me/.local/share/pnpm/global/5/.pnpm/@google+gemini-cli@0.74.1/node_modules/@google/gemini-cli/bundle/gemini.js", Some("Gemini CLI")),
            ("/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js", Some("Claude Code")),
            ("/usr/lib/node_modules/@anthropic-ai/claude-code/cli-wrapper.cjs", None), // it starts claude, which is the agent
            ("/usr/lib/node_modules/@google/gemini-cli/node_modules/some-server/index.js", None),
            ("/home/me/gemini-cli/index.js", None), ("/home/me/@google/gemini-cli/index.js", None), ("/srv/node_modules/@google/gemini-cli-notes/x.js", None),
        ] { assert_eq!(script(f), a, "{f}"); }
    }

    #[test]
    fn claude_codes_own_helpers() {
        let is = |a: &[&str]| helper(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(is(&["claude.exe", "--bg-pty-host", "x.sock"]) && is(&["claude.exe", "--bg-spare", "x.sock"]) && is(&["claude.exe", "daemon", "run"]));
        assert!(!is(&["claude.exe"]) && !is(&["claude.exe", "--resume", "--bg-spare"]) && !is(&["claude.exe", "explain --bg-spare"]) && !is(&["claude bg-spare"]));
        let p = |pid, comm: &str| (pid, Proc { pid, comm: comm.into(), ..Default::default() });
        let t = Table::from([p(999_999_990, "claude"), p(999_999_991, "claude bg-pty-host"), p(999_999_992, "bash")]);
        assert_eq!(apart(&t, HashMap::from([(999_999_990, vec![999_999_991, 999_999_992])])), HashMap::from([(999_999_990, vec![999_999_992])]));
    }

    #[cfg(not(windows))]
    #[test]
    fn desktop_apps_and_the_command_line_ones() {
        let d = std::env::temp_dir().join(format!("hunt-agent-apps-{}", std::process::id()));
        for (f, app) in [("kiro/chrome_100_percent.pak", "kiro/kiro"), ("goose/resources/app.asar", "goose/Goose")] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "").unwrap();
            assert!(chromium(&d.join(app)), "{app}");
        }
        assert!(!chromium(&d.join("bin/goose")) && !chromium(&d.join("goose/resources/bin/goose")), "the one the app brings, too");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_an_agent_opened_stay() {
        let (window, console) = ("C:/Windows/explorer.exe", "C:/Windows/System32/cmd.exe");
        let t: Table = [(10, 1, console), (11, 10, console), (12, 11, console), (20, 10, window), (21, 20, console), (30, 11, "C:/nope.exe"), (31, 30, console), (40, 1, console)]
            .into_iter().map(|(pid, ppid, c)| (pid, Proc { pid, ppid, comm: c.into(), ..Default::default() })).collect();
        assert_eq!(ends_with(&t, 10), [10, 11, 12]);
        println!("conhost.exe is subsystem {:?}", subsystem("C:/Windows/System32/conhost.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn window_and_console_programs() {
        assert_eq!((subsystem("C:/Windows/explorer.exe"), subsystem("C:/Windows/System32/cmd.exe"), subsystem("C:/nope.exe")), (Some(2), Some(3), None));
    }
}
