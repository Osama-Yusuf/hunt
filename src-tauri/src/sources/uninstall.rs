//! Storage → Apps: every installed app with its size, when it was last opened, and what it
//! left in ~/Library. Uninstalling moves the app and the leftovers you pick to the Trash, so
//! Put Back undoes it. A leftover is offered only when its name is the app's bundle id
//! (checked) or exactly the app's name (unchecked: a name can be shared).
use crate::util::home;
use crate::walk::{self, Progress};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct App { pub id: String, pub path: String, pub name: String, pub names: Vec<String>, pub bid: String, pub version: Option<String>, pub icon: Option<String> }

#[derive(Clone, Debug, PartialEq)]
pub struct Left { pub path: PathBuf, pub why: String, pub sure: bool, pub kind: &'static str }

/// Where apps live; tests point HUNT_STORAGE_ROOT at a folder of their own
pub fn app_dirs() -> Vec<PathBuf> {
    match crate::migration::var("HUNT_STORAGE_ROOT") {
        Ok(r) => vec![PathBuf::from(r).join("Applications")],
        Err(_) => vec![PathBuf::from("/Applications"), home().join("Applications")],
    }
}

/// ~/Library, where leftovers are looked for. Under HUNT_STORAGE_ROOT only a home inside that
/// root counts, so a test can never reach the real Library.
pub fn library() -> Option<PathBuf> {
    let h = home();
    match crate::migration::var("HUNT_STORAGE_ROOT") { Ok(r) => (!r.is_empty() && h.starts_with(&r)).then(|| h.join("Library")), Err(_) => Some(h.join("Library")) }
}

/// .app bundles in these folders and one folder down (vendors group theirs, like Adobe's). Links are skipped.
pub fn bundles(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let is_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let is_app = |p: &Path| p.extension().is_some_and(|x| x == "app") && is_dir(p);
    let mut out = vec![];
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for p in rd.flatten().map(|e| e.path()) {
            if is_app(&p) { out.push(p); } else if is_dir(&p) {
                if let Ok(rd) = std::fs::read_dir(&p) { out.extend(rd.flatten().map(|e| e.path()).filter(|q| is_app(q))); }
            }
        }
    }
    out.sort();
    out
}

type Mtimes = Vec<(PathBuf, Option<std::time::SystemTime>)>;
static BIDS: std::sync::Mutex<Option<(Mtimes, std::sync::Arc<std::collections::HashSet<String>>)>> = std::sync::Mutex::new(None);

/// Bundle IDs (lowercased) of the apps in `dirs`, cached on the mtimes of those folders and
/// their vendor subfolders. The lock is held while reading, so overlapping callers wait, not redo
pub fn bundle_ids(dirs: &[PathBuf]) -> std::sync::Arc<std::collections::HashSet<String>> {
    let mt = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut key: Mtimes = vec![];
    for d in dirs {
        key.push((d.clone(), mt(d)));
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        key.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_none_or(|x| x != "app") && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())).map(|p| { let t = mt(&p); (p, t) }));
    }
    key.sort();
    let mut c = BIDS.lock().unwrap();
    if let Some((k, ids)) = c.as_ref() { if *k == key { return ids.clone(); } }
    let ids = std::sync::Arc::new(bundles(dirs).iter().filter_map(|p| info(p)).map(|a| a.bid.to_lowercase()).collect());
    *c = Some((key, std::sync::Arc::clone(&ids)));
    ids
}

pub fn short_hash(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// A plist as JSON. The plist crate reads XML, binary and ASCII plists in process, dates included
/// (plutil's json conversion refuses dates, and its per-key extract lost dicts on macOS 15).
/// Anything the crate rejects goes to plutil: whole file, else the `keys` one by one.
pub fn plist_json(plist: &Path, keys: &[&str]) -> Value {
    if let Some(d) = plist::Value::from_file(plist).ok().and_then(|v| serde_json::to_value(v).ok()) { return d; }
    let d = Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(plist).output().ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or(Value::Null);
    if !d.is_null() { return d; }
    // `-extract k json` refuses scalars in a file holding a date or data, but gets arrays and dicts that don't;
    // `raw` gets scalars, as strings. Try json, then raw
    let out = |k: &str, f: &str| Command::new("/usr/bin/plutil").args(["-extract", k, f, "-o", "-"]).arg(plist).output().ok().filter(|o| o.status.success());
    let key = |k: &str| out(k, "json").and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .or_else(|| out(k, "raw").map(|o| json!(String::from_utf8_lossy(&o.stdout).trim())));
    let mut d = json!({});
    for k in keys { if let Some(v) = key(k) { d[*k] = v; } }
    d
}

/// Name, bundle id, version and icon from Info.plist
pub fn info(p: &Path) -> Option<App> {
    let d = plist_json(&p.join("Contents/Info.plist"), &["CFBundleIdentifier", "CFBundleName", "CFBundleDisplayName", "CFBundleShortVersionString", "CFBundleIconFile"]);
    let s = |k: &str| d[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let bid = s("CFBundleIdentifier")?;
    let stem = p.file_stem()?.to_string_lossy().into_owned();
    let mut names = vec![stem.clone()];
    for k in ["CFBundleName", "CFBundleDisplayName"] { if let Some(n) = s(k) { if !names.iter().any(|x| x.eq_ignore_ascii_case(&n)) { names.push(n); } } }
    let icon = s("CFBundleIconFile").map(|f| p.join("Contents/Resources").join(if f.ends_with(".icns") { f } else { format!("{f}.icns") }))
        .filter(|f| f.exists()).map(|f| f.to_string_lossy().into_owned());
    let path = p.to_string_lossy().into_owned();
    Some(App { id: short_hash(&path), path, name: stem, names, bid, version: s("CFBundleShortVersionString"), icon })
}

/// Owned by another user (App Store and system-installed apps are root's): moving it takes your password
pub fn needs_admin(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).is_ok_and(|m| m.uid() != unsafe { libc::getuid() })
}

/// macOS's own, guarded by System Integrity Protection: nobody can remove it, Finder included
pub fn protected(p: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_RESTRICTED: u32 = 0x0008_0000;
    std::fs::symlink_metadata(p).is_ok_and(|m| m.st_flags() & SF_RESTRICTED != 0)
}

/// Finder moves it to the Trash and asks for your password itself, the same as dragging it there
pub fn finder_trash(p: &Path) -> Result<(), String> {
    let o = Command::new("/usr/bin/osascript").args(["-e", &finder_script(p)]).output().map_err(|e| e.to_string())?;
    if o.status.success() { return Ok(()); }
    let err = String::from_utf8_lossy(&o.stderr);
    Err(if err.contains("-128") { "Cancelled".into() } else if err.contains("-1712") { "Finder waited too long for the password".into() } else if err.contains("-1743") { "Hunt isn't allowed to ask Finder: allow it in System Settings, Privacy & Security, Automation".into() } else { err.trim().to_string() })
}

fn finder_script(p: &Path) -> String {
    let q = p.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    // the password prompt may sit a while: wait 10 minutes, not AppleScript's default 2
    format!("with timeout of 600 seconds\ntell application \"Finder\" to delete (POSIX file \"{q}\" as alias)\nend timeout")
}

/// Words too common to tie a folder to one app by name
const GENERIC: [&str; 22] = ["google", "microsoft", "apple", "adobe", "electron", "mozilla", "jetbrains", "crashreporter", "cloudkit", "default",
    "temp", "logs", "cache", "caches", "data", "helper", "update", "updater", "app", "apps", "code helper", "setup"];

/// Each place an app leaves things, and how a name there points at it.
/// `b` is the bundle id, lowercased. Containers stay out without Full Disk Access: macOS asks first.
fn by_bid(dir: &str, n: &str, b: &str) -> bool {
    let sub = |n: &str| n == b || n.starts_with(&format!("{b}."));
    match dir {
        "Application Support" | "Caches" | "Logs" | "HTTPStorages" | "WebKit" | "Application Scripts" | "Containers" => sub(n),
        "Preferences" | "Preferences/ByHost" | "LaunchAgents" => n.ends_with(".plist") && sub(n),
        "Saved Application State" => n == format!("{b}.savedstate"),
        "Group Containers" => n.ends_with(&format!(".{b}")),
        _ => false,
    }
}
const DIRS: [&str; 12] = ["Application Support", "Caches", "Logs", "HTTPStorages", "WebKit", "Application Scripts", "Preferences", "Preferences/ByHost",
    "LaunchAgents", "Saved Application State", "Containers", "Group Containers"];
const BY_NAME: [&str; 3] = ["Application Support", "Caches", "Logs"];

/// What losing it costs. cache: rebuilds by itself. settings: preferences, cookies and window
/// state, so it starts like new and you sign in again. data: what the app made or keeps for you
/// (documents, recordings, keys, local databases, a browser profile, a web app's local storage)
/// that may exist nowhere else.
pub fn kind(dir: &str) -> &'static str {
    match dir {
        "Caches" | "Logs" => "cache",
        "Preferences" | "Preferences/ByHost" | "LaunchAgents" | "Application Scripts" | "HTTPStorages" | "Saved Application State" => "settings",
        _ => "data",
    }
}

/// What one app left in `lib` (~/Library). `others` are the other installed apps: a folder that's
/// theirs, or named like one of them too, isn't offered.
pub fn leftovers(lib: &Path, app: &App, others: &[App], sandbox: bool) -> Vec<Left> {
    let b = app.bid.to_lowercase();
    // another copy with the same bundle id reads and writes the same data: none of it is this copy's to take
    if others.iter().any(|o| o.bid.eq_ignore_ascii_case(&app.bid)) { return vec![]; }
    let mut out = vec![];
    for dir in DIRS {
        if !sandbox && dir.contains("Containers") { continue; }
        let Ok(rd) = std::fs::read_dir(lib.join(dir)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name.to_lowercase();
            // a more specific bundle id that's installed owns it (com.foo.app.helper is its own app)
            let theirs = |o: &App| { let ob = o.bid.to_lowercase(); ob != b && ob.starts_with(&b) && by_bid(dir, &n, &ob) };
            if by_bid(dir, &n, &b) && !others.iter().any(theirs) {
                // a group container is shared by design: other apps from the same developer may use it too
                out.push(if dir == "Group Containers" { Left { path: e.path(), why: "A group container: other apps from the same developer may share it".into(), sure: false, kind: kind(dir) } }
                    else { Left { path: e.path(), why: format!("Named after its bundle id, {}", app.bid), sure: true, kind: kind(dir) } });
            } else if BY_NAME.contains(&dir) {
                let Some(x) = app.names.iter().find(|x| x.len() >= 4 && x.eq_ignore_ascii_case(&name) && !GENERIC.contains(&&*x.to_lowercase())) else { continue };
                let shared = others.iter().any(|o| !o.bid.to_lowercase().starts_with(&b) && (o.names.iter().any(|x| x.eq_ignore_ascii_case(&name)) || o.bid.to_lowercase().split('.').any(|p| p == n)));
                if !shared { out.push(Left { path: e.path(), why: format!("Named like the app, {x}"), sure: false, kind: kind(dir) }); }
            }
        }
    }
    out
}

/// When a bundle last changed (ms). An app that updates itself in place leaves the .app folder's
/// own date alone, but not its Info.plist's
pub fn changed(app: &Path) -> i64 {
    ["", "Contents", "Contents/Info.plist"].iter().filter_map(|p| std::fs::metadata(app.join(p)).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64).max().unwrap_or(0)
}

/// Bytes on disk: a folder walked, a file's own blocks
pub fn size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if m.is_dir() { walk::walk(&p.to_string_lossy(), &[], &Progress::default()).nodes[0].size } else { std::os::unix::fs::MetadataExt::blocks(&m) * 512 }
}

/// When Spotlight last saw each app opened, ms (None: never, or not indexed)
pub fn last_used(paths: &[String]) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for chunk in paths.chunks(200) {
        let Ok(o) = Command::new("/usr/bin/mdls").args(["-name", "kMDItemLastUsedDate", "-raw"]).args(chunk).output() else { continue };
        // -raw prints the values NUL-separated: "2026-11-28 10:15:02 +0000" or "(null)"
        for (p, v) in chunk.iter().zip(String::from_utf8_lossy(&o.stdout).split('\0')) {
            if let Some(t) = v.get(..19).and_then(|d| crate::detect::parse_time(&format!("{}Z", d.replacen(' ', "T", 1)))) { out.insert(p.clone(), t); }
        }
    }
    out
}

pub fn left_json(l: &Left, size: u64) -> Value {
    json!({ "path": l.path.to_string_lossy(), "size": size, "why": l.why, "sure": l.sure, "kind": l.kind })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(bid: &str, names: &[&str]) -> App {
        App { id: String::new(), path: format!("/Applications/{}.app", names[0]), name: names[0].into(), names: names.iter().map(|s| s.to_string()).collect(), bid: bid.into(), version: None, icon: None }
    }

    #[test]
    fn leftovers_match_bundle_id_and_exact_name_only() {
        let lib = std::env::temp_dir().join(format!("hunt-uninst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        for p in ["Application Support/com.acme.Notes", "Application Support/Notes", "Application Support/NotesPlus", "Application Support/Google",
                  "Caches/com.acme.notes", "Caches/com.acme.notes.helper", "Caches/com.acme.notesx", "Containers/com.acme.Notes",
                  "Saved Application State/com.acme.Notes.savedState", "Logs/Notes"] { std::fs::create_dir_all(lib.join(p)).unwrap(); }
        std::fs::create_dir_all(lib.join("Preferences/ByHost")).unwrap();
        for f in ["Preferences/com.acme.Notes.plist", "Preferences/com.acme.NotesX.plist", "Preferences/ByHost/com.acme.Notes.ABC-123.plist"] { std::fs::write(lib.join(f), "x").unwrap(); }
        let notes = app("com.acme.Notes", &["Notes"]);
        let helper = app("com.acme.Notes.helper", &["Notes Helper"]);
        let names = |v: &[Left]| { let mut v: Vec<String> = v.iter().map(|l| format!("{}{}", l.path.strip_prefix(&lib).unwrap().display(), if l.sure { "" } else { " ?" })).collect(); v.sort(); v };
        let got = leftovers(&lib, &notes, &[helper.clone()], false);
        assert_eq!(names(&got), ["Application Support/Notes ?", "Application Support/com.acme.Notes", "Caches/com.acme.notes", "Logs/Notes ?",
            "Preferences/ByHost/com.acme.Notes.ABC-123.plist", "Preferences/com.acme.Notes.plist", "Saved Application State/com.acme.Notes.savedState"]);
        // with Full Disk Access its sandbox container comes too
        assert!(names(&leftovers(&lib, &notes, &[helper.clone()], true)).contains(&"Containers/com.acme.Notes".to_string()));
        // a name another installed app shares isn't offered
        let other = app("com.other.notes", &["Notes Pro", "Notes"]);
        assert!(!names(&leftovers(&lib, &notes, &[other], false)).iter().any(|n| n.ends_with(" ?")));
        // too generic a name
        assert!(leftovers(&lib, &app("com.google.Chrome", &["Google"]), &[], false).is_empty());
        // what losing each costs
        let k = |end: &str| got.iter().find(|l| l.path.ends_with(end)).unwrap().kind;
        assert_eq!((k("Caches/com.acme.notes"), k("Preferences/com.acme.Notes.plist"), k("Application Support/com.acme.Notes"), k("Logs/Notes")), ("cache", "settings", "data", "cache"));
        assert_eq!((kind("HTTPStorages"), kind("Saved Application State"), kind("WebKit"), kind("Containers"), kind("Group Containers")), ("settings", "settings", "data", "data", "data"));
        // a second copy of the same app keeps using all of it
        assert!(leftovers(&lib, &notes, &[app("com.acme.notes", &["Notes 2"])], true).is_empty());
        // a group container is offered, never picked for you
        std::fs::create_dir_all(lib.join("Group Containers/TEAM.com.acme.Notes")).unwrap();
        assert!(leftovers(&lib, &notes, &[], true).iter().any(|l| l.path.ends_with("TEAM.com.acme.Notes") && !l.sure));
        std::fs::remove_dir_all(&lib).ok();
    }

    #[test]
    fn finder_script_quotes_the_path() {
        assert_eq!(finder_script(Path::new(r#"/Applications/My "App"\x.app"#)), "with timeout of 600 seconds\n".to_string() + r#"tell application "Finder" to delete (POSIX file "/Applications/My \"App\"\\x.app" as alias)"# + "\nend timeout");
    }

    /// An update in place touches what's inside, not the .app folder: its size must be measured again
    #[test]
    fn an_app_updated_in_place_counts_as_changed() {
        let app = std::env::temp_dir().join(format!("hunt-changed-{}.app", std::process::id()));
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "1").unwrap();
        let at = |p: &str, secs: u64| std::fs::File::open(app.join(p)).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        for p in ["", "Contents", "Contents/Info.plist"] { at(p, 1000); }
        assert_eq!(changed(&app), 1_000_000);
        at("Contents/Info.plist", 2000);
        assert_eq!(changed(&app), 2_000_000);
        std::fs::remove_dir_all(&app).unwrap();
    }

    #[test]
    fn bundles_finds_apps_one_folder_down_and_skips_links() {
        let root = std::env::temp_dir().join(format!("hunt-bundles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for p in ["A.app/Contents", "Vendor/B.app/Contents", "Vendor/deeper/C.app", "notes"] { std::fs::create_dir_all(root.join(p)).unwrap(); }
        std::os::unix::fs::symlink(root.join("A.app"), root.join("Link.app")).unwrap();
        let got: Vec<String> = bundles(&[root.clone()]).iter().map(|p| p.strip_prefix(&root).unwrap().display().to_string()).collect();
        assert_eq!(got, ["A.app", "Vendor/B.app"]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn plist_json_reads_keys_from_a_plist_holding_a_date() {
        let dir = std::env::temp_dir().join(format!("plist-date-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("Info.plist");
        std::fs::write(&p, r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.t</string><key>Built</key><date>2020-01-01T00:00:00Z</date><key>Cal</key><dict><key>Hour</key><integer>3</integer></dict></dict></plist>"#).unwrap();
        let d = plist_json(&p, &["CFBundleIdentifier", "Cal"]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(d["CFBundleIdentifier"], "com.t");
        assert_eq!(d["Cal"]["Hour"], 3);
    }

    #[test]
    fn plist_json_falls_back_to_plutil_for_files_the_crate_rejects() {
        // plutil also reads JSON-format plists; the plist crate does not.
        let dir = std::env::temp_dir().join(format!("plist-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("Info.plist");
        std::fs::write(&p, r#"{"CFBundleIdentifier":"com.t","Cal":{"Hour":3}}"#).unwrap();
        assert!(plist::Value::from_file(&p).is_err());
        let d = plist_json(&p, &["CFBundleIdentifier", "Cal"]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(d["CFBundleIdentifier"], "com.t");
        assert_eq!(d["Cal"]["Hour"], 3);
    }

}
