//! Open files and sockets of a process, from the kernel (libproc): what `lsof` reported,
//! without spawning it. Only our own user's processes are readable, as with plain `lsof`.
use libproc::libproc::file_info::{pidfdinfo, ListFDs, PIDFDInfo, PIDFDInfoFlavor, ProcFDType};
use libproc::libproc::net_info::{SocketFDInfo, SocketInfoKind, TcpSIState};
use libproc::libproc::proc_pid::listpidinfo;
use std::ffi::CStr;

/// A TCP socket a process listens on
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Listener {
    pub port: u16,
    /// only on loopback (127.x, ::1): nothing else on the network can reach it
    pub local: bool,
    /// bound to one address, not all of them (a VM bridge, one interface): reachable there only
    pub only: Option<std::net::IpAddr>,
}

fn fds(pid: i32, max: usize) -> Vec<(i32, ProcFDType)> {
    listpidinfo::<ListFDs>(pid, max)
        .map(|v| v.into_iter().map(|f| (f.proc_fd, ProcFDType::from(f.proc_fdtype))).collect())
        .unwrap_or_default()
}

/// Every TCP port this process is listening on (IPv4 and IPv6 both give the same port once)
pub fn listening(pid: i32, nfiles: usize) -> Vec<Listener> {
    let mut out: Vec<Listener> = vec![];
    let mut any_ports: Vec<u16> = vec![];
    for (fd, kind) in fds(pid, nfiles.max(64)) {
        if !matches!(kind, ProcFDType::Socket) { continue; }
        let Ok(s) = pidfdinfo::<SocketFDInfo>(pid, fd) else { continue };
        if s.psi.soi_kind != SocketInfoKind::Tcp as i32 { continue; }
        let tcp = unsafe { s.psi.soi_proto.pri_tcp };
        if !matches!(TcpSIState::from(tcp.tcpsi_state), TcpSIState::Listen) { continue; }
        // the port is stored in network byte order in the low 16 bits
        let ini = tcp.tcpsi_ini;
        let port = u16::from_be(ini.insi_lport as u16);
        let b = unsafe { bound(ini.insi_vflag, &ini.insi_laddr) };
        let (local, any) = (b == Bound::Loopback, b == Bound::Any);
        let only = match b { Bound::One(ip) => Some(ip), _ => None };
        // IPv4 and IPv6 sockets on one port: reachable if either is, everywhere if either listens on all
        match out.iter_mut().find(|l| l.port == port) {
            Some(l) => { l.local &= local; if any { l.only = None; any_ports.push(port); } else if l.only.is_none() && !any_ports.contains(&port) { l.only = only; } }
            None => { if any { any_ports.push(port); } out.push(Listener { port, local, only }) }
        }
    }
    out
}

#[derive(PartialEq)]
enum Bound { Loopback, Any, One(std::net::IpAddr) }

/// What address a listening socket is bound to: loopback (127/8, ::1, ::ffff:127.x), all (0.0.0.0, ::), or one
unsafe fn bound(vflag: u8, a: &libproc::libproc::net_info::InSIAddr) -> Bound {
    const INI_IPV4: u8 = 1;
    if vflag & INI_IPV4 != 0 {
        let ip = std::net::Ipv4Addr::from(u32::from_be(unsafe { a.ina_46.i46a_addr4.s_addr }));
        return if ip.is_loopback() { Bound::Loopback } else if ip.is_unspecified() { Bound::Any } else { Bound::One(ip.into()) };
    }
    let ip = std::net::Ipv6Addr::from(unsafe { a.ina_6.s6_addr });
    match ip.to_ipv4_mapped() {
        Some(v4) if v4.is_loopback() => Bound::Loopback,
        Some(v4) => Bound::One(v4.into()),
        None if ip.is_loopback() => Bound::Loopback,
        None if ip.is_unspecified() => Bound::Any,
        None => Bound::One(ip.into()),
    }
}


#[repr(C)]
struct VnodeFdInfoWithPath {
    pfi: libproc::libproc::net_info::ProcFileInfo,
    pvip: libc::vnode_info_path,
}
impl Default for VnodeFdInfoWithPath {
    fn default() -> Self { unsafe { std::mem::zeroed() } }
}
impl PIDFDInfo for VnodeFdInfoWithPath {
    fn flavor() -> PIDFDInfoFlavor { PIDFDInfoFlavor::VNodePathInfo }
}

/// What a file descriptor points at, in lsof's words: REG (a file), CHR (a terminal), PIPE
#[derive(Debug, Clone, PartialEq)]
pub struct Fd {
    pub fd: i32,
    pub kind: &'static str,
    pub path: Option<String>,
}

const VREG: i32 = 1;
const VCHR: i32 = 4;

/// The given descriptors of a process (stdout and stderr for logs)
pub fn describe(pid: i32, which: &[i32]) -> Vec<Fd> {
    let mut out = vec![];
    for (fd, kind) in fds(pid, 4096) {
        if !which.contains(&fd) { continue; }
        match kind {
            ProcFDType::Pipe => out.push(Fd { fd, kind: "PIPE", path: None }),
            ProcFDType::VNode => {
                let Ok(v) = pidfdinfo::<VnodeFdInfoWithPath>(pid, fd) else { continue };
                let flat: &[libc::c_char] = unsafe {
                    std::slice::from_raw_parts(v.pvip.vip_path.as_ptr() as *const libc::c_char, libc::MAXPATHLEN as usize)
                };
                let path = unsafe { CStr::from_ptr(flat.as_ptr()) }.to_string_lossy().into_owned();
                let kind = match v.pvip.vip_vi.vi_type { VREG => "REG", VCHR => "CHR", _ => "VNODE" };
                out.push(Fd { fd, kind, path: (!path.is_empty()).then_some(path) });
            }
            _ => out.push(Fd { fd, kind: "OTHER", path: None }),
        }
    }
    out
}

/// Paths of the regular files a process has open
pub fn files(pid: i32) -> Vec<String> {
    let open: Vec<i32> = fds(pid, 4096).into_iter().filter(|f| matches!(f.1, ProcFDType::VNode)).map(|f| f.0).collect();
    describe(pid, &open).into_iter().filter(|f| f.kind == "REG").filter_map(|f| f.path).collect()
}

#[cfg(test)]
mod tests {
    /// tests that read this process's own sockets, one at a time: one holds 300 files open
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    use super::*;
    use std::process::Command;

    #[test]
    fn sees_our_own_listener_like_lsof() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let l4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let l6 = std::net::TcpListener::bind("[::1]:0").unwrap();
        let (p4, p6) = (l4.local_addr().unwrap().port(), l6.local_addr().unwrap().port());
        let me = std::process::id() as i32;
        let n = crate::procs::snapshot()[&me].nfiles as usize;
        let ports = || { let mut v: Vec<u16> = listening(me, n).into_iter().map(|l| l.port).collect(); v.sort(); v.dedup(); v };
        let lsof = || {
            let out = Command::new("lsof").args(["-a", "-p", &me.to_string(), "-iTCP", "-sTCP:LISTEN", "-P", "-n", "-Fn"]).output().unwrap();
            let mut v: Vec<u16> = String::from_utf8_lossy(&out.stdout).lines()
                .filter_map(|l| l.strip_prefix('n')?.rsplit(':').next()?.parse().ok()).collect();
            v.sort(); v.dedup(); v
        };
        // other tests open listeners in this process too: lsof must agree with a reading that held still around it
        let mut last = (vec![], vec![], vec![]);
        let ours = (0..50).find_map(|i| {
            if i > 0 { std::thread::sleep(std::time::Duration::from_millis(50)); }
            last = (ports(), lsof(), ports());
            (last.0 == last.2 && last.0 == last.1).then(|| last.0.clone())
        });
        let Some(ours) = ours else { panic!("lsof never agreed with a stable reading in 50 tries, last before/lsof/after: {last:?}") };
        assert!(ours.contains(&p4) && ours.contains(&p6), "{ours:?} missing {p4} or {p6}");
    }

    #[test]
    fn a_listener_past_the_first_256_files_is_found() {
        // Java and IDEs keep hundreds of files open: a socket opened after them sits on a high fd
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // the 256 cap counts open files: past it only with 300 open, the socket after them all
        // (moved above 300 itself: other test threads free low fds it could land on)
        let _held: Vec<std::fs::File> = (0..300).map(|_| std::fs::File::open("/dev/null").unwrap()).collect();
        use std::os::fd::{FromRawFd, IntoRawFd};
        let low = std::net::TcpListener::bind("127.0.0.1:0").unwrap().into_raw_fd();
        let high = unsafe { libc::fcntl(low, libc::F_DUPFD_CLOEXEC, 300) }; // CLOEXEC: no child of another test inherits it
        assert!(high >= 300);
        unsafe { libc::close(low) };
        let l = unsafe { std::net::TcpListener::from_raw_fd(high) };
        let port = l.local_addr().unwrap().port();
        let me = std::process::id() as i32;
        let n = crate::procs::snapshot()[&me].nfiles as usize;
        assert!(n > 256);
        assert!(listening(me, n).iter().any(|x| x.port == port));
        assert!(!listening(me, 256).iter().any(|x| x.port == port), "a fixed cap of 256 misses it");
    }

    #[test]
    fn tells_loopback_only_from_reachable() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let lo = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let any = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let me = std::process::id() as i32;
        let l = listening(me, 256);
        let find = |p: u16| l.iter().find(|x| x.port == p).copied().unwrap();
        assert!(find(lo.local_addr().unwrap().port()).local);
        assert!(!find(any.local_addr().unwrap().port()).local);
        assert_eq!(find(any.local_addr().unwrap().port()).only, None);
    }

    #[test]
    fn closed_listener_is_gone() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let me = std::process::id() as i32;
        assert!(!listening(me, 64).iter().any(|x| x.port == port));
    }

    #[test]
    fn stdout_to_a_file_and_a_pipe() {
        let dir = std::env::temp_dir().join(format!("hunt-fds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("out.log");
        let f = std::fs::File::create(&log).unwrap();
        let mut child = Command::new("/bin/sleep").arg("5").stdout(f).stderr(std::process::Stdio::piped()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let fds = describe(child.id() as i32, &[1, 2]);
        child.kill().unwrap();
        child.wait().unwrap();
        let out = fds.iter().find(|f| f.fd == 1).unwrap();
        assert_eq!(out.kind, "REG");
        assert_eq!(std::fs::canonicalize(out.path.as_ref().unwrap()).unwrap(), std::fs::canonicalize(&log).unwrap());
        assert_eq!(fds.iter().find(|f| f.fd == 2).unwrap().kind, "PIPE");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_listener_on_this_mac_matches_lsof() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        // other processes on the Mac (other test runs, dev servers) open and close listeners: retry a busy sample
        let mut last = String::new();
        for _ in 0..10 {
            // the whole table, as the port scan reads it, against lsof's own listing
            let snap = crate::procs::snapshot();
            // each process's own fd count, as the port scan passes it: a fixed cap missed Java's listeners
            let mut ours: Vec<(i32, u16)> = snap.values().flat_map(|p| listening(p.pid, p.nfiles as usize).into_iter().map(move |l| (p.pid, l.port))).collect();
            let out = Command::new("lsof").args(["-iTCP", "-sTCP:LISTEN", "-P", "-n", "-F", "pn"]).output().unwrap();
            let mut theirs = vec![];
            let mut pid = 0;
            for l in String::from_utf8_lossy(&out.stdout).lines() {
                if let Some(p) = l.strip_prefix('p') { pid = p.parse().unwrap(); }
                if let Some(n) = l.strip_prefix('n') { theirs.push((pid, n.rsplit(':').next().unwrap().parse::<u16>().unwrap())); }
            }
            // not this process: other tests open and close listeners in it while this runs (its own test covers it)
            let me = std::process::id() as i32;
            ours.retain(|x| x.0 != me); theirs.retain(|x| x.0 != me);
            ours.sort(); ours.dedup(); theirs.sort(); theirs.dedup();
            // a listener may open or close between the two reads
            let diff: Vec<_> = theirs.iter().filter(|x| !ours.contains(x)).chain(ours.iter().filter(|x| !theirs.contains(x))).collect();
            if diff.len() <= 2 { return; }
            last = format!("differs from lsof: {diff:?}\nours {ours:?}\nlsof {theirs:?}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("no sample within 2 listeners of lsof in 10 tries, last {last}");
    }
}
