//! The process table on Windows, from the one call Task Manager is built on
//! (NtQuerySystemInformation): every process, other users' included, with nothing spawned.
//! Paths come out with forward slashes, which Windows accepts, so the shared code can split them.
//!
//! What each field matches, checked against the tools in the tests below:
//!   `cpu_ns`    Get-Process' CPU (user + kernel time)
//!   `footprint` the private working set: Task Manager's Memory column
//!   `rss`       Get-Process' WorkingSet64
//!   `disk`      never read: Windows counts pipes and sockets in with files
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::OnceLock;
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_VM_READ};
use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

pub use crate::other::identity::{check_selected, ps, signal_selected, Proc};

/// The uid of the signed-in user's processes. Windows has no uids: every other process gets 0.
pub const ME: u32 = 1;

/// SYSTEM_PROCESS_INFORMATION in full: windows-sys leaves the times and the private set out
#[repr(C)]
struct Info {
    next: u32, threads: u32, private: i64, hard_faults: u32, threads_peak: u32, cycles: u64,
    created: i64, user: i64, kernel: i64, name: UNICODE_STRING, priority: i32,
    pid: usize, ppid: usize, handles: u32, session: u32, key: usize,
    virtual_peak: usize, virtual_size: usize, faults: u32, working_peak: usize, working: usize,
}

struct Raw { pid: i32, ppid: i32, name: String, created: i64, cpu: u64, private: u64, working: u64 }

unsafe fn wide(p: *const u16, len: usize) -> String { if p.is_null() { String::new() } else { String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) }) } }

/// An owned handle
struct Handle(HANDLE);
impl Drop for Handle { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
fn open(pid: i32, access: u32) -> Option<Handle> {
    let h = unsafe { OpenProcess(access, 0, pid as u32) };
    (!h.is_null()).then_some(Handle(h))
}

fn table() -> Vec<Raw> {
    let mut buf: Vec<u64> = vec![0; 64 * 1024];
    let mut len = 0u32;
    loop {
        let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) };
        if status == STATUS_INFO_LENGTH_MISMATCH { buf.resize(len as usize / 8 + 8 * 1024, 0); continue; } // room for processes born since
        if status < 0 { return vec![]; }
        break;
    }
    let (mut out, mut at) = (vec![], 0usize);
    loop {
        // each entry says where the next begins; its name lies in the same buffer
        let i = unsafe { &*(buf.as_ptr().cast::<u8>().add(at).cast::<Info>()) };
        // pid 0 is the idle loop: its CPU time is time nobody used
        if i.pid != 0 {
            out.push(Raw {
                pid: i.pid as i32, ppid: i.ppid as i32, name: unsafe { wide(i.name.Buffer, i.name.Length as usize / 2) },
                created: i.created, cpu: (i.user + i.kernel) as u64 * 100, private: i.private as u64, working: i.working as u64,
            });
        }
        if i.next == 0 { break; }
        at += i.next as usize;
    }
    // Windows keeps the parent's number after the parent is gone, and gives it to a new process:
    // only one that is running and started first is really the parent
    let born: HashMap<i32, i64> = out.iter().map(|p| (p.pid, p.created)).collect();
    for p in &mut out { if born.get(&p.ppid).is_none_or(|b| *b > p.created) { p.ppid = 0; } }
    out
}

pub fn all_pids() -> Vec<i32> { table().into_iter().map(|p| p.pid).collect() }

/// 100 ns steps since 1601 to seconds since 1970
fn epoch(t: i64) -> Option<u64> { (t > 0).then(|| ((t - 116_444_736_000_000_000) / 10_000_000) as u64) }

pub fn slashes(p: &str) -> String { p.strip_prefix(r"\\?\").unwrap_or(p).replace('\\', "/") }

pub fn exe_path(pid: i32) -> Option<String> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = vec![0u16; 32768];
    let mut n = buf.len() as u32;
    (unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut n) } != 0).then(|| slashes(&String::from_utf16_lossy(&buf[..n as usize])))
}

/// Who a process runs as: its token's TOKEN_USER, which holds the SID it points at
fn owner(process: HANDLE) -> Option<Vec<u64>> {
    let mut token = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 { return None; }
    let token = Handle(token);
    let mut buf = vec![0u64; 32]; // a SID is at most 68 bytes
    let mut n = 0;
    (unsafe { GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut n) } != 0).then_some(buf)
}

pub fn uid(pid: i32) -> u32 {
    static MINE: OnceLock<Option<Vec<u64>>> = OnceLock::new();
    let mine = MINE.get_or_init(|| owner(unsafe { GetCurrentProcess() }));
    let theirs = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).and_then(|h| owner(h.0));
    let (Some(a), Some(b)) = (mine, &theirs) else { return 0 };
    let sid = |v: &Vec<u64>| unsafe { (*v.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    if unsafe { EqualSid(sid(a), sid(b)) } != 0 { ME } else { 0 }
}

/// The signed-in user's SID, as text
pub fn my_sid() -> String {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    let Some(o) = owner(unsafe { GetCurrentProcess() }) else { return String::new() };
    let mut s = null_mut();
    unsafe {
        if ConvertSidToStringSidW((*o.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut s) == 0 { return String::new(); }
        let out = wide(s, (0..).take_while(|&i| *s.add(i) != 0).count());
        LocalFree(s.cast());
        out
    }
}

/// Every argument, split the way the C runtime does
pub fn argv(pid: i32) -> Option<Vec<String>> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = vec![0u64; 9 * 1024]; // a command line is at most 64 KB
    let mut n = 0;
    if unsafe { NtQueryInformationProcess(h.0, ProcessCommandLineInformation, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut n) } < 0 { return None; }
    let s = unsafe { &*buf.as_ptr().cast::<UNICODE_STRING>() };
    let mut line: Vec<u16> = if s.Buffer.is_null() { vec![] } else { unsafe { std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2) }.to_vec() };
    if line.is_empty() { return None; } // CommandLineToArgvW would answer with our own path
    line.push(0);
    let mut count = 0;
    let args = unsafe { CommandLineToArgvW(line.as_ptr(), &mut count) };
    if args.is_null() { return None; }
    let out = (0..count as usize).map(|i| unsafe { let p = *args.add(i); wide(p, (0..).take_while(|&k| *p.add(k) != 0).count()) }).collect();
    unsafe { LocalFree(args.cast()) };
    Some(out)
}

/// Copy a value out of another process
unsafe fn peek<T>(h: HANDLE, at: usize) -> Option<T> {
    let mut v: T = unsafe { zeroed() };
    let mut n = 0;
    (unsafe { ReadProcessMemory(h, at as *const c_void, (&raw mut v).cast(), size_of::<T>(), &mut n) } != 0 && n == size_of::<T>()).then_some(v)
}

/// The project folder a process runs in. Windows has no call for it: it's in the process's own
/// memory, at offsets every 64-bit Windows shares, and for a 32-bit program at others. A program started from its shortcut runs in the
/// folder it's installed in, and a service in the system's: neither is a project, so None.
pub fn cwd(pid: i32) -> Option<PathBuf> { raw_cwd(pid).filter(|d| !installed(d)).map(PathBuf::from) }

pub fn raw_cwd(pid: i32) -> Option<String> {
    use windows_sys::Wdk::System::Threading::{ProcessBasicInformation, ProcessWow64Information};
    const PARAMETERS: usize = 0x20; // PEB.ProcessParameters
    const CURRENT_DIR: usize = 0x38; // RTL_USER_PROCESS_PARAMETERS.CurrentDirectory.DosPath
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)?;
    let mut basic = [0usize; 6]; // PROCESS_BASIC_INFORMATION: the PEB's address comes second
    let mut n = 0;
    if unsafe { NtQueryInformationProcess(h.0, ProcessBasicInformation, basic.as_mut_ptr().cast(), size_of_val(&basic) as u32, &mut n) } < 0 { return None; }
    // a 32-bit program keeps its own, with 32-bit addresses; the 64-bit one beside it isn't kept up to date
    let mut small = 0usize;
    let is_small = unsafe { NtQueryInformationProcess(h.0, ProcessWow64Information, (&raw mut small).cast(), size_of::<usize>() as u32, &mut n) } >= 0 && small != 0;
    let (len, at) = if is_small {
        let params: u32 = unsafe { peek(h.0, small + 0x10) }?;
        let [len, at]: [u32; 2] = unsafe { peek(h.0, params as usize + 0x24) }?;
        (len & 0xffff, at as usize) // the low half: the high one is the room it has
    } else {
        let params: usize = unsafe { peek(h.0, basic[1] + PARAMETERS) }?;
        let s: UNICODE_STRING = unsafe { peek(h.0, params.wrapping_add(CURRENT_DIR)) }?;
        (s.Length as u32, s.Buffer as usize)
    };
    let mut buf = vec![0u16; len as usize / 2];
    if buf.is_empty() || unsafe { ReadProcessMemory(h.0, at as *const c_void, buf.as_mut_ptr().cast(), buf.len() * 2, null_mut()) } == 0 { return None; }
    Some(slashes(&String::from_utf16_lossy(&buf)).trim_end_matches('/').to_string())
}

fn installed(dir: &str) -> bool {
    let dir = dir.to_lowercase() + "/";
    dir.len() <= 3 || ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "LOCALAPPDATA"].iter()
        .filter_map(|v| std::env::var(v).ok()).any(|v| dir.starts_with(&(slashes(&v).to_lowercase() + "/")))
}

pub fn read(pid: i32) -> Option<Proc> {
    let raw = table().into_iter().find(|p| p.pid == pid)?;
    // on a busy computer an ended process stays in the table for some milliseconds, with its last thread
    if open(pid, PROCESS_SYNCHRONIZE).is_some_and(|h| unsafe { WaitForSingleObject(h.0, 0) } == WAIT_OBJECT_0) { return None; }
    Some(Reader::default().proc(raw))
}

/// Windows keeps no trace of a closed terminal: many programs outlive what started them
pub fn left_behind(_: &crate::table::Proc) -> bool { false }

struct Fixed { created: i64, uid: u32, comm: String }

/// Reads the table, remembering each process's owner and path between reads
#[derive(Default)]
pub struct Reader { fixed: HashMap<i32, Fixed> }

impl Reader {
    fn proc(&mut self, p: Raw) -> Proc {
        if self.fixed.get(&p.pid).is_none_or(|f| f.created != p.created) {
            let comm = exe_path(p.pid).unwrap_or_else(|| p.name.clone());
            self.fixed.insert(p.pid, Fixed { created: p.created, uid: uid(p.pid), comm });
        }
        let f = &self.fixed[&p.pid];
        Proc {
            pid: p.pid, ppid: p.ppid, uid: f.uid, comm: f.comm.clone(), nfiles: (f.uid == ME) as u32, started: epoch(p.created),
            name: match p.name.rsplit_once('.') { Some((n, e)) if e.eq_ignore_ascii_case("exe") => n.into(), _ => p.name }, // PING.EXE too
            cpu_ns: Some(p.cpu), footprint: Some(p.private), rss: Some(p.working), disk: None,
        }
    }

    /// Every process, keyed by pid; forgets the ones that are gone
    pub fn snapshot(&mut self) -> HashMap<i32, Proc> {
        let out: HashMap<i32, Proc> = table().into_iter().map(|p| (p.pid, self.proc(p))).collect();
        self.fixed.retain(|pid, _| out.contains_key(pid));
        out
    }
}

/// What PowerShell says, for the tests here and in sys.rs and fds.rs
#[cfg(test)]
pub(crate) fn powershell(cmd: &str) -> String {
    let o = std::process::Command::new("powershell").args(["-NoProfile", "-Command", cmd]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_is_windows_own() {
        assert_eq!((size_of::<usize>(), std::mem::offset_of!(Info, created), std::mem::offset_of!(Info, name), std::mem::offset_of!(Info, pid), std::mem::offset_of!(Info, working)), (8, 32, 56, 80, 144));
    }

    #[test]
    fn one_process_matches_get_process() {
        let mut child = crate::other::sleeper();
        let pid = child.id() as i32;
        let p = read(pid).unwrap();
        let out = powershell(&format!("$c = Get-CimInstance Win32_Process -Filter 'ProcessId={pid}'; $p = Get-Process -Id {pid}; $c.ParentProcessId; $c.ExecutablePath; $p.WorkingSet64; [DateTimeOffset]::new($p.StartTime).ToUnixTimeSeconds(); $p.Name"));
        let f: Vec<&str> = out.lines().collect();
        assert_eq!(p.ppid.to_string(), f[0]);
        assert_eq!(p.comm.to_lowercase(), f[1].replace('\\', "/").to_lowercase());
        let theirs = f[2].parse::<f64>().unwrap();
        println!("resident memory of ping: Hunt {}, Get-Process {theirs}", p.rss.unwrap());
        assert!((p.rss.unwrap() as f64 - theirs).abs() < theirs * 0.05);
        assert_eq!(p.started.unwrap().to_string(), f[3]);
        assert_eq!((p.name.to_lowercase(), p.uid, p.nfiles), (f[4].to_lowercase(), ME, 1));
        assert_eq!(argv(pid).unwrap()[1..], ["-n", "60", "127.0.0.1"]);
        assert_eq!(raw_cwd(pid).unwrap().to_lowercase(), slashes(std::env::current_dir().unwrap().to_str().unwrap()).to_lowercase());
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(read(pid).is_none());
    }

    /// While others read the table all the time, Windows is slower to take an ended process out of it
    #[test]
    fn an_ended_process_is_gone_at_once() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let (stop, mut listed) = (AtomicBool::new(false), 0);
        let alive = std::thread::scope(|s| {
            for _ in 0..4 { s.spawn(|| while !stop.load(Relaxed) { table(); }); }
            let alive = (0..60).filter(|_| {
                let mut child = std::process::Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
                let pid = child.id() as i32;
                let before = read(pid).is_some();
                child.kill().unwrap();
                child.wait().unwrap();
                let after = read(pid).is_some();
                listed += table().iter().any(|p| p.pid == pid) as u32;
                !before || after
            }).count();
            stop.store(true, Relaxed);
            alive
        });
        println!("{listed} of 60 ended processes were still in the table");
        assert_eq!(alive, 0);
    }

    #[test]
    fn private_memory_matches_task_managers_counter() {
        let mut v = vec![0u8; 64 << 20];
        for i in (0..v.len()).step_by(4096) { v[i] = 1; }
        let pid = std::process::id() as i32;
        // other tests run in this process and move its memory between the two readings, so one pair of five has to agree
        let close = (0..5).any(|_| {
            let theirs: f64 = powershell(&format!("(Get-CimInstance Win32_PerfRawData_PerfProc_Process -Filter 'IDProcess={pid}').WorkingSetPrivate")).parse().unwrap();
            let ours = read(pid).unwrap().footprint.unwrap() as f64;
            println!("private memory: Hunt {ours}, the performance counter {theirs}");
            (ours - theirs).abs() < 4e6 && ours > (64 << 20) as f64
        });
        assert!(close && v[4096] == 1);
    }

    #[test]
    fn the_table_holds_what_get_process_lists() {
        let ours = Reader::default().snapshot();
        let out = powershell("Get-Process | Where-Object Id -ne 0 | Where-Object Id -ne $PID | ForEach-Object Id");
        let theirs: Vec<i32> = out.lines().filter_map(|l| l.trim().parse().ok()).collect();
        let missing = theirs.iter().filter(|p| !ours.contains_key(p)).count();
        println!("processes: Hunt {}, Get-Process {}, only in Get-Process {missing}", ours.len(), theirs.len());
        assert!(theirs.len() > 10 && missing <= 5); // other tests start and end processes meanwhile
        assert!(ours.values().any(|p| p.uid == 0) && ours.values().any(|p| p.uid == ME));
    }

    #[test]
    fn cpu_time_matches_get_process() {
        let t = std::time::Instant::now();
        let mut x = 0u64;
        while t.elapsed().as_millis() < 1500 { x = x.wrapping_mul(31).wrapping_add(7); }
        let pid = std::process::id() as i32;
        let before = read(pid).unwrap().cpu_ns.unwrap() as f64 / 1e9;
        let theirs: f64 = powershell(&format!("(Get-Process -Id {pid}).TotalProcessorTime.TotalSeconds")).parse().unwrap();
        let after = read(pid).unwrap().cpu_ns.unwrap() as f64 / 1e9;
        println!("CPU time: Hunt {before:.2} s before and {after:.2} s after, Get-Process {theirs:.2} s ({})", x % 2);
        assert!(before > 1.0 && before <= theirs + 0.02 && theirs <= after + 0.02);
    }

    #[test]
    fn an_install_folder_is_not_a_project() {
        let root = slashes(&std::env::var("SystemRoot").unwrap());
        assert!(installed("C:") && installed(&root) && installed(&format!("{root}/System32")));
        assert!(!installed("C:/code/app"));
    }
}
