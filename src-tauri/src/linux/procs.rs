//! The process table on Linux, read from /proc: nothing is spawned.
//!
//! What each field matches, checked against the tools in the tests below:
//!   `comm`      argv[0], `ps -o args`' first word
//!   `cpu_ns`    `ps -o time` (user + system CPU time, in the kernel's 10 ms ticks)
//!   `footprint` resident minus shared pages: System Monitor's Memory column
//!   `rss`       `ps -o rss`
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

pub use crate::other::identity::{ps, signal_selected, Proc};

/// The parts of /proc/<pid>/stat Hunt reads
/// `reaped`: page faults of the finished children it waited for. Every process has some, so it moves with each child.
struct Stat { name: String, ppid: i32, ticks: u64, start: u64, reaped: u64 }

/// "<pid> (<name>) <state> <ppid> ..." The name may hold spaces and brackets, so fields count from its last one.
fn parse_stat(line: &str) -> Option<Stat> {
    let (open, close) = (line.find('(')?, line.rfind(')')?);
    let f: Vec<&str> = line.get(close + 1..)?.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some(Stat { name: line.get(open + 1..close)?.into(), ppid: f.get(1)?.parse().ok()?, ticks: n(11)? + n(12)?, start: n(19)?, reaped: n(8)? })
}

fn text(path: String) -> Option<String> { std::fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned()) }

fn stat(pid: i32) -> Option<Stat> { parse_stat(&text(format!("/proc/{pid}/stat"))?) }

fn conf(name: i32) -> u64 { (unsafe { libc::sysconf(name) }).max(1) as u64 }
fn page() -> u64 { static P: OnceLock<u64> = OnceLock::new(); *P.get_or_init(|| conf(libc::_SC_PAGESIZE)) }
fn hz() -> u64 { static H: OnceLock<u64> = OnceLock::new(); *H.get_or_init(|| conf(libc::_SC_CLK_TCK)) }

/// When the machine started, seconds since the epoch. Read each time: a clock set after boot moves it.
fn boot() -> Option<u64> { text("/proc/stat".into())?.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok()) }

pub fn all_pids() -> Vec<i32> {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect()
}

/// Every argument. A process that retitled itself ("nginx: master process ...") has one.
pub fn argv(pid: i32) -> Option<Vec<String>> {
    let b = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let b = b.strip_suffix(&[0]).unwrap_or(&b);
    (!b.is_empty()).then(|| b.split(|&c| c == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
}

/// Chrome and Electron helpers write their whole command line over argv[0]: "/opt/x/chrome --type=renderer ..."
fn program(argv0: &str) -> &str { argv0.split(" --").next().unwrap_or(argv0) }

/// What to call a process by its `comm`. Only a path is cut to its last part: "ksoftirqd/0" and
/// "sshd: me@pts/0" hold a slash too. (A program started by a relative path is cut when it's read.)
pub fn basename(comm: &str) -> &str { if comm.starts_with('/') { crate::util::basename(comm) } else { comm } }

/// Only our own processes' are readable. An upgraded binary still running reads "<path> (deleted)".
pub fn exe_path(pid: i32) -> Option<String> {
    let p = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?.to_string_lossy().into_owned();
    Some(p.strip_suffix(" (deleted)").map(String::from).unwrap_or(p))
}

pub fn cwd(pid: i32) -> Option<PathBuf> { std::fs::read_link(format!("/proc/{pid}/cwd")).ok() }

pub fn read(pid: i32) -> Option<Proc> { Reader::default().read(pid) }

/// Its parent exited and nothing manages it: what a closed terminal leaves. Such a process goes to
/// pid 1 or the user's systemd. A service has the same parent, but lives in a cgroup of its own.
pub fn left_behind(p: &crate::table::Proc) -> bool {
    let adopted = p.ppid == 1 || stat(p.ppid).is_some_and(|s| s.name == "systemd");
    adopted && !text(format!("/proc/{}/cgroup", p.pid)).is_some_and(|c| c.lines().any(|l| l.trim_end().ends_with(".service")))
}

/// What doesn't change until a process runs another program (exec), which changes its kernel name (`stat`)
struct Fixed { start: u64, stat: String, uid: u32, comm: String, name: String }

/// Reads the table, remembering each process's fixed parts between reads. A process younger than a
/// minute is always read fresh: Node servers retitle themselves just after starting.
#[derive(Default)]
pub struct Reader { fixed: HashMap<i32, Fixed>, disk: HashMap<i32, Disk>, boot: Option<u64> }

const SETTLED: u64 = 60;

impl Reader {
    pub fn read(&mut self, pid: i32) -> Option<Proc> {
        if self.boot.is_none() { self.boot = boot(); }
        let s = stat(pid)?;
        let started = self.boot.map(|b| b + s.start / hz());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let young = started.is_none_or(|t| now.saturating_sub(t) < SETTLED);
        if young || self.fixed.get(&pid).is_none_or(|f| f.start != s.start || f.stat != s.name) {
            let uid = text(format!("/proc/{pid}/status"))?.lines().find_map(|l| l.strip_prefix("Uid:")?.split_whitespace().next()?.parse().ok())?;
            // The executable's name when it's a runtime (`process.title = "ng serve"` replaces the kernel's
            // name), when Node named its main thread, and when the kernel cut the name at 15 bytes
            let name = exe_path(pid).map(|e| basename(&e).to_string())
                .filter(|e| s.name.ends_with("MainThread") || s.name.len() == 15 || crate::settings::identify_runtime(e) != "other")
                .unwrap_or_else(|| s.name.clone());
            let comm = argv(pid).and_then(|a| a.first().map(|a| program(a).to_string())).filter(|a| !a.is_empty()).unwrap_or_else(|| name.clone());
            // "node_modules/.bin/x" is a path and "sshd: me@pts/0" a title; a kernel thread has no argv
            let comm = if comm != name && !comm.starts_with('/') && !comm.contains(' ') { crate::util::basename(&comm).to_string() } else { comm };
            self.fixed.insert(pid, Fixed { start: s.start, stat: s.name, uid, comm, name });
        }
        let f = &self.fixed[&pid];
        let mine = f.uid == unsafe { libc::getuid() };
        let pages: Vec<u64> = text(format!("/proc/{pid}/statm"))?.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        let (rss, shared) = (*pages.get(1)?, *pages.get(2)?);
        Some(Proc {
            pid, ppid: s.ppid, uid: f.uid, comm: f.comm.clone(), name: f.name.clone(), nfiles: mine as u32, started,
            cpu_ns: Some(s.ticks * (1_000_000_000 / hz())),
            footprint: Some(rss.saturating_sub(shared) * page()), rss: Some(rss * page()),
            disk: if mine { self.disk(pid, s.start, s.reaped) } else { None },
        })
    }

    /// Every process, keyed by pid; forgets the ones that are gone
    pub fn snapshot(&mut self) -> HashMap<i32, Proc> {
        self.boot = boot();
        let out: HashMap<i32, Proc> = all_pids().into_iter().filter_map(|p| self.read(p)).map(|p| (p.pid, p)).collect();
        self.fixed.retain(|pid, _| out.contains_key(pid));
        self.disk.retain(|pid, _| out.contains_key(pid));
        out
    }

    /// What this process itself read and wrote; never falls while it lives. The kernel's total also takes
    /// in every finished child the process waited for, whose bytes Hunt already counted at the child.
    /// Its threads' own totals don't, but they go when a thread ends. So the total's growth counts,
    /// except when a child was waited for since the last reading: then the threads' growth does.
    /// ponytail: that one reading misses what a thread wrote if it also ended since the last.
    /// The threads are read only when the total moved, so an idle process costs one file as before.
    fn disk(&mut self, pid: i32, start: u64, reaped: u64) -> Option<(u64, u64)> {
        let total = io(&format!("/proc/{pid}/io"))?;
        let last = self.disk.get(&pid).filter(|d| d.start == start);
        if let Some(d) = last.filter(|d| d.total == total) {
            let own = d.own;
            self.disk.get_mut(&pid)?.reaped = reaped; // a child that used no disk
            return Some(own);
        }
        let threads: HashMap<i32, (u64, u64)> = std::fs::read_dir(format!("/proc/{pid}/task")).ok()?.flatten()
            .filter_map(|e| { let tid = e.file_name().to_str()?.parse().ok()?; Some((tid, io(&format!("/proc/{pid}/task/{tid}/io"))?)) }).collect();
        // `reaped` was read before the total and is read again after it, so no child slips in between
        let alone = stat(pid)?.reaped == reaped && last.map_or(0, |d| d.reaped) == reaped;
        let (own, before) = last.map_or(((0, 0), (0, 0)), |d| (d.own, d.total));
        let grown = if alone { (total.0.saturating_sub(before.0), total.1.saturating_sub(before.1)) } else {
            threads.iter().map(|(tid, t)| {
                let b = last.and_then(|d| d.threads.get(tid)).copied().unwrap_or_default();
                (t.0.saturating_sub(b.0), t.1.saturating_sub(b.1))
            }).fold((0, 0), |a, t| (a.0 + t.0, a.1 + t.1))
        };
        let own = (own.0 + grown.0, own.1 + grown.1);
        self.disk.insert(pid, Disk { start, reaped, total, own, threads });
        Some(own)
    }
}

/// The last reading of a process's disk use: the kernel's total, and what was its own
struct Disk { start: u64, reaped: u64, total: (u64, u64), own: (u64, u64), threads: HashMap<i32, (u64, u64)> }

/// Bytes that reached a disk, not the page cache. The kernel shows it for our own processes only.
fn io(path: &str) -> Option<(u64, u64)> {
    let t = text(path.into())?;
    let n = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)?.trim().parse().ok());
    Some((n("read_bytes:")?, n("write_bytes:")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn sh(cmd: &str) -> String { String::from_utf8(Command::new("sh").args(["-c", cmd]).env("LC_ALL", "C").output().unwrap().stdout).unwrap() }

    #[test]
    fn stat_names_may_hold_brackets_and_spaces() {
        let s = parse_stat("42 (a) b (c) S 7 1 1 0 -1 0 0 0 0 0 30 12 0 0 20 0 1 0 9000 0 0 0").unwrap();
        assert_eq!((s.name.as_str(), s.ppid, s.ticks, s.start), ("a) b (c", 7, 42, 9000));
        assert!(parse_stat("42 (gone").is_none());
    }

    #[test]
    fn a_command_line_in_argv0_is_cut_to_the_program() {
        assert_eq!(program("/opt/google/chrome/chrome --type=renderer --lang=en"), "/opt/google/chrome/chrome");
        assert_eq!(program("claude bg-pty-host"), "claude bg-pty-host");
        assert_eq!(program("/home/me/My Apps/tool"), "/home/me/My Apps/tool");
    }

    #[test]
    fn one_process_matches_ps() {
        let mut child = crate::other::sleeper();
        let pid = child.id() as i32;
        let p = read(pid).unwrap();
        let line = sh(&format!("ps -o ppid=,uid=,rss=,etimes=,comm= -p {pid}"));
        let f: Vec<&str> = line.split_whitespace().collect();
        let n = |i: usize| f[i].parse::<i64>().unwrap();
        assert_eq!((p.ppid as i64, p.uid as i64, p.name.as_str()), (n(0), n(1), f[4]));
        assert_eq!(p.rss.unwrap() / 1024, n(2) as u64, "resident KB, idle process");
        let started = crate::util::now_ms() / 1000 - n(3);
        // boot time, start and age are each cut to whole seconds
        assert!((p.started.unwrap() as i64 - started).abs() <= 2, "{} and {started}", p.started.unwrap());
        assert_eq!(argv(pid).unwrap(), ["sleep", "60"]);
        assert_eq!(cwd(pid).unwrap(), std::env::current_dir().unwrap());
        assert_eq!(exe_path(pid).unwrap(), std::fs::canonicalize(sh("command -v sleep").trim()).unwrap().to_string_lossy());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(read(pid).is_none());
    }

    #[test]
    fn a_process_that_runs_another_program_gets_its_name() {
        let mut child = Command::new("sh").args(["-c", "read x; exec sleep 60"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
        let pid = child.id() as i32;
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut r = Reader::default();
        let before = r.read(pid).unwrap();
        r.boot = Some(1); // as if it started long ago: its fixed parts come from the first read
        child.stdin.take().unwrap(); // closes it, so `read` returns
        std::thread::sleep(std::time::Duration::from_millis(300));
        let after = r.read(pid).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!before.comm.contains("sleep"));
        assert_eq!((after.comm.as_str(), after.name.as_str()), ("sleep", "sleep"));
        assert!(after.cpu_ns >= before.cpu_ns, "the same process, so its CPU time goes on");
    }

    #[test]
    fn names_that_hold_a_slash_stay_whole() {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new("sleep").arg0("sshd: me@pts/0").arg("60").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let ps = crate::other::identity::ps();
        let rows = crate::top::others(&ps, &HashMap::new(), u32::MAX, &[]);
        let me = child.id() as i32;
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(rows.iter().find(|r| r.pid == me).unwrap().name, "sshd: me@pts/0");
        for l in sh("ps -eo pid=,comm=").lines().filter(|l| l.contains(" ksoftirqd/") || l.contains(" cpuhp/")) {
            let (pid, name) = l.trim().split_once(' ').unwrap();
            assert_eq!(rows.iter().find(|r| r.pid.to_string() == pid).unwrap().name, name);
        }
        assert!(rows.iter().any(|r| r.name == "ksoftirqd/0"), "this computer shows its kernel threads");
        assert!(rows.iter().any(|r| r.name == "systemd-journald") && !rows.iter().any(|r| r.name.starts_with('/')), "a path is still cut to its last part");
    }

    /// Writes on command: `own n` itself, `thread n` in a thread that ends, `child n` in a child it waits for (MB)
    const WRITER: &str = r#"
import os, subprocess, sys, threading
W = "import os,sys\nf=open(sys.argv[1],'wb');f.write(b'x'*(int(sys.argv[2])<<20));f.flush();os.fsync(f.fileno())"
def write(name, mb):
    sys.argv = ['', name, mb]; exec(W, {})
n = 0
print('ready', flush=True)
for line in sys.stdin:
    for job in line.strip().split(','):
        kind, mb = job.split(); n += 1; name = f'{kind}{n}'
        if kind == 'own': write(name, mb)
        if kind == 'thread': t = threading.Thread(target=write, args=(name, mb)); t.start(); t.join()
        if kind == 'child': subprocess.run([sys.executable, '-c', W, name, mb], check=True)
    print('done', flush=True)
"#;

    #[test]
    fn disk_use_of_a_finished_child_is_not_its_parents() {
        use std::io::{BufRead, Write};
        let dir = tempfile::tempdir_in("/var/tmp").unwrap(); // a disk: memory-backed folders aren't counted
        let mut p = Command::new("python3").args(["-c", WRITER]).current_dir(dir.path()).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let (pid, mut to, mut from) = (p.id() as i32, p.stdin.take().unwrap(), std::io::BufReader::new(p.stdout.take().unwrap()).lines());
        assert_eq!(from.next().unwrap().unwrap(), "ready");
        let mut r = Reader::default();
        let kernel = || text(format!("/proc/{pid}/io")).unwrap().lines().find_map(|l| l.strip_prefix("write_bytes: ")?.parse::<u64>().ok()).unwrap();
        let (mut ours, mut theirs) = (r.read(pid).unwrap().disk.unwrap().1, kernel());
        let mut step = |job: &str| {
            writeln!(to, "{job}").unwrap();
            assert_eq!(from.next().unwrap().unwrap(), "done");
            let (o, k) = (r.read(pid).unwrap().disk.unwrap().1, kernel());
            assert!(o >= ours, "the total fell, which table.rs reads as another process");
            let moved = ((o - ours) as f64 / 1048576.0, (k - theirs) as f64 / 1048576.0);
            (ours, theirs) = (o, k);
            println!("{job}: Hunt {:.1} MB more, the kernel's own total {:.1} MB more", moved.0, moved.1);
            moved
        };
        let steps = [("own 8", 8.0, 8.0), ("thread 4", 4.0, 4.0), ("child 32", 0.0, 32.0), ("own 8,child 32", 8.0, 40.0), ("own 2,thread 4", 6.0, 6.0), ("child 16", 0.0, 16.0)]
            .map(|(job, own, all)| (job, own, all, step(job)));
        let first_sight = Reader::default().read(pid).unwrap().disk.unwrap().1 as f64 / 1048576.0;
        drop(to);
        p.wait().unwrap();
        for (job, own, all, (o, k)) in steps {
            assert!((k - all).abs() < 1.0, "{job}: the kernel adds a finished child's bytes to its parent's: {k}");
            assert!((o - own).abs() < 1.0, "{job}: {o} MB, not {own}");
        }
        assert!(first_sight < 27.0, "seen late, a parent still doesn't hold its children's 80 MB: {first_sight}");
    }

    #[test]
    fn cost_of_the_reads() {
        let mut p = Command::new("python3").args(["-c", "import threading,time\nfor _ in range(39): threading.Thread(target=time.sleep,args=(20,),daemon=True).start()\nprint('ready',flush=True)\ntime.sleep(20)"]).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(p.stdout.take().unwrap()), &mut line).unwrap();
        let pid = p.id() as i32;
        let time = |what: &str, f: &mut dyn FnMut()| { let t = std::time::Instant::now(); for _ in 0..500 { f(); } println!("COST {what}: {:.1} us", t.elapsed().as_secs_f64() * 1e6 / 500.0); };
        time("one total", &mut || { io(&format!("/proc/{pid}/io")); });
        time("its 40 threads", &mut || { for e in std::fs::read_dir(format!("/proc/{pid}/task")).unwrap().flatten() { io(&format!("/proc/{pid}/task/{}/io", e.file_name().to_str().unwrap())); } });
        let mut r = Reader::default();
        time("Hunt's disk reading, idle", &mut || { r.disk(pid, 1, 0); });
        time("Hunt's disk reading, after a write", &mut || { r.disk.get_mut(&pid).unwrap().total.0 = 1; r.disk(pid, 1, 0); });
        p.kill().unwrap(); p.wait().unwrap();
        let mut r = Reader::default();
        r.snapshot();
        time("a whole poll", &mut || { r.snapshot(); });
        let own: Vec<i32> = r.snapshot().values().filter(|p| p.disk.is_some()).map(|p| p.pid).collect();
        let n = own.iter().map(|p| std::fs::read_dir(format!("/proc/{p}/task")).map_or(0, |d| d.count())).sum::<usize>();
        println!("COST {} processes, {} own with {n} threads", all_pids().len(), own.len());
        time("every own thread every poll", &mut || { for p in &own { for e in std::fs::read_dir(format!("/proc/{p}/task")).into_iter().flatten().flatten() { io(&format!("/proc/{p}/task/{}/io", e.file_name().to_str().unwrap())); } } });
    }

    #[test]
    fn private_memory_matches_the_kernels_exact_count() {
        let mut v = vec![0u8; 64 << 20];
        for i in (0..v.len()).step_by(4096) { v[i] = 1; }
        let ours = read(std::process::id() as i32).unwrap().footprint.unwrap() / 1024;
        let kb = |k: &str| text("/proc/self/smaps_rollup".into()).unwrap().lines().find_map(|l| l.strip_prefix(k)?.trim().strip_suffix(" kB")?.parse::<u64>().ok()).unwrap();
        let exact = kb("Anonymous:");
        println!("private memory: Hunt {ours} KB, smaps_rollup {exact} KB");
        assert!(ours.abs_diff(exact) < 2048, "{ours} and {exact} KB");
        assert!(v[4096] == 1 && ours > 64 << 10);
    }

    #[test]
    fn the_table_holds_what_ps_lists() {
        let ours = Reader::default().snapshot();
        let list = sh("ps -eo pid=,uid=,comm=");
        let theirs: Vec<(i32, u32)> = list.lines().filter(|l| !l.ends_with(" ps") && !l.ends_with(" sh")).filter_map(|l| { let mut f = l.split_whitespace(); Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?)) }).collect();
        let missing = theirs.iter().filter(|(pid, uid)| ours.get(pid).is_none_or(|p| p.uid != *uid)).count();
        println!("processes: Hunt {}, ps {}, only in ps {missing}", ours.len(), theirs.len());
        assert!(missing <= 3, "{missing} of {} missing", theirs.len()); // other tests start and end processes meanwhile
    }

    #[test]
    fn total_cpu_time_matches_ps() {
        let t = std::time::Instant::now();
        let mut x = 0u64;
        while t.elapsed().as_millis() < 1500 { x = x.wrapping_mul(31).wrapping_add(7); }
        let pid = std::process::id() as i32;
        let ours = read(pid).unwrap().cpu_ns.unwrap() as f64 / 1e9;
        let theirs: f64 = sh(&format!("ps -o cputimes= -p {pid}")).trim().parse().unwrap(); // whole seconds, cut
        println!("CPU time: Hunt {ours:.2} s, ps {theirs} s ({})", x % 2);
        assert!(ours >= 1.3 && ours - theirs < 1.5 && theirs - ours < 0.5);
    }

    #[test]
    fn a_managed_service_is_not_left_behind() {
        let child = |ppid| crate::table::Proc { pid: std::process::id() as i32, ppid, ..Default::default() };
        assert!(!left_behind(&child(std::process::id() as i32)), "its parent is there");
        let service = text("/proc/self/cgroup".into()).unwrap().lines().any(|l| l.ends_with(".service"));
        assert_eq!(left_behind(&child(1)), !service);
    }
}
