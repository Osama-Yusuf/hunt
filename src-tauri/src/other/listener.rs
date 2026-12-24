//! Listening sockets and open files in the shapes the shared code reads (fds.rs on a Mac).
use std::net::IpAddr;

/// A TCP socket a process listens on
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Listener {
    pub port: u16,
    /// only on loopback (127.x, ::1): nothing else on the network can reach it
    pub local: bool,
    /// bound to one address, not all of them: reachable there only
    pub only: Option<IpAddr>,
}

/// What a file descriptor points at, in lsof's words: REG (a file), CHR (a terminal), PIPE
#[derive(Debug, Clone, PartialEq)]
pub struct Fd {
    pub fd: i32,
    pub kind: &'static str,
    pub path: Option<String>,
}

/// One entry a port: reachable if any of its sockets is, everywhere if any listens on all addresses
pub fn merge(sockets: impl IntoIterator<Item = (u16, IpAddr)>) -> Vec<Listener> {
    let mut out: Vec<Listener> = vec![];
    let mut any: Vec<u16> = vec![];
    for (port, ip) in sockets {
        let ip = match ip { IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, Into::into), v4 => v4 };
        let (local, all) = (ip.is_loopback(), ip.is_unspecified());
        if all { any.push(port); }
        let only = (!local && !all).then_some(ip);
        match out.iter_mut().find(|l| l.port == port) {
            Some(l) => { l.local &= local; l.only = if any.contains(&port) { None } else { l.only.or(only) }; }
            None => out.push(Listener { port, local, only }),
        }
    }
    out
}

#[cfg(test)]
#[test]
fn sockets_on_one_port_are_one_listener() {
    let l = |v: &[&str]| merge(v.iter().map(|a| (80, a.parse().unwrap())));
    let one = |local, only: Option<&str>| vec![Listener { port: 80, local, only: only.map(|o| o.parse().unwrap()) }];
    assert_eq!(l(&["127.0.0.1", "::1"]), one(true, None));
    assert_eq!(l(&["::ffff:127.0.0.1"]), one(true, None));
    assert_eq!(l(&["127.0.0.1", "0.0.0.0"]), one(false, None));
    assert_eq!(l(&["192.168.1.5"]), one(false, Some("192.168.1.5")));
    assert_eq!(l(&["::", "192.168.1.5"]), one(false, None));
    assert_eq!(l(&["192.168.1.5", "::"]), one(false, None));
}
