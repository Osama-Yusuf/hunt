//! One process as the table sees it, and the check that a signal reaches the one you picked.
use crate::util::{ApiErr, ApiResult};

#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    /// argv[0] on Linux, the executable's path on Windows; the kernel's name when neither is readable
    pub comm: String,
    pub name: String,
    /// 1 when its sockets can be read (our own processes), else 0
    pub nfiles: u32,
    /// seconds since the epoch
    pub started: Option<u64>,
    /// user + system CPU time, nanoseconds
    pub cpu_ns: Option<u64>,
    /// private memory in bytes: what a process holds alone (see procs.rs)
    pub footprint: Option<u64>,
    pub rss: Option<u64>,
    /// bytes read from and written to disk since it started
    pub disk: Option<(u64, u64)>,
}

/// Every process in `top.rs`'s shape. Unlike on a Mac, no tool is needed to see other users'.
pub fn ps() -> crate::top::Ps {
    static READER: std::sync::LazyLock<std::sync::Mutex<crate::procs::Reader>> = std::sync::LazyLock::new(Default::default);
    READER.lock().unwrap().snapshot().into_values().map(|p| {
        let mem = p.footprint.or(p.rss).unwrap_or(0) as f64 / 1048576.0;
        (p.pid, (p.uid, p.cpu_ns.unwrap_or(0) as f64 / 1e9, crate::util::round1(mem), p.comm))
    }).collect()
}

/// Hunt itself and what it started (the web view's processes): never killed from its own list
pub(crate) fn me(pid: &str) -> bool {
    let mine = std::process::id() as i32;
    let mut cur = pid.parse::<i32>().ok();
    for _ in 0..20 {
        match cur { Some(p) if p == mine => return true, Some(p) if p > 1 => cur = crate::procs::read(p).map(|x| x.ppid), _ => return false }
    }
    false
}

/// Re-read the system's table immediately before acting on a displayed PID.
pub fn signal_selected(pid: i32, started: Option<i64>, sig: i32) -> ApiResult<()> {
    check_selected(pid, started)?;
    if unsafe { super::libc::kill(pid, sig) } == 0 { return Ok(()); }
    Err(ApiErr::new(500, format!("Couldn't signal {pid}: {}", std::io::Error::last_os_error())))
}

/// It's still the process that was picked, and one of the user's own
pub fn check_selected(pid: i32, started: Option<i64>) -> ApiResult<()> {
    check_identity(pid, started, || crate::procs::read(pid).map(|p| (p.uid, p.started.map(|s| s as i64 * 1000))))?;
    #[cfg(target_os = "linux")]
    if crate::sources::apps::session(pid) == Some(true) { return Err(ApiErr::bad(crate::sources::apps::SESSION)); }
    Ok(())
}

fn check_identity(pid: i32, started: Option<i64>, current: impl FnOnce() -> Option<(u32, Option<i64>)>) -> ApiResult<()> {
    let started = started.ok_or_else(|| ApiErr::new(410, "That process is no longer identifiable in the latest table"))?;
    if crate::sources::apps::me(&pid.to_string()) { return Err(ApiErr::bad("That's Hunt itself")); }
    let (uid, current_start) = current().ok_or_else(|| ApiErr::gone("That process is gone"))?;
    if uid != unsafe { super::libc::getuid() } { return Err(ApiErr::bad("That process belongs to the system or another user")); }
    if current_start != Some(started) { return Err(ApiErr::gone("That process is gone")); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_stale_selection_identities() {
        let uid = unsafe { super::super::libc::getuid() };
        let me = std::process::id() as i32;
        let pid = 999_999;
        for (pid, started, current) in [
            (pid, None, Some((uid, Some(1000)))),
            (pid, Some(1000), Some((uid, Some(2000)))),
            (pid, Some(1000), Some((uid, None))),
            (pid, Some(1000), None),
            (pid, Some(1000), Some((uid ^ 1, Some(1000)))),
            (me, Some(1000), Some((uid, Some(1000)))),
        ] {
            assert!(check_identity(pid, started, || current).is_err());
        }
        check_identity(pid, Some(2000), || Some((uid, Some(2000)))).unwrap();
    }

    /// The whole path, on a process Hunt didn't start, is in scripts/cross-platform/check.mjs
    #[test]
    fn what_hunt_started_is_refused_and_a_signal_ends_a_process() {
        use super::super::libc::{kill, SIGTERM};
        let mut child = crate::other::sleeper();
        let pid = child.id() as i32;
        let started = crate::procs::read(pid).unwrap().started.unwrap() as i64 * 1000;
        assert_eq!(signal_selected(pid, Some(started), SIGTERM).unwrap_err().msg, "That's Hunt itself");
        assert_eq!(unsafe { kill(pid, 0) }, 0);
        assert!(child.try_wait().unwrap().is_none());
        assert_eq!(unsafe { kill(pid, SIGTERM) }, 0);
        child.wait().unwrap();
        assert_ne!(unsafe { kill(pid, 0) }, 0);
    }
}
