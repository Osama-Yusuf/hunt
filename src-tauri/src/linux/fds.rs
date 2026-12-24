//! Open files and sockets on Linux. /proc/net/tcp lists every listening socket by its inode, and
//! /proc/<pid>/fd says who holds that inode. Only our own processes' descriptors are readable.
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use crate::other::listener::{Fd, Listener};

type Sockets = HashMap<u64, (u16, IpAddr)>;

/// "0100007F" or 32 hex digits: the address as 32-bit words in the machine's own byte order
fn address(hex: &str) -> Option<IpAddr> {
    let mut b = vec![];
    for i in (0..hex.len()).step_by(8) { b.extend(u32::from_str_radix(hex.get(i..i + 8)?, 16).ok()?.to_ne_bytes()); }
    if let Ok(v4) = <[u8; 4]>::try_from(b.as_slice()) { return Some(Ipv4Addr::from(v4).into()); }
    Some(Ipv6Addr::from(<[u8; 16]>::try_from(b.as_slice()).ok()?).into())
}

/// The listening rows (state 0A) of /proc/net/tcp or tcp6
fn parse(table: &str) -> Sockets {
    table.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if *f.get(3)? != "0A" { return None; }
        let (ip, port) = f[1].split_once(':')?;
        Some((f.get(9)?.parse().ok()?, (u16::from_str_radix(port, 16).ok()?, address(ip)?)))
    }).collect()
}

/// Every TCP port this process is listening on. A scan asks for each process in turn, so the
/// socket table is read once for all of them.
pub fn listening(pid: i32, _nfiles: usize) -> Vec<Listener> {
    static LAST: Mutex<Option<(Instant, Sockets)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.as_ref().is_none_or(|l| l.0.elapsed() > Duration::from_millis(300)) {
        let read = |f: &str| parse(&std::fs::read_to_string(f).unwrap_or_default());
        let mut all = read("/proc/net/tcp");
        all.extend(read("/proc/net/tcp6"));
        *last = Some((Instant::now(), all));
    }
    let sockets = &last.as_ref().unwrap().1;
    if sockets.is_empty() { return vec![]; }
    let links = std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten().filter_map(|e| std::fs::read_link(e.path()).ok());
    crate::other::listener::merge(links.filter_map(|l| sockets.get(&l.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()?).copied()))
}

/// The given descriptors of a process (stdout and stderr for logs)
pub fn describe(pid: i32, which: &[i32]) -> Vec<Fd> {
    which.iter().filter_map(|&fd| {
        let link = format!("/proc/{pid}/fd/{fd}");
        let path = std::fs::read_link(&link).ok()?.to_string_lossy().into_owned();
        use std::os::unix::fs::FileTypeExt;
        let kind = std::fs::metadata(&link).ok().map(|m| m.file_type());
        let kind = match kind {
            Some(t) if t.is_file() => "REG",
            Some(t) if t.is_char_device() => "CHR",
            Some(t) if t.is_fifo() || t.is_socket() => "PIPE", // a service's output goes to the journal through a socket
            _ => "OTHER",
        };
        Some(Fd { fd, kind, path: path.starts_with('/').then_some(path) })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn addresses_and_states() {
        let t = "  sl  local_address rem_address   st\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1\n   1: 0100007F:1F91 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 556 1\n";
        if cfg!(target_endian = "little") { assert_eq!(parse(t), HashMap::from([(555, (8080, "127.0.0.1".parse().unwrap()))])); }
        assert_eq!(address("00000000000000000000000000000000"), Some("::".parse().unwrap()));
    }

    #[test]
    fn our_own_listeners_match_ss() {
        let socks: Vec<TcpListener> = ["127.0.0.1:0", "0.0.0.0:0", "[::1]:0"].iter().filter_map(|a| TcpListener::bind(a).ok()).collect();
        std::thread::sleep(Duration::from_millis(350)); // past a table another test read
        let pid = std::process::id() as i32;
        let ours = listening(pid, 1);
        let ss = String::from_utf8(std::process::Command::new("ss").args(["-Hltnp"]).output().unwrap().stdout).unwrap();
        for s in &socks {
            let a = s.local_addr().unwrap();
            let l = ours.iter().find(|l| l.port == a.port()).unwrap();
            assert_eq!((l.local, l.only), (a.ip().is_loopback(), None));
            assert!(ss.lines().any(|x| x.contains(&format!(":{} ", a.port())) && x.contains(&format!("pid={pid},"))), "{ss}");
        }
        println!("listeners: Hunt found {} of {} that ss lists", socks.len(), socks.len());
    }

    #[test]
    fn says_where_output_goes() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().canonicalize().unwrap().join("out.log");
        let mut child = std::process::Command::new("sleep").arg("30").stdout(std::fs::File::create(&log).unwrap()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        let fds = describe(child.id() as i32, &[1, 2]);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(fds, [Fd { fd: 1, kind: "REG", path: Some(log.to_string_lossy().into_owned()) }, Fd { fd: 2, kind: "PIPE", path: None }]);
    }
}
