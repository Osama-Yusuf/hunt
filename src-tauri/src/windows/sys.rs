//! The whole computer on Windows: CPU load, memory in use, the system drive, and a network
//! adapter's byte counters. System calls only; nothing is spawned.
use std::mem::{size_of, zeroed};
use std::net::Ipv4Addr;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTimePrecise;
use windows_sys::Win32::System::Threading::{GetActiveProcessorCount, GetSystemTimes};

pub(crate) fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

/// A clock that stops while the computer sleeps, as the CPU counters do. Windows' std clock runs on,
/// so the first rate after waking would be averaged over the whole sleep. In 100 ns steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instant(u64);
impl Instant {
    pub fn now() -> Instant { let mut t = 0; unsafe { QueryUnbiasedInterruptTimePrecise(&mut t) }; Instant(t) }
    pub fn duration_since(&self, earlier: Instant) -> Duration { Duration::from_nanos(self.0.saturating_sub(earlier.0) * 100) }
    pub fn elapsed(&self) -> Duration { Instant::now().duration_since(*self) }
}
impl std::ops::Add<Duration> for Instant {
    type Output = Instant;
    fn add(self, d: Duration) -> Instant { Instant(self.0 + (d.as_nanos() / 100) as u64) }
}

/// Busy and total CPU time over all cores since boot, in 100 ns steps
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuTicks { pub busy: u64, pub all: u64 }

pub fn cpu_ticks() -> Option<CpuTicks> {
    let mut t = [FILETIME::default(); 3];
    let [idle, kernel, user] = &mut t;
    if unsafe { GetSystemTimes(idle, kernel, user) } == 0 { return None; }
    let [idle, kernel, user] = t.map(|f| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64);
    Some(CpuTicks { busy: kernel + user - idle, all: kernel + user }) // kernel time includes idle time
}

/// Busy share of all cores between two readings, in percent (one decimal)
pub fn cpu_percent(prev: CpuTicks, cur: CpuTicks) -> Option<f64> {
    (cur.all > prev.all).then(|| (cur.busy.saturating_sub(prev.busy) as f64 / (cur.all - prev.all) as f64 * 1000.0).round() / 10.0)
}

fn memory() -> Option<MEMORYSTATUSEX> {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m)
}

pub fn total_memory() -> u64 { memory().map_or(0, |m| m.ullTotalPhys) }

pub fn cores() -> u64 { unsafe { GetActiveProcessorCount(0xffff) }.max(1) as u64 } // every processor group

/// Task Manager's "In use" in MB: total less what's available. Cached files aren't in it.
pub fn memory_used_mb() -> Option<f64> { memory().map(|m| (m.ullTotalPhys - m.ullAvailPhys) as f64 / 1048576.0) }

/// A drive's size and what you can still write to it, in MB. "/" is the drive Windows is on.
pub fn disk(path: &str) -> Option<(f64, f64)> {
    let root = if path == "/" { std::env::var("SystemDrive").ok()? + "\\" } else { path.to_string() };
    let (mut free, mut total) = (0u64, 0u64);
    (unsafe { GetDiskFreeSpaceExW(wide(&root).as_ptr(), &mut free, &mut total, null_mut()) } != 0).then_some((total as f64 / 1048576.0, free as f64 / 1048576.0))
}

fn row(set: impl FnOnce(&mut MIB_IF_ROW2) -> Option<()>) -> Option<MIB_IF_ROW2> {
    let mut r: MIB_IF_ROW2 = unsafe { zeroed() };
    set(&mut r)?;
    (unsafe { GetIfEntry2(&mut r) } == 0).then_some(r)
}

/// Bytes in and out of one adapter, by the name Windows shows for it ("Ethernet")
pub fn iface_bytes(name: &str) -> Option<(u64, u64)> {
    let r = row(|r| (unsafe { ConvertInterfaceAliasToLuid(wide(name).as_ptr(), &mut r.InterfaceLuid) } == 0).then_some(()))?;
    Some((r.InOctets, r.OutOctets))
}

/// The adapter that reaches the internet
pub fn default_iface() -> Option<String> {
    let mut index = 0;
    if unsafe { GetBestInterface(u32::from_ne_bytes([1, 1, 1, 1]), &mut index) } != 0 { return None; }
    let alias = row(|r| { r.InterfaceIndex = index; Some(()) })?.Alias;
    Some(String::from_utf16_lossy(&alias[..alias.iter().position(|&c| c == 0).unwrap_or(alias.len())]))
}

/// `lan`: Ethernet or Wi-Fi with a router behind it, so not a VPN or a virtual switch
struct Adapter { name: String, ip: Ipv4Addr, lan: bool }

fn adapters() -> Vec<Adapter> {
    const ETHERNET: u32 = 6;
    const LOOPBACK: u32 = 24;
    const WIFI: u32 = 71;
    let mut buf: Vec<u64> = vec![0; 4096];
    for _ in 0..5 {
        let mut size = (buf.len() * 8) as u32;
        let r = unsafe { GetAdaptersAddresses(AF_INET as u32, GAA_FLAG_INCLUDE_GATEWAYS, null(), buf.as_mut_ptr().cast(), &mut size) };
        if r == 0 { break; }
        if r != windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW { return vec![]; }
        buf.resize(size as usize / 8 + 512, 0);
    }
    let mut out = vec![];
    let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !cur.is_null() {
        let a = unsafe { &*cur };
        cur = a.Next;
        if a.OperStatus != IfOperStatusUp || a.IfType == LOOPBACK || a.FriendlyName.is_null() { continue; }
        let name = unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(a.FriendlyName, (0..).take_while(|&i| *a.FriendlyName.add(i) != 0).count())) };
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() {
            let s = unsafe { (*u).Address.lpSockaddr };
            u = unsafe { (*u).Next };
            if s.is_null() || unsafe { (*s).sa_family } != AF_INET { continue; }
            let ip = Ipv4Addr::from(unsafe { (*s.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr }.to_ne_bytes());
            out.push(Adapter { name: name.clone(), ip, lan: matches!(a.IfType, ETHERNET | WIFI) && !a.FirstGatewayAddress.is_null() });
        }
    }
    out
}

/// IPv4 addresses of the adapters that are up, not loopback: (adapter, address)
pub fn ipv4_addrs() -> Vec<(String, String)> { adapters().into_iter().map(|a| (a.name, a.ip.to_string())).collect() }

/// This computer's private address on Wi-Fi or Ethernet, the default route's first
pub fn lan_ip() -> Option<String> {
    let first = default_iface();
    let mut found: Vec<Adapter> = adapters().into_iter().filter(|a| a.lan && a.ip.is_private()).collect();
    found.sort_by_key(|a| (Some(&a.name) != first.as_ref(), a.name.clone()));
    found.first().map(|a| a.ip.to_string())
}

pub fn user_name(uid: u32) -> String {
    if uid == crate::procs::ME { std::env::var("USERNAME").unwrap_or_default() } else { "SYSTEM".into() }
}

/// CI's account reads every folder, whatever its permissions say; for a test, it's anyone from here on
#[cfg(test)]
pub fn no_backup_right() {
    use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let (mut token, mut off) = (std::ptr::null_mut(), TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() });
    unsafe {
        assert_ne!(OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token), 0);
        assert_ne!(LookupPrivilegeValueW(std::ptr::null(), wide("SeBackupPrivilege").as_ptr(), &mut off.Privileges[0].Luid), 0);
        assert_ne!(AdjustTokenPrivileges(token, 0, &off, 0, std::ptr::null_mut(), std::ptr::null_mut()), 0);
        windows_sys::Win32::Foundation::CloseHandle(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procs::powershell;
    fn n(cmd: &str) -> f64 { let s = powershell(cmd); s.parse().unwrap_or_else(|_| panic!("{cmd}: {s}")) }

    #[test]
    fn the_awake_clock_keeps_time() {
        let (a, b) = (Instant::now(), std::time::Instant::now());
        std::thread::sleep(Duration::from_millis(500));
        let (ours, theirs) = (a.elapsed().as_secs_f64(), b.elapsed().as_secs_f64());
        println!("awake clock: Hunt {ours:.4} s, std {theirs:.4} s");
        assert!((ours - theirs).abs() < 0.01);
        assert_eq!((a + Duration::from_secs(2)).duration_since(a), Duration::from_secs(2));
    }

    #[test]
    fn memory_matches_windows_own_count() {
        use std::io::{BufRead, Write};
        let total = n("(Get-CimInstance Win32_OperatingSystem).TotalVisibleMemorySize");
        assert_eq!(total_memory() / 1024, total as u64);
        // Windows' count is taken between two of Hunt's, by a PowerShell that runs through all three and so is in each
        let mut ps = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "while ($null -ne [Console]::In.ReadLine()) { $o = Get-CimInstance Win32_OperatingSystem; ($o.TotalVisibleMemorySize - $o.FreePhysicalMemory) * 1024 }"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let (mut ask, mut said) = (ps.stdin.take().unwrap(), std::io::BufReader::new(ps.stdout.take().unwrap()));
        let mut theirs = || { let mut s = String::new(); writeln!(ask).unwrap(); said.read_line(&mut s).unwrap(); s.trim().parse::<f64>().unwrap() / 1048576.0 };
        theirs(); // the first one loads what it needs
        let (before, theirs, after) = (memory_used_mb().unwrap(), theirs(), memory_used_mb().unwrap());
        println!("memory in use: Hunt {before:.0} and {after:.0} MB, Win32_OperatingSystem {theirs:.0} MB between");
        let slack = 150.0f64.max(theirs * 0.05);
        assert!(theirs > before.min(after) - slack && theirs < before.max(after) + slack);
        drop(ask);
        ps.wait().unwrap();
    }

    #[test]
    fn disk_cores_and_network_match_the_tools() {
        let (total, free) = disk("/").unwrap();
        let (dt, df) = (n("(Get-CimInstance Win32_LogicalDisk -Filter \"DeviceID='$env:SystemDrive'\").Size") / 1048576.0, n("(Get-CimInstance Win32_LogicalDisk -Filter \"DeviceID='$env:SystemDrive'\").FreeSpace") / 1048576.0);
        println!("disk: Hunt {total:.0} MB with {free:.0} free, Win32_LogicalDisk {dt:.0} with {df:.0}");
        assert!((total - dt).abs() < 1.0 && (free - df).abs() < 500.0);
        assert_eq!(cores() as f64, n("(Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors"));
        let i = default_iface().unwrap();
        assert_eq!(i, powershell("(Get-NetRoute -DestinationPrefix 0.0.0.0/0 | Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1).InterfaceAlias"));
        let before = iface_bytes(&i).unwrap().0;
        let theirs = n(&format!("(Get-NetAdapterStatistics -Name '{i}').ReceivedBytes")) as u64;
        let after = iface_bytes(&i).unwrap().0;
        println!("network {i}: Hunt {before} before and {after} after, Get-NetAdapterStatistics {theirs}");
        assert!(before <= theirs && theirs <= after);
        assert!(ipv4_addrs().iter().any(|(name, _)| *name == i));
    }

    #[test]
    fn cpu_load_matches_the_performance_counter() {
        // both readings of the counter fall inside ours; starting PowerShell is why it's a loose match
        let a = cpu_ticks().unwrap();
        let theirs = n("$q = { Get-CimInstance Win32_PerfRawData_PerfOS_Processor -Filter \"Name='_Total'\" }; $a = & $q; Start-Sleep 4; $b = & $q; 100 * (1 - ($b.PercentProcessorTime - $a.PercentProcessorTime) / ($b.Timestamp_Sys100NS - $a.Timestamp_Sys100NS))");
        let ours = cpu_percent(a, cpu_ticks().unwrap()).unwrap();
        println!("CPU load over about 5 s: Hunt {ours}%, the performance counter {theirs:.1}%");
        assert!((ours - theirs).abs() <= 15.0, "{ours} and {theirs}");
    }
}
