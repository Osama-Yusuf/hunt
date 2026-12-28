//! Small things every part uses: running a command, finding a binary, errors the API returns.
#[cfg_attr(windows, allow(unused_imports))]
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(windows)]
#[path = "windows/util.rs"]
mod windows;
#[cfg(windows)]
pub use windows::{find_bin, home, search_path};

#[cfg(not(windows))]
pub fn home() -> PathBuf {
    static H: OnceLock<PathBuf> = OnceLock::new();
    H.get_or_init(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))).clone()
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Apps opened from Finder get a bare PATH without Homebrew, so look in the usual places first
pub fn bin_dirs() -> Vec<PathBuf> {
    let h = home();
    let mut dirs: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].iter().map(PathBuf::from).collect();
    dirs.push(h.join(".local/bin"));
    dirs.push(h.join(".cargo/bin"));
    dirs
}

#[cfg(not(windows))]
pub fn search_path() -> String {
    let mut parts: Vec<String> = bin_dirs().iter().map(|d| d.to_string_lossy().into_owned()).collect();
    for p in std::env::var("PATH").unwrap_or_default().split(':').chain(["/usr/bin", "/bin", "/usr/sbin", "/sbin"]) {
        #[cfg(target_os = "linux")]
        if crate::desktop::carried(p) { continue; }
        if !p.is_empty() && !parts.iter().any(|x| x == p) { parts.push(p.to_string()); }
    }
    parts.join(":")
}

#[cfg(not(windows))]
fn executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

#[cfg(not(windows))]
pub fn find_bin(name: &str) -> Option<String> {
    search_path().split(':').map(|d| Path::new(d).join(name)).find(|p| executable(p)).map(|p| p.to_string_lossy().into_owned())
}

/// Where public/ and views/ are when nothing else says so. A release looks around its own program
/// instead of naming the folder it was built in, which would tell everyone the builder's user name.
pub fn repo() -> PathBuf {
    #[cfg(debug_assertions)]
    return Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    #[cfg(not(debug_assertions))]
    {
        let exe = std::env::current_exe().and_then(|e| e.canonicalize()).unwrap_or_default();
        exe.ancestors().flat_map(|d| [d.join("Resources"), d.to_path_buf()]).find(|d| d.join("public/index.html").exists()).unwrap_or_default()
    }
}

/// Written for you only, and on the disk before it says so
pub fn write_private(f: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut h = o.open(f)?;
    h.write_all(bytes)?;
    h.sync_all()
}

/// Replaces a file whole or not at all, readable by you only
pub fn save_whole(f: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = f.as_os_str().to_owned();
    tmp.push(".tmp");
    write_private(Path::new(&tmp), bytes)?;
    std::fs::rename(tmp, f)
}

/// For work that reads other people's folders: one on a network disk that stopped answering holds up
/// its own scan, never the rest of Hunt
pub fn aside<T>(f: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor::MultiThread};
    if Handle::try_current().is_ok_and(|h| h.runtime_flavor() == MultiThread) { tokio::task::block_in_place(f) } else { f() }
}

#[derive(Debug, Clone, Default)]
pub struct Out { pub code: i32, pub stdout: String, pub stderr: String }

/// Run a command and wait, never failing: CLIs report "nothing here" through exit codes.
/// A timeout kills it and reads as code -1.
pub async fn run(file: &str, args: &[&str], timeout: Duration) -> Out {
    run_env(file, args, timeout, &[]).await
}

pub async fn run_env(file: &str, args: &[&str], timeout: Duration, env: &[(&str, &str)]) -> Out {
    let mut cmd = tokio::process::Command::new(file);
    #[cfg(target_os = "linux")]
    crate::desktop::clean(cmd.as_std_mut());
    cmd.args(args).env("PATH", search_path()).kill_on_drop(true).stdin(std::process::Stdio::null());
    for (k, v) in env { cmd.env(k, v); }
    #[cfg(windows)]
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    // dropping the future on timeout kills the child (kill_on_drop)
    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(o)) => Out {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        },
        Ok(Err(e)) => Out { code: -1, stdout: String::new(), stderr: e.to_string() },
        Err(_) => Out { code: -1, stdout: String::new(), stderr: "timed out".into() },
    }
}

pub const SEC: Duration = Duration::from_secs(1);
pub fn secs(n: u64) -> Duration { Duration::from_secs(n) }

/// An error the API answers with: { error } and this status
#[derive(Debug, Clone)]
pub struct ApiErr { pub status: u16, pub msg: String }

impl ApiErr {
    pub fn new(status: u16, msg: impl Into<String>) -> Self { ApiErr { status, msg: msg.into() } }
    pub fn bad(msg: impl Into<String>) -> Self { Self::new(400, msg) }
    pub fn gone(msg: impl Into<String>) -> Self { Self::new(404, msg) }
}
impl std::fmt::Display for ApiErr {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(&self.msg) }
}
pub type ApiResult<T = serde_json::Value> = Result<T, ApiErr>;

/// Single-quote for a POSIX shell
pub fn shq(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

pub fn basename(p: &str) -> &str {
    let t = p.trim_end_matches('/');
    t.rsplit('/').next().unwrap_or(t)
}

pub fn dirname(p: &str) -> &str {
    let t = p.trim_end_matches('/');
    match t.rfind('/') { Some(0) => "/", Some(i) => &t[..i], None => "." }
}

/// Value helpers for the JSON the page sends: missing or the wrong type reads as empty
pub trait Get {
    fn str_of(&self, k: &str) -> &str;
    fn bool_of(&self, k: &str) -> bool;
    fn f64_of(&self, k: &str) -> f64;
}
impl Get for serde_json::Value {
    fn str_of(&self, k: &str) -> &str { self.get(k).and_then(|v| v.as_str()).unwrap_or("") }
    fn bool_of(&self, k: &str) -> bool { self.get(k).and_then(|v| v.as_bool()).unwrap_or(false) }
    fn f64_of(&self, k: &str) -> f64 { self.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) }
}

/// A pid the page sent, as a number or a string of digits
pub fn pid_of(v: &serde_json::Value) -> Option<i32> {
    match v {
        serde_json::Value::Number(n) => n.as_i64().and_then(|x| i32::try_from(x).ok()).filter(|x| *x > 0),
        serde_json::Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok().filter(|x: &i32| *x > 0),
        _ => None,
    }
}

pub fn round1(x: f64) -> f64 { (x * 10.0).round() / 10.0 }

/// chromium-1200, firefox_beta-1500: the names Playwright downloads under. Its MCP server and its agents keep
/// profiles, with sign-ins, beside them (mcp-chrome-…, daemon)
pub fn playwright_browser(s: &str) -> bool {
    s.rsplit_once('-').is_some_and(|(name, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && ["chromium", "chromium_headless_shell", "chromium_tip_of_tree",
        "chromium_tip_of_tree_headless_shell", "firefox", "firefox_beta", "webkit", "ffmpeg", "winldd", "android"].contains(&name))
}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn a_slow_folder_does_not_hold_up_the_rest() {
        let (done, wait) = std::sync::mpsc::channel();
        // the only worker is busy with the slow read until something else has run
        let slow = tokio::spawn(async move { aside(|| wait.recv_timeout(secs(5)).is_ok()) });
        tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(20)).await; let _ = done.send(()); });
        assert!(slow.await.unwrap());
    }
    #[tokio::test]
    async fn run_reports_code_output_and_timeouts() {
        let o = run("/bin/sh", &["-c", "echo hi; echo err >&2; exit 3"], SEC).await;
        assert_eq!((o.code, o.stdout.as_str(), o.stderr.as_str()), (3, "hi\n", "err\n"));
        let t = std::time::Instant::now();
        let o = run("/bin/sleep", &["5"], Duration::from_millis(200)).await;
        assert_eq!(o.code, -1);
        assert!(t.elapsed() < SEC);
        assert_eq!(run("/nope/missing", &[], SEC).await.code, -1);
    }
    #[test]
    fn paths_and_quotes() {
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(basename("x"), "x");
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(shq("it's"), "'it'\\''s'");
        assert!(find_bin("sh").is_some());
        assert_eq!(pid_of(&serde_json::json!("12")), Some(12));
        assert_eq!(pid_of(&serde_json::json!("1; rm")), None);
        assert_eq!(pid_of(&serde_json::json!(-3)), None);
    }
}

/// The Finder's folder chooser: its POSIX path (ends in /), None when cancelled
pub async fn choose_folder(prompt: &str) -> Option<String> {
    let o = run("/usr/bin/osascript", &["-e", "on run argv", "-e", "set p to item 1 of argv", "-e",
        "if p is \"\" then return POSIX path of (choose folder)", "-e", "POSIX path of (choose folder with prompt p)", "-e", "end run", prompt], secs(300)).await;
    let path = o.stdout.trim();
    (o.code == 0 && !path.is_empty()).then(|| path.to_string())
}
