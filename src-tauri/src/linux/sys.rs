//! The whole computer on Linux: CPU load, memory in use, the system disk, and a network
//! interface's byte counters. Everything is read from /proc and statvfs; nothing is spawned.
use std::ffi::{CStr, CString};

/// Busy and total CPU ticks over all cores since boot
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuTicks { pub busy: u64, pub all: u64 }

fn parse_ticks(stat: &str) -> Option<CpuTicks> {
    // user nice system idle iowait irq softirq steal; guest time is already in user
    let f: Vec<u64> = stat.lines().next()?.strip_prefix("cpu ")?.split_whitespace().take(8).filter_map(|n| n.parse().ok()).collect();
    let all = f.iter().sum::<u64>();
    Some(CpuTicks { busy: all - f.get(3)? - f.get(4)?, all })
}

pub fn cpu_ticks() -> Option<CpuTicks> { parse_ticks(&std::fs::read_to_string("/proc/stat").ok()?) }

/// Busy share of all cores between two readings, in percent (one decimal)
pub fn cpu_percent(prev: CpuTicks, cur: CpuTicks) -> Option<f64> {
    // iowait and steal may run backwards, and a core that goes offline takes its ticks along
    (cur.all > prev.all && cur.busy >= prev.busy).then(|| ((cur.busy - prev.busy) as f64 / (cur.all - prev.all) as f64 * 1000.0).min(1000.0).round() / 10.0)
}

/// A /proc/meminfo field in bytes
fn meminfo(key: &str) -> Option<u64> {
    std::fs::read_to_string("/proc/meminfo").ok()?.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.trim().strip_suffix(" kB")?.parse::<u64>().ok()).map(|kb| kb * 1024)
}

pub fn total_memory() -> u64 { meminfo("MemTotal").unwrap_or(0) }

pub fn cores() -> u64 { (unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }).max(1) as u64 }

/// Memory in use in MB: total less what's available, as `free` counts it. Cached files aren't in it.
pub fn memory_used_mb() -> Option<f64> { Some((meminfo("MemTotal")? - meminfo("MemAvailable")?) as f64 / 1048576.0) }

/// A disk's size and what you can still write to it, in MB
pub fn disk(path: &str) -> Option<(f64, f64)> {
    let c = CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 { return None; }
    let b = s.f_frsize as f64 / 1048576.0;
    Some((s.f_blocks as f64 * b, s.f_bavail as f64 * b))
}

/// Bytes in and out of one interface since boot
pub fn iface_bytes(name: &str) -> Option<(u64, u64)> {
    let dev = std::fs::read_to_string("/proc/net/dev").ok()?;
    let f: Vec<u64> = dev.lines().find_map(|l| l.trim_start().strip_prefix(name)?.strip_prefix(':'))?.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    Some((*f.first()?, *f.get(8)?))
}

/// The interface of the default route with the lowest metric
fn parse_route(table: &str) -> Option<String> {
    table.lines().skip(1).filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (*f.get(1)? == "00000000" && *f.get(7)? == "00000000").then(|| Some((f[6].parse::<u32>().ok()?, f[0].to_string())))?
    }).min().map(|r| r.1)
}

pub fn default_iface() -> Option<String> { parse_route(&std::fs::read_to_string("/proc/net/route").ok()?) }

/// This computer's private address on Wi-Fi or Ethernet, the default route's first. Only real
/// network cards have a device behind them; bridges, VPNs and containers don't.
pub fn lan_ip() -> Option<String> {
    let first = default_iface();
    let mut found: Vec<_> = ipv4_addrs().into_iter()
        .filter(|(n, ip)| std::path::Path::new("/sys/class/net").join(n).join("device").exists() && ip.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_private())).collect();
    found.sort_by_key(|(n, _)| (Some(n) != first.as_ref(), n.clone()));
    found.into_iter().next().map(|(_, ip)| ip)
}

/// IPv4 addresses of the interfaces that are up, not loopback: (interface, address)
pub fn ipv4_addrs() -> Vec<(String, String)> {
    let mut out = vec![];
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 { return out; }
    let mut cur = head;
    while !cur.is_null() {
        let a = unsafe { &*cur };
        cur = a.ifa_next;
        if a.ifa_addr.is_null() || a.ifa_flags & libc::IFF_LOOPBACK as u32 != 0 || a.ifa_flags & libc::IFF_UP as u32 == 0 { continue; }
        if unsafe { (*a.ifa_addr).sa_family } as i32 != libc::AF_INET { continue; }
        let sin = unsafe { &*(a.ifa_addr as *const libc::sockaddr_in) };
        let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
        out.push((unsafe { CStr::from_ptr(a.ifa_name) }.to_string_lossy().into_owned(), ip.to_string()));
    }
    unsafe { libc::freeifaddrs(head) };
    out
}

pub fn user_name(uid: u32) -> String {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    let r = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() { return uid.to_string(); }
    unsafe { CStr::from_ptr(pw.pw_name) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sh(cmd: &str) -> String { String::from_utf8(std::process::Command::new("sh").args(["-c", cmd]).env("LC_ALL", "C").output().unwrap().stdout).unwrap() }
    fn n(cmd: &str) -> f64 { let s = sh(cmd); s.trim().parse().unwrap_or_else(|_| panic!("{cmd}: {s}")) }

    #[test]
    fn idle_and_iowait_are_not_busy_and_guest_time_counts_once() {
        let t = parse_ticks("cpu  10 1 5 100 20 2 3 4 7 7\ncpu0 1 1 1\n").unwrap();
        assert_eq!((t.busy, t.all), (25, 145));
    }

    #[test]
    fn counters_that_run_backwards_never_pass_100_percent() {
        let t = |s: &str| parse_ticks(s).unwrap();
        let load = |a: &str, b: &str| cpu_percent(t(a), t(b));
        assert_eq!(load("cpu 100 0 0 500 50 0 0 0", "cpu 200 0 0 500 40 0 0 0"), Some(100.0), "iowait fell by 10");
        assert_eq!(load("cpu 100 0 0 500 50 0 0 9", "cpu 100 0 0 600 50 0 0 5"), None, "steal fell: not a reading");
        assert_eq!(load("cpu 100 0 0 500 50 0 0 0", "cpu 125 0 0 575 50 0 0 0"), Some(25.0));
    }

    #[test]
    fn the_default_route_with_the_lowest_metric_wins() {
        let t = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\nwlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\neth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\neth0\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\n";
        assert_eq!(parse_route(t).as_deref(), Some("eth0"));
        assert_eq!(parse_route("Iface\n"), None);
    }

    #[test]
    fn memory_matches_free() {
        let (ours, theirs) = (memory_used_mb().unwrap(), n("free -b | awk '/^Mem:/{print ($2-$7)/1048576}'"));
        let total = n("free -b | awk '/^Mem:/{print $2}'");
        println!("memory in use: Hunt {ours:.0} MB, free {theirs:.0} MB; total: Hunt {}, free {total}", total_memory());
        assert_eq!(total_memory() as f64, total);
        assert!((ours - theirs).abs() < 100.0f64.max(theirs * 0.05));
    }

    #[test]
    fn disk_cores_and_network_match_the_tools() {
        let (total, free) = disk("/").unwrap();
        let (dt, df) = (n("df -B1 --output=size / | tail -1") / 1048576.0, n("df -B1 --output=avail / | tail -1") / 1048576.0);
        println!("disk: Hunt {total:.0} MB with {free:.0} free, df {dt:.0} with {df:.0}");
        assert!((total - dt).abs() < 1.0 && (free - df).abs() < 300.0);
        assert_eq!(cores() as f64, n("getconf _NPROCESSORS_ONLN"));
        let i = default_iface().unwrap();
        assert_eq!(i, sh("ip -o route show default | awk '{for(k=1;k<NF;k++)if($k==\"dev\"){print $(k+1);exit}}'").trim());
        let before = n(&format!("cat /sys/class/net/{i}/statistics/rx_bytes")) as u64;
        let ours = iface_bytes(&i).unwrap().0;
        let after = n(&format!("cat /sys/class/net/{i}/statistics/rx_bytes")) as u64;
        println!("network {i}: Hunt {ours}, sysfs {before} before and {after} after");
        assert!(before <= ours && ours <= after);
        assert_eq!(user_name(unsafe { libc::getuid() }), sh("id -un").trim());
    }

    #[test]
    fn cpu_load_matches_vmstat() {
        let a = cpu_ticks().unwrap();
        let idle = n("vmstat 3 2 | tail -1 | awk '{print $15+$16}'");
        let ours = cpu_percent(a, cpu_ticks().unwrap()).unwrap();
        println!("CPU load over 3 s: Hunt {ours}%, vmstat {:.0}%", 100.0 - idle);
        assert!((ours - (100.0 - idle)).abs() <= 6.0, "{ours} and {}", 100.0 - idle);
    }
}
