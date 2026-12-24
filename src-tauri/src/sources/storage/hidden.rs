//! Evidence for the difference between Data volume usage and the readable scan.
use super::volumes::{container_of, DATA};
use crate::util::run;
use std::path::Path;
use std::time::Duration;
use crate::walk::{Denied, Tree};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn display_path(raw: &str) -> &str {
    raw.strip_prefix(DATA).filter(|p| p.starts_with('/')).unwrap_or(raw)
}

/// Reuse only a matching directory with no contents read this time. A partially
/// read parent could overlap an estimate for one of its skipped children.
pub(super) fn estimate_folders(tree: &mut Tree, previous: &Tree) {
    if tree.show != previous.show { return; }
    let old: BTreeMap<_, _> = previous.denied.iter().flatten().filter(|d| d.estimate > 0)
        .map(|d| (d.path.as_str(), d.estimate)).collect();
    let Some(mut denied) = tree.denied.take() else { return };
    for d in &mut denied {
        let path = display_path(&d.path);
        let Some(i) = tree.find(path) else { continue };
        let node = &tree.nodes[i as usize];
        if node.size == 0 && node.kids.is_empty() {
            d.estimate = previous.find(path).map(|i| previous.nodes[i as usize].size).filter(|&n| n > 0)
                .or_else(|| old.get(d.path.as_str()).copied()).unwrap_or(0);
        }
    }
    tree.denied = Some(denied);
}

#[derive(Default)]
struct Folders {
    count: usize,
    measured: usize,
    estimate: u64,
    paths: Vec<(String, u64)>,
}

impl Folders {
    fn json(&self, remaining: &mut u64) -> Value {
        let bytes = self.estimate.min(*remaining);
        *remaining -= bytes;
        json!({ "count": self.count, "measured": self.measured, "measuredBytes": self.estimate, "bytes": bytes,
            "paths": self.paths.iter().map(|p| &p.0).collect::<Vec<_>>() })
    }
}

#[derive(Default)]
pub(super) struct Skipped {
    home: Folders,
    users: Folders,
    system: Folders,
}

impl Skipped {
    pub fn from_paths(paths: &[Denied], home: &Path) -> Self {
        let mut skipped = Self::default();
        for d in paths {
            let display = display_path(&d.path);
            let path = Path::new(display);
            let group = if path.starts_with(home) { &mut skipped.home }
                else if path.starts_with("/Users") && !path.starts_with("/Users/Shared") { &mut skipped.users }
                else { &mut skipped.system };
            group.count += 1;
            group.measured += usize::from(d.estimate > 0);
            group.estimate = group.estimate.saturating_add(d.estimate);
            // Largest estimate first, then the shallowest paths when sizes are unknown.
            group.paths.push((display.to_owned(), d.estimate));
            group.paths.sort_by(|(a, sa), (b, sb)| sb.cmp(sa)
                .then_with(|| a.matches('/').count().cmp(&b.matches('/').count())).then_with(|| a.cmp(b)));
            group.paths.truncate(5);
        }
        skipped
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Snapshots {
    pub count: Option<usize>,
    measured: usize,
    bytes: u64,
}

fn names(output: &str) -> BTreeSet<&str> {
    output.lines().map(str::trim).filter(|s| s.starts_with("com.apple.TimeMachine.")).collect()
}

fn private_bytes(value: &str) -> Option<u64> {
    let fields: Vec<_> = value.split([' ', '(', ')']).filter(|s| !s.is_empty()).collect();
    for pair in fields.windows(2) {
        if matches!(pair[1], "B" | "Bytes" | "bytes") {
            if let Ok(n) = pair[0].replace(',', "").parse() { return Some(n); }
        }
    }
    let [number, unit] = fields.as_slice() else { return None };
    let scale = match *unit { "KB" => 1e3, "MB" => 1e6, "GB" => 1e9, "TB" => 1e12, _ => return None };
    let bytes = number.parse::<f64>().ok()? * scale;
    (bytes.is_finite() && bytes >= 0.0).then(|| bytes.round() as u64)
}

// Only attribute sizes from the matching snapshot on the Data volume. Diskutil often
// supplies just Name, XID and Purgeable. Cumulative sizes would count shared blocks twice.
fn sizes(output: &str) -> BTreeMap<&str, u64> {
    let mut result = BTreeMap::new();
    let mut name = None;
    for line in output.lines() {
        let line = line.trim_start_matches([' ', '|', '\t']);
        if line.starts_with("+--") { name = None; }
        let Some((key, value)) = line.split_once(':') else { continue };
        match key.trim() {
            "Name" => name = Some(value.trim()),
            "Private Size" | "Snapshot Private Size" | "Unique Size" => {
                if let (Some(n), Some(b)) = (name, private_bytes(value)) { result.insert(n, b); }
            }
            _ => {}
        }
    }
    result
}

impl Snapshots {
    fn parse(names: &BTreeSet<&str>, diskutil: &str) -> Self {
        let sizes = sizes(diskutil);
        let mut s = Self { count: Some(names.len()), ..Default::default() };
        for bytes in names.iter().filter_map(|name| sizes.get(name)) {
            s.measured += 1;
            s.bytes = s.bytes.saturating_add(*bytes);
        }
        s
    }

    pub async fn read() -> Self {
        if crate::migration::var_os("HUNT_STORAGE_ROOT").is_some() { return Self::default(); }
        let tm = run("/usr/bin/tmutil", &["listlocalsnapshots", "/"], Duration::from_secs(10)).await;
        if tm.code != 0 { return Self::default(); }
        let names = names(&tm.stdout);
        let details = if names.is_empty() { String::new() } else {
            let out = run("/usr/sbin/diskutil", &["apfs", "listSnapshots", DATA], Duration::from_secs(10)).await;
            if out.code == 0 { out.stdout } else { String::new() }
        };
        Self::parse(&names, &details)
    }
}

pub(super) fn breakdown(data: u64, scanned: u64, skipped: Option<&Skipped>, snaps: Snapshots) -> Value {
    let total = data.saturating_sub(scanned);
    let attributed = total.min(snaps.bytes);
    let mut remaining = total - attributed;
    let folders = skipped.map(|s| json!({ "home": s.home.json(&mut remaining),
        "users": s.users.json(&mut remaining), "system": s.system.json(&mut remaining) }));
    json!({ "total": total, "folders": folders,
        "snapshots": { "count": snaps.count, "measured": snaps.measured, "measuredBytes": snaps.bytes, "bytes": attributed },
        "other": remaining })
}

/// What makes up "macOS": the other volumes in the startup disk's APFS container. No root needed.
pub(super) async fn volumes() -> Value {
    if crate::migration::var_os("HUNT_STORAGE_ROOT").is_some() { return Value::Null; }
    let Some(container) = root_container() else { return Value::Null };
    let out = run("/bin/sh", &["-c", &format!("/usr/sbin/diskutil apfs list -plist {container} | /usr/bin/plutil -convert json -o - -")],
        Duration::from_secs(10)).await;
    volumes_from(&out.stdout)
}

/// Swap on the VM volume: what's in use, what's reserved, and the sleep image
pub(super) fn swap() -> Value {
    if crate::migration::var_os("HUNT_STORAGE_ROOT").is_some() { return Value::Null; }
    let mut x: libc::xsw_usage = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::xsw_usage>();
    let ok = unsafe { libc::sysctlbyname(c"vm.swapusage".as_ptr(), &mut x as *mut _ as *mut _, &mut len, std::ptr::null_mut(), 0) } == 0;
    let sleep = std::fs::metadata("/private/var/vm/sleepimage").map(|m| m.len()).unwrap_or(0);
    let (total, used) = if ok { (x.xsu_total, x.xsu_used) } else { (0, 0) };
    json!({ "total": total, "used": used, "sleepimage": sleep })
}

/// disk3, the container of the volume mounted at /
fn root_container() -> Option<String> {
    let mut sf: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c"/".as_ptr(), &mut sf) } != 0 { return None; }
    let n = container_of(&unsafe { std::ffi::CStr::from_ptr(sf.f_mntfromname.as_ptr()) }.to_string_lossy());
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| format!("disk{n}"))
}

fn volumes_from(apfs_json: &str) -> Value {
    let apfs: Value = serde_json::from_str(apfs_json).unwrap_or(Value::Null);
    apfs["Containers"].as_array().into_iter().flatten()
        .flat_map(|c| c["Volumes"].as_array().into_iter().flatten())
        .filter_map(|v| {
            let role = v["Roles"].as_array().and_then(|r| r.first()).and_then(Value::as_str).unwrap_or("");
            let bytes = v["CapacityInUse"].as_u64().unwrap_or(0);
            // only what macOS itself keeps: user volumes and other installs' Data are not macOS
            (matches!(role, "System" | "Preboot" | "Recovery" | "Update") && bytes > 0).then(|| json!({ "name": v["Name"], "role": role, "bytes": bytes, "dev": v["DeviceIdentifier"] }))
        }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_list_system_volumes_and_swap() {
        let apfs = r#"{"Containers":[{"Volumes":[
            {"Name":"Macintosh HD","Roles":["System"],"CapacityInUse":13660499968},
            {"Name":"Preboot","Roles":["Preboot"],"CapacityInUse":12012589056},
            {"Name":"Data","Roles":["Data"],"CapacityInUse":605008068608},
            {"Name":"VM","Roles":["VM"],"CapacityInUse":11811192832},
            {"Name":"Update","Roles":["Update"],"CapacityInUse":0},
            {"Name":"Recovery","Roles":["Recovery"],"CapacityInUse":4012826624},
            {"Name":"Work","Roles":[],"CapacityInUse":5}]}]}"#;
        let v = volumes_from(apfs);
        let names: Vec<_> = v.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Macintosh HD", "Preboot", "Recovery"]);
        assert_eq!(v[2]["role"], "Recovery");
        assert_eq!(volumes_from("").as_array().unwrap().len(), 0);
        assert_eq!(container_of("/dev/disk3s1s1"), "3");
    }

    #[test]
    fn tmutil_names_and_private_sizes_match_only_time_machine() {
        let tm = "Snapshots for volume group containing disk /:\ncom.apple.TimeMachine.A.local\ncom.apple.os.update-123\ncom.apple.TimeMachine.B.local\ncom.apple.TimeMachine.A.local";
        let disk = "Snapshots for disk3s5 (3 found)\n+-- ABC\n|   Name: com.apple.TimeMachine.A.local\n|   Private Size: 1.2 KB (1,234 Bytes)\n|   Cumulative Size: 9999 B\n+-- DEF\n    Name: com.apple.TimeMachine.B.local\n    Purgeable: Yes\n+-- GHI\n    Name: com.apple.os.update-123\n    Private Size: 90000 B";
        let s = Snapshots::parse(&names(tm), disk);
        assert_eq!((s.count, s.measured, s.bytes), (Some(2), 1, 1234));
        assert_eq!(private_bytes("1.2 GB"), Some(1_200_000_000));
        let s = Snapshots::parse(&names(tm), "Name: com.apple.TimeMachine.A.local\nPrivate Size: unknown");
        assert_eq!((s.count, s.measured, s.bytes), (Some(2), 0, 0));
        assert_eq!(Snapshots::parse(&names("Snapshots for disk /:"), disk).count, Some(0));
    }

    #[test]
    fn attributed_bytes_and_remainder_partition_hidden_space() {
        for (data, scanned, bytes, total, other) in [(100, 40, 15, 60, 45), (100, 40, 80, 60, 0), (40, 100, 9, 0, 0), (100, 40, 0, 60, 60)] {
            let b = breakdown(data, scanned, None, Snapshots { bytes, ..Default::default() });
            assert_eq!(b["total"], total);
            assert_eq!(b["other"], other);
            assert_eq!(b["snapshots"]["measuredBytes"], bytes);
            assert_eq!(b["snapshots"]["bytes"].as_u64().unwrap() + other, total);
        }
    }

    #[test]
    fn folder_estimates_follow_the_same_path_across_scans() {
        use crate::walk::Node;
        let mut previous = Tree { show: "/fixture".into(), files: None, denied: Some(vec![]), nodes: vec![
            Node { kids: vec![1], size: 123, ..Default::default() },
            Node { name: "Documents".into(), size: 123, ..Default::default() },
        ] };
        let mut current = previous.clone();
        current.nodes[1].size = 0;
        current.denied = Some(vec![Denied { path: "/fixture/Documents".into(), estimate: 0 }]);
        estimate_folders(&mut current, &previous);
        assert_eq!(current.denied.as_ref().unwrap()[0].estimate, 123);
        previous = current.clone();
        current.denied.as_mut().unwrap()[0].estimate = 0;
        estimate_folders(&mut current, &previous);
        assert_eq!(current.denied.as_ref().unwrap()[0].estimate, 123);
        current.denied.as_mut().unwrap()[0].estimate = 0;
        current.nodes[1].size = 10;
        estimate_folders(&mut current, &previous);
        assert_eq!(current.denied.as_ref().unwrap()[0].estimate, 0, "partial reads stay unattributed");
    }

    #[test]
    fn skipped_folders_are_disjoint_and_use_display_paths() {
        let paths = ["Users/jo/Documents", "Users/jo2/Music", "Library/Secrets", "private/var/db", "Users/Shared/Private"]
            .map(|p| Denied { path: format!("{DATA}/{p}"), estimate: 15 });
        let s = Skipped::from_paths(&paths, Path::new("/Users/jo"));
        assert_eq!(s.home.paths[0].0, "/Users/jo/Documents");
        assert_eq!(s.users.paths[0].0, "/Users/jo2/Music");
        assert_eq!(s.system.count, 3);
        for total in [0, 15, 42, 100] {
            let b = breakdown(total, 0, Some(&s), Snapshots { bytes: 10, ..Default::default() });
            assert_eq!(b["folders"]["home"]["measuredBytes"], 15);
            assert_eq!(b["folders"]["home"]["bytes"], total.saturating_sub(10).min(15));
            let folders: u64 = ["home", "users", "system"].iter().map(|k| b["folders"][k]["bytes"].as_u64().unwrap()).sum();
            assert_eq!(folders + b["snapshots"]["bytes"].as_u64().unwrap() + b["other"].as_u64().unwrap(), total);
            assert_eq!(b["other"], total.saturating_sub(85));
        }
    }
}
