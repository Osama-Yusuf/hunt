//! Keeps one dev server started from Ports: `<Hunt> run-server <dir> <token>`
//!
//! <dir>/spec.json    what to run: { dir, command, restart }. Hunt writes it
//! <dir>/state.json   what it's doing. Written here, read by Hunt
//! <dir>/log          its output, with log.old before it: MAX_LOG bytes each at most
//! <dir>/lock         locked while this process lives, so who holds it is the kernel's answer and
//!                    never a pid read from a file, which another process may have by now
//!
//! It leaves Hunt at once (its own session, launchd as its parent), so the server outlives the
//! window and Hunt itself. The server runs in a process group of its own, and SIGTERM here ends
//! that group. The leader is reaped only after the group is gone: until then the kernel can't
//! give its number to anything else.
use crate::util::{now_ms, shq};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const fn ms(n: u64) -> Duration { Duration::from_millis(n) }
/// From "please stop" to SIGKILL
const GRACE: Duration = if cfg!(test) { ms(700) } else { ms(5000) };
/// Up this long, a crash is the first one again
const SETTLED: Duration = if cfg!(test) { ms(1500) } else { ms(60_000) };
/// The first wait before a restart; it doubles up to 30 of them
const WAIT: Duration = if cfg!(test) { ms(20) } else { ms(1000) };
/// The first look for what left the group; the wait doubles up to 30 of them
const LOOK: Duration = if cfg!(test) { ms(50) } else { ms(1000) };
const SHELL_WAIT: Duration = if cfg!(test) { ms(2000) } else { ms(10_000) };
/// Quick crashes in a row before it gives up
pub const TRIES: u64 = 5;
pub const MAX_LOG: u64 = if cfg!(test) { 20_000 } else { 1 << 20 };
/// The line before each start's output
pub const STARTED: &str = "[Hunt] Started: ";

enum Event { Stop, Env(Vec<(String, String)>), Exit(i32) }

pub fn read_json(f: &Path) -> Option<Value> { serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok() }

/// Only you can read what it writes: a server's output can hold anything
fn private_file() -> std::fs::OpenOptions {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).mode(0o600);
    o
}

pub fn private_dir(d: &Path) -> std::io::Result<()> { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d) }

pub fn write_json(f: &Path, v: &Value) -> std::io::Result<()> {
    let tmp = f.with_extension("tmp");
    private_file().write(true).truncate(true).open(&tmp)?.write_all(v.to_string().as_bytes())?;
    std::fs::rename(tmp, f)
}

fn whole_file(kind: libc::c_short) -> libc::flock { libc::flock { l_start: 0, l_len: 0, l_pid: 0, l_type: kind, l_whence: libc::SEEK_SET as i16 } }

/// The process keeping this server right now, from the kernel
pub fn holder(dir: &Path) -> Option<i32> {
    let f = std::fs::OpenOptions::new().write(true).open(dir.join("lock")).ok()?;
    let mut l = whole_file(libc::F_WRLCK);
    let ok = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETLK, &mut l) } == 0;
    (ok && l.l_type != libc::F_UNLCK && l.l_pid > 0).then_some(l.l_pid)
}

fn lock(dir: &Path) -> Option<std::fs::File> {
    let path = dir.join("lock");
    let f = private_file().write(true).truncate(false).open(&path).ok()?;
    let l = whole_file(libc::F_WRLCK);
    (unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETLK, &l) } == 0).then_some(f)
}

// ── the log ──────────────────────────────────────────────────────────
struct Log { dir: PathBuf, file: Option<std::fs::File>, size: u64 }

impl Log {
    fn open(dir: &Path) -> Log {
        let path = dir.join("log");
        let file = private_file().append(true).open(&path).ok();
        let size = file.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
        Log { dir: dir.into(), file, size }
    }
    /// A full disk loses lines; it never stops the server
    fn write(&mut self, b: &[u8]) {
        if self.size > 0 && self.size + b.len() as u64 > MAX_LOG {
            self.file = None;
            let _ = std::fs::rename(self.dir.join("log"), self.dir.join("log.old"));
            *self = Log::open(&self.dir);
        }
        if let Some(f) = &mut self.file { if f.write_all(b).is_ok() { self.size += b.len() as u64; } }
    }
    fn note(&mut self, s: &str) { self.write(format!("{s}\n").as_bytes()); }
}

// ── signals ──────────────────────────────────────────────────────────
static SIG_PIPE: AtomicI32 = AtomicI32::new(-1);
extern "C" fn on_signal(_: libc::c_int) { unsafe { libc::write(SIG_PIPE.load(Ordering::Relaxed), c"s".as_ptr().cast(), 1); } }

/// Both ends closed in whatever this process starts
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 { return Err(std::io::Error::last_os_error()); }
    for fd in fds { unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC); } }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn on_stop(tx: Sender<Event>) -> std::io::Result<()> {
    let (r, w) = pipe()?;
    SIG_PIPE.store(w.as_raw_fd(), Ordering::SeqCst);
    std::mem::forget(w); // open for as long as a signal can come
    for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
        sa.sa_sigaction = on_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        unsafe { libc::sigaction(s, &sa, std::ptr::null_mut()); }
    }
    std::thread::spawn(move || {
        let mut f = std::fs::File::from(r);
        while f.read(&mut [0]).is_ok_and(|n| n == 1) { if tx.send(Event::Stop).is_err() { break; } }
    });
    Ok(())
}

// ── the shell's environment ──────────────────────────────────────────
/// `<Hunt> print-env <mark>`: this process's environment between two marks, NUL after each entry
pub fn print_env(mark: &str) {
    use std::os::unix::ffi::OsStrExt;
    let mut out = format!("{mark}\0").into_bytes();
    for (k, v) in std::env::vars_os() { out.extend([k.as_bytes(), b"=", v.as_bytes(), b"\0"].concat()); }
    out.extend(mark.as_bytes());
    let _ = std::io::stdout().write_all(&out);
}

#[cfg(not(test))]
fn printer(mark: &str) -> Option<String> { Some(format!("{} print-env {mark}", shq(&std::env::current_exe().ok()?.to_string_lossy()))) }
#[cfg(test)]
fn printer(mark: &str) -> Option<String> { Some(format!("/usr/bin/perl -e {} {mark}", shq("$m=shift; print \"$m\\0\", (map { \"$_=$ENV{$_}\\0\" } keys %ENV), $m"))) }

/// What's between the marks; None until both are there
fn parse_env(out: &[u8], mark: &str) -> Option<Vec<(String, String)>> {
    let find = |hay: &[u8], what: &[u8]| hay.windows(what.len()).position(|w| w == what);
    let open = format!("{mark}\0").into_bytes();
    let rest = &out[find(out, &open)? + open.len()..];
    let end = find(rest, mark.as_bytes())?;
    Some(rest[..end].split(|b| *b == 0).filter_map(|e| std::str::from_utf8(e).ok()?.split_once('=').map(|(k, v)| (k.into(), v.into()))).collect())
}

/// What belongs to Hunt or to the shell that was asked, not to the server
fn ours(k: &str) -> bool { k.is_empty() || k.starts_with("HUNT_") || matches!(k, "_" | "SHLVL" | "PWD" | "OLDPWD" | "__CFBundleIdentifier" | "XPC_SERVICE_NAME" | "XPC_FLAGS") }

/// The environment a new terminal would have in this folder: your login shell reads its own files,
/// so nvm, fnm, asdf, mise and Homebrew's PATH work when Hunt came from Finder. It stays in this
/// process. Err: told to stop meanwhile.
fn shell_env(dir: &Path, token: &str, tx: &Sender<Event>, rx: &Receiver<Event>, log: &Mutex<Log>) -> Result<Vec<(String, String)>, ()> {
    let clean = |v: Vec<(String, String)>| v.into_iter().filter(|(k, _)| !ours(k)).collect::<Vec<_>>();
    let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/') && Path::new(s).is_file()).unwrap_or_else(|| "/bin/zsh".into());
    let mark = format!("hunt-env-{token}");
    // csh takes -l only alone
    let csh = matches!(crate::util::basename(&shell), "csh" | "tcsh");
    let (mut got, limit) = (None, Instant::now() + SHELL_WAIT);
    // a .zshrc that hands over to another shell (`exec fish`) never gets to the command; the login files alone do
    for (i, args) in (if csh { [&["-ic"][..], &["-c"]] } else { [&["-i", "-l", "-c"][..], &["-l", "-c"]] }).into_iter().enumerate() {
        if got.is_some() || Instant::now() >= limit { break; }
        let mut c = Command::new(&shell);
        c.args(args);
        // `npm start` in a terminal hands Hunt settings of its own; the shell adds back what your files set
        for (k, _) in std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| ours(k) || k.starts_with("npm_"))) { c.env_remove(k); }
        let Some(mut child) = printer(&mark).and_then(|p| c.arg(p).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).spawn().ok()) else { break };
        let (mut out, tx, mark) = (child.stdout.take().unwrap(), tx.clone(), mark.clone());
        std::thread::spawn(move || {
            let (mut all, mut buf) = (vec![], [0u8; 8192]);
            // not to the end: something the shell's files left running may hold the pipe open
            while let Ok(n) = out.read(&mut buf) {
                all.extend_from_slice(&buf[..n]);
                let env = parse_env(&all, &mark);
                if n == 0 || env.is_some() || all.len() > 8 << 20 { let _ = tx.send(Event::Env(env.unwrap_or_default())); return; }
            }
        });
        let answer = rx.recv_timeout(limit.saturating_duration_since(Instant::now()));
        let pid = child.id() as i32;
        let until = Instant::now() + if answer.is_ok() { ms(500) } else { ms(0) };
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < until { std::thread::sleep(ms(10)); }
        if matches!(child.try_wait(), Ok(None)) { unsafe { libc::kill(-pid, libc::SIGKILL); } let _ = child.wait(); }
        match answer {
            Ok(Event::Env(e)) if !e.is_empty() => {
                if i > 0 { log.lock().unwrap().note("[Hunt] Your shell's own file never got to the end (it may start another shell), so only its login files were read."); }
                got = Some(e);
            }
            Ok(Event::Stop) => return Err(()),
            _ => {}
        }
    }
    Ok(clean(got.unwrap_or_else(|| {
        log.lock().unwrap().note("[Hunt] Your shell didn't answer, so this runs without what its files set up (nvm, PATH).");
        std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).filter(|(k, _)| k != "PATH" && !k.starts_with("npm_"))
            .chain([("PATH".to_string(), crate::util::search_path())]).collect()
    })))
}

// ── the server ───────────────────────────────────────────────────────
struct State { file: PathBuf, v: Value }
impl State {
    /// Set these and drop what belonged to the last status
    fn set(&mut self, status: &str, more: Value) {
        for k in ["child", "childStarted", "retryAt", "code", "signal", "error"] { self.v.as_object_mut().unwrap().remove(k); }
        self.v["status"] = json!(status);
        self.v["since"] = json!(now_ms());
        for (k, x) in more.as_object().into_iter().flatten() { self.v[k] = x.clone(); }
        let _ = write_json(&self.file, &self.v);
    }
}

/// Anything alive in this group. A leader that ended and isn't reaped yet doesn't count
fn group_alive(pgid: i32) -> bool { unsafe { libc::kill(-pgid, 0) == 0 } }

/// Our child ended and waits to be reaped
fn ended(pid: i32) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT | libc::WNOHANG) == 0 && info.si_pid() == pid }
}

/// Started by this group and gone to a group of its own (Node's `detached: true`): pid and start time.
/// Adds to what's known, and looks under those too
fn strays(pgid: i32, known: &mut Vec<(i32, u64)>) {
    let t = crate::procs::snapshot();
    let mut kids: HashMap<i32, Vec<i32>> = HashMap::new();
    for p in t.values() { kids.entry(p.ppid).or_default().push(p.pid); }
    let inside = |p: i32| unsafe { libc::getpgid(p) == pgid };
    known.retain(|(p, at)| t.get(p).is_some_and(|x| x.started == Some(*at)));
    let roots: Vec<i32> = t.keys().copied().filter(|p| inside(*p)).chain(known.iter().map(|k| k.0)).collect();
    for p in roots.into_iter().flat_map(|r| crate::table::tree(r, &kids)) {
        let Some(at) = t.get(&p).and_then(|x| x.started) else { continue };
        if !inside(p) && !known.iter().any(|k| k.0 == p) { known.push((p, at)); }
    }
}

/// End a whole group and what it started outside it: ask, wait, insist. The caller holds its leader
/// unreaped, or has just checked it. `out` is what was seen outside it before: once the server has crashed,
/// nothing links those to it. ponytail: one started after the last look isn't found then, so it can hold the
/// port the restart needs; Ports shows it as a process of its own
pub fn end_group(pgid: i32, mut out: Vec<(i32, u64)>) {
    let same = |k: &(i32, u64)| crate::procs::read(k.0).is_some_and(|p| p.started == Some(k.1));
    if !group_alive(pgid) && !out.iter().any(same) { return; }
    strays(pgid, &mut out);
    let send = |out: &[(i32, u64)], sig| unsafe {
        if group_alive(pgid) { libc::kill(-pgid, sig); }
        for k in out.iter().filter(|k| same(k)) { libc::kill(k.0, sig); }
    };
    let wait = |out: &[(i32, u64)], most: Duration| {
        let until = Instant::now() + most;
        while (group_alive(pgid) || out.iter().any(same)) && Instant::now() < until { std::thread::sleep(ms(20)); }
    };
    send(&out, libc::SIGTERM);
    wait(&out, GRACE);
    strays(pgid, &mut out); // started while it was ending
    send(&out, libc::SIGKILL);
    wait(&out, ms(1000));
}

/// How one run ended
enum End { Asked, Code(i32), Signal(i32), Failed(String) }

/// Someone ended it on purpose, by signal or through a shell or npm that passed the signal on
fn on_purpose(e: &End) -> bool {
    const ASKED: [i32; 3] = [libc::SIGHUP, libc::SIGINT, libc::SIGTERM];
    match e { End::Asked => true, End::Signal(s) => ASKED.contains(s), End::Code(c) => ASKED.contains(&(c - 128)), End::Failed(_) => false }
}

/// The wait before restart number `failures`, in WAITs: 1, 2, 4, 8, 16, 30
fn backoff(failures: u64) -> u32 { (1u32 << (failures.saturating_sub(1)).min(5)).min(30) }

fn run_once(spec: &Value, env: &[(String, String)], st: &mut State, tx: &Sender<Event>, rx: &Receiver<Event>, log: &Arc<Mutex<Log>>) -> End {
    let start = || -> std::io::Result<_> {
        let (r, w) = pipe()?;
        // stdin stays open and silent: `esbuild --watch` and `tailwindcss --watch` end when it closes
        let child = Command::new("/bin/sh").arg("-c").arg(spec["command"].as_str().unwrap_or("")).current_dir(spec["dir"].as_str().unwrap_or("/"))
            .env_clear().envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped()).stdout(Stdio::from(w.try_clone()?)).stderr(Stdio::from(w)).process_group(0).spawn()?;
        Ok((r, child))
    };
    let (r, mut child) = match start() { Ok(x) => x, Err(e) => return End::Failed(e.to_string()) };
    let pid = child.id() as i32;
    st.set("running", json!({ "child": pid, "childStarted": crate::procs::start_time(pid) }));
    let _stdin = child.stdin.take();
    let out = log.clone();
    let reader = std::thread::spawn(move || {
        let (mut f, mut buf) = (std::fs::File::from(r), [0u8; 16384]);
        while let Ok(n) = f.read(&mut buf) { if n == 0 { break; } out.lock().unwrap().write(&buf[..n]); }
    });
    let done = tx.clone();
    std::thread::spawn(move || {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        while unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {}
        let _ = done.send(Event::Exit(pid));
    });
    let (mut asked, mut seen, mut looks) = (false, vec![], 0);
    loop {
        match rx.recv_timeout(LOOK * backoff(looks + 1)) {
            Ok(Event::Exit(p)) if p == pid => break,
            Ok(Event::Stop) => {
                if !asked { let (c, s) = (st.v["child"].clone(), st.v["childStarted"].clone()); st.set("stopping", json!({ "child": c, "childStarted": s })); }
                asked = true;
                end_group(pid, seen.clone());
            }
            Ok(_) => {}
            // from scratch: what has cut itself loose while the server runs (a daemon) is no longer its own.
            // Not once the leader ended: its children have lost their link by then
            Err(RecvTimeoutError::Timeout) => {
                looks += 1;
                let mut now = vec![];
                strays(pid, &mut now);
                if !ended(pid) { seen = now; }
            }
            Err(RecvTimeoutError::Disconnected) => { asked = true; break; }
        }
    }
    end_group(pid, seen); // what it left behind: the next start needs the ports, and nothing else tracks these
    let status = child.wait();
    let until = Instant::now() + ms(500);
    while !reader.is_finished() && Instant::now() < until { std::thread::sleep(ms(5)); }
    match status {
        _ if asked => End::Asked,
        Ok(s) => s.code().map(End::Code).unwrap_or(End::Signal(s.signal().unwrap_or(0))),
        Err(e) => End::Failed(e.to_string()),
    }
}

fn supervise(dir: &Path, token: &str) {
    let (tx, rx) = channel();
    if on_stop(tx.clone()).is_err() { return; } // before the lock, which tells Hunt whom to signal
    let Some(_lock) = lock(dir) else { return };
    let me = std::process::id() as i32;
    let mut st = State { file: dir.join("state.json"), v: json!({ "token": token, "pid": me, "started": crate::procs::start_time(me) }) };
    st.set("starting", json!({}));
    let spec = || read_json(&dir.join("spec.json")).unwrap_or(Value::Null);
    let log = Arc::new(Mutex::new(Log::open(dir)));
    let note = |s: &str| log.lock().unwrap().note(s);
    let first = spec();
    let folder = PathBuf::from(first["dir"].as_str().unwrap_or("/"));
    note(&format!("{STARTED}{}", first["command"].as_str().unwrap_or("")));
    let Ok(mut env) = shell_env(&folder, token, &tx, &rx, &log) else { note("[Hunt] Stopped"); return st.set("stopped", json!({})) };
    // Python holds its output back when it isn't a terminal, so the log would stay empty
    if !env.iter().any(|(k, _)| k == "PYTHONUNBUFFERED") { env.push(("PYTHONUNBUFFERED".into(), "1".into())); }
    let mut failures = 0;
    loop {
        let began = Instant::now();
        let end = run_once(&first, &env, &mut st, &tx, &rx, &log);
        if on_purpose(&end) { note("[Hunt] Stopped"); return st.set("stopped", json!({})); }
        let (why, how) = match end {
            End::Code(0) => { note("[Hunt] Finished"); return st.set("exited", json!({ "code": 0 })); }
            End::Code(c) => (format!("exit code {c}"), json!({ "code": c })),
            End::Signal(s) => (format!("signal {s}"), json!({ "signal": s })),
            End::Failed(e) => { note(&format!("[Hunt] Couldn't start: {e}")); return st.set("crashed", json!({ "error": e })); }
            End::Asked => unreachable!(),
        };
        if spec()["restart"] != true { note(&format!("[Hunt] Crashed ({why})")); return st.set("crashed", how); }
        if began.elapsed() >= SETTLED { failures = 0; }
        failures += 1;
        if failures >= TRIES {
            note(&format!("[Hunt] Crashed {TRIES} times in a row ({why}). Not trying again."));
            return st.set("gaveup", how);
        }
        let wait = WAIT * backoff(failures);
        note(&format!("[Hunt] Crashed ({why}). Trying again in {} s.", wait.as_secs()));
        let mut how = how;
        how["retryAt"] = json!(now_ms() + wait.as_millis() as i64);
        how["failures"] = json!(failures);
        st.set("waiting", how.clone());
        let until = Instant::now() + wait;
        loop {
            match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Event::Stop) => { note("[Hunt] Stopped"); return st.set("stopped", json!({})); }
                Err(RecvTimeoutError::Timeout) => break,
                _ => {}
            }
        }
        if spec()["restart"] != true { note("[Hunt] Not trying again."); return st.set("crashed", how); } // turned off meanwhile
        note(&format!("{STARTED}{}", first["command"].as_str().unwrap_or("")));
    }
}

/// The tests' way in: the harness has threads, so no fork
#[cfg(test)]
pub fn detached(dir: &str, token: &str) { unsafe { libc::setsid(); } supervise(Path::new(dir), token); }

/// Before anything else runs in this process: one thread, no AppKit
pub fn main(dir: &str, token: &str) -> ! {
    unsafe {
        // a socket of Hunt's that slipped through would keep its port taken after Hunt quits
        for fd in 3..256 { libc::close(fd); }
        match libc::fork() { 0 => {} -1 => libc::_exit(1), _ => libc::_exit(0) }
        libc::setsid();
    }
    supervise(Path::new(dir), token);
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_and_stop_at_thirty() {
        assert_eq!((1..=8).map(backoff).collect::<Vec<_>>(), [1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn an_asked_for_end_is_not_a_crash() {
        for e in [End::Asked, End::Signal(libc::SIGTERM), End::Code(143), End::Code(130), End::Code(129)] { assert!(on_purpose(&e)); }
        for e in [End::Code(0), End::Code(1), End::Code(127), End::Code(137), End::Signal(libc::SIGSEGV), End::Signal(libc::SIGKILL), End::Failed("x".into())] { assert!(!on_purpose(&e)); }
    }

    #[test]
    fn env_is_what_is_between_the_marks() {
        let out = b"motd M\nM\0A=1\0B=two\nlines=x\0\0bad\0M trailing";
        assert_eq!(parse_env(out, "M").unwrap(), [("A".to_string(), "1".to_string()), ("B".into(), "two\nlines=x".into())]);
        assert!(parse_env(b"M\0A=1\0", "M").is_none(), "no end yet");
    }

    #[test]
    fn the_log_keeps_its_size() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let mut l = Log::open(d.path());
        for i in 0..5000 { l.note(&format!("line {i} {}", "x".repeat(40))); }
        let size = |n: &str| std::fs::metadata(d.path().join(n)).unwrap().len();
        assert!(size("log") <= MAX_LOG && size("log.old") <= MAX_LOG);
        assert!(std::fs::read_to_string(d.path().join("log")).unwrap().contains("line 4999"));
        for n in ["log", "log.old"] { assert_eq!(std::fs::metadata(d.path().join(n)).unwrap().permissions().mode() & 0o777, 0o600); }
    }
}
