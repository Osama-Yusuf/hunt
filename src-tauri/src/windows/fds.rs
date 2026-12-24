//! Listening sockets on Windows, from the table `netstat -ano` reads.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

pub use crate::other::listener::{Fd, Listener};

type Sockets = Vec<(i32, u16, IpAddr)>;

/// The rows of one family's table: a count, then that many of T
fn rows<T: Copy>(family: u16) -> Vec<T> {
    let mut buf: Vec<u32> = vec![0; 4096];
    for _ in 0..5 {
        let mut size = (buf.len() * 4) as u32;
        let r = unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, family as u32, TCP_TABLE_OWNER_PID_LISTENER, 0) };
        if r == 0 { return (0..buf[0] as usize).map(|i| unsafe { buf.as_ptr().add(1).cast::<T>().add(i).read_unaligned() }).collect(); }
        buf.resize(size as usize / 4 + 1024, 0); // it grew since we asked
    }
    vec![]
}

/// Ports come in network order in the low 16 bits
fn port(p: u32) -> u16 { u16::from_be(p as u16) }

fn sockets() -> Sockets {
    let v4 = rows::<MIB_TCPROW_OWNER_PID>(AF_INET).into_iter().map(|r| (r.dwOwningPid as i32, port(r.dwLocalPort), Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).into()));
    let v6 = rows::<MIB_TCP6ROW_OWNER_PID>(AF_INET6).into_iter().map(|r| (r.dwOwningPid as i32, port(r.dwLocalPort), Ipv6Addr::from(r.ucLocalAddr).into()));
    v4.chain(v6).collect()
}

/// Every TCP port this process is listening on. A scan asks for each process in turn, so the
/// table is read once for all of them.
pub fn listening(pid: i32, _nfiles: usize) -> Vec<Listener> {
    static LAST: Mutex<Option<(Instant, Sockets)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.as_ref().is_none_or(|l| l.0.elapsed() > Duration::from_millis(300)) { *last = Some((Instant::now(), sockets())); }
    crate::other::listener::merge(last.as_ref().unwrap().1.iter().filter(|s| s.0 == pid).map(|s| (s.1, s.2)))
}

/// Where a process writes can't be read from outside on Windows: page.rs hides the logs button
pub fn describe(_: i32, _: &[i32]) -> Vec<Fd> { vec![] }

#[cfg(test)]
#[test]
fn our_own_listeners_match_get_net_tcp_connection() {
    use std::net::TcpListener;
    let socks: Vec<TcpListener> = ["127.0.0.1:0", "0.0.0.0:0", "[::1]:0"].iter().filter_map(|a| TcpListener::bind(a).ok()).collect();
    std::thread::sleep(Duration::from_millis(350)); // past a table another test read
    let pid = std::process::id() as i32;
    let ours = listening(pid, 1);
    let theirs = crate::procs::powershell(&format!("Get-NetTCPConnection -State Listen -OwningProcess {pid} | ForEach-Object LocalPort"));
    for s in &socks {
        let a = s.local_addr().unwrap();
        let l = ours.iter().find(|l| l.port == a.port()).unwrap();
        assert_eq!((l.local, l.only), (a.ip().is_loopback(), None));
        assert!(theirs.lines().any(|p| p.trim() == a.port().to_string()), "{theirs}");
    }
    println!("listeners: Hunt found {} of {} that Get-NetTCPConnection lists", socks.len(), socks.len());
}
