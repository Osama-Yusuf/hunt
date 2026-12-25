//! What Storage may clean on Windows, and the only code that does it. Everything goes to the Recycle
//! Bin, whole and restorable, or stays where it is: nothing here deletes.
//!
//! The list is an allow-list written for Windows: package caches at their usual places, and build
//! folders of your own projects. A path from the page is never used, only an entry of that list.
use crate::walk::{MARKERS, Tree};
use serde_json::{Value, json};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::*;
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT};

const MIN_ITEM: u64 = 20 << 20;
/// a project untouched this long has its build folders picked for you
const STALE: i64 = 30 * 86_400_000;

/// Caches their tool fills again by itself: name, folder in your profile, what happens next
const CACHES: [(&str, &str, &str); 10] = [
    ("npm cache", "AppData/Local/npm-cache", "npm downloads packages again when a project needs them"),
    ("Yarn cache", "AppData/Local/Yarn/Cache", "Yarn downloads packages again when a project needs them"),
    ("pip cache", "AppData/Local/pip/Cache", "pip downloads packages again when it installs them"),
    ("NuGet download cache", "AppData/Local/NuGet/v3-cache", "NuGet asks its servers again"),
    ("Go build cache", "AppData/Local/go-build", "The next Go build compiles everything once"),
    ("Cargo download cache", ".cargo/registry/cache", "Cargo downloads crates again when a build needs them"),
    ("node-gyp cache", "AppData/Local/node-gyp/Cache", "node-gyp downloads Node's headers again"),
    ("Electron download cache", "AppData/Local/electron/Cache", "Electron is downloaded again on the next install"),
    ("Playwright browsers", "AppData/Local/ms-playwright", "npx playwright install downloads them again"),
    ("Cypress", "AppData/Local/Cypress/Cache", "npx cypress install downloads it again"),
];
/// What a project builds into, by the file that makes it one
const BUILDS: [(&str, &[&str], &str); 2] = [
    ("package.json", &["node_modules", ".next", ".nuxt", ".turbo"], "Installing or building the project again brings it back"),
    ("Cargo.toml", &["target"], "The next cargo build makes it again"),
];

pub struct Item { pub id: String, group: &'static str, title: String, pub path: String, pub size: u64, shared: u64, after: &'static str, pick: bool, age: Option<i64> }
impl Item {
    pub fn json(&self) -> Value {
        json!({ "id": self.id, "group": self.group, "title": self.title, "path": self.path, "size": self.size, "shared": self.shared, "how": "trash",
            "after": self.after, "pick": self.pick, "age": self.age, "blocked": null })
    }
}

/// The list, from the last scan. `h` is your profile as the map has it: /Users/you
pub fn findings(t: &Tree, h: &str, now: i64) -> Vec<Item> {
    let mut out = vec![];
    let mut add = |group, id: String, title: String, i: u32, after, pick: bool, age| {
        let n = &t.nodes[i as usize];
        if n.closed || n.size + n.shared < MIN_ITEM { return; }
        out.push(Item { id, group, title, path: t.path(i), size: n.size, shared: n.shared, after, pick: pick && n.size >= MIN_ITEM, age });
    };
    for (title, at, after) in CACHES {
        if let Some(i) = t.find(&format!("{h}/{at}")) { add("caches", at.into(), title.into(), i, after, true, None); }
    }
    let marker = |i: u32, m: &str| t.nodes[i as usize].markers & 1 << MARKERS.iter().position(|x| *x == m).unwrap() != 0;
    let Some(top) = t.find(h) else { return out };
    // your own folders only: not AppData, and nothing under a name with a dot, where programs keep theirs
    let mut todo: Vec<(u32, bool)> = vec![(top, false)];
    while let Some((i, repo)) = todo.pop() {
        let n = &t.nodes[i as usize];
        // a repository, so what it's made from is somewhere else too
        let repo = repo || i != top && marker(i, ".git");
        let builds: Vec<_> = BUILDS.iter().filter(|b| repo && marker(i, b.0)).collect();
        for &k in &n.kids {
            let kid = &t.nodes[k as usize];
            if let Some(b) = builds.iter().find(|b| b.1.contains(&&*kid.name)) {
                let age = now - n.newest * 1000;
                add("builds", format!("build:{}", t.path(k)), format!("{} · {}", n.name, kid.name), k, b.2, age > STALE, Some(age));
            } else if !kid.closed && !kid.folded && !kid.name.starts_with('.') && !(i == top && kid.name.eq_ignore_ascii_case("AppData")) { todo.push((k, repo)); }
        }
    }
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.id.cmp(&b.id)));
    out
}

/// `\\?\C:\Users`: no length limit, and the name as it is
fn long(p: &Path) -> PathBuf { format!(r"\\?\{}", p.display()).into() }

/// The one check before anything moves: a folder inside your profile, reached and filled without a
/// single junction, symlink, mounted drive or file kept online. When in doubt it says no.
pub fn safe(path: &str, home: &Path) -> std::result::Result<PathBuf, String> {
    let p = PathBuf::from(path.replace('/', "\\"));
    let home = PathBuf::from(home.to_string_lossy().replace('/', "\\"));
    if path.chars().any(|c| c.is_control()) || p.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir)) { return Err("Not a plain path".into()); }
    if p == home || !p.starts_with(&home) || home.components().count() < 3 { return Err("Only things in your own folder".into()); }
    const LEADS_AWAY: u32 = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_OFFLINE;
    for up in p.ancestors().filter(|a| a.parent().is_some()) {
        let m = std::fs::symlink_metadata(long(up)).map_err(|_| "It's gone".to_string())?;
        if m.file_attributes() & LEADS_AWAY != 0 || !m.is_dir() { return Err("It's behind a link, or kept online".into()); }
    }
    // where Windows says it really is: a short name or a substituted drive isn't the path that was looked at
    let real = long(&p).canonicalize().map_err(|_| "It's gone".to_string())?;
    if !real.to_string_lossy().eq_ignore_ascii_case(&long(&p).to_string_lossy()) { return Err("It's behind a link, or kept online".into()); }
    if ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(std::env::var_os).any(|o| p.starts_with(o)) { return Err("OneDrive looks after that folder".into()); }
    let mut todo = vec![long(&p)];
    while let Some(d) = todo.pop() {
        let unread = |e: std::io::Error| format!("Hunt couldn't look at everything in it: {e}");
        for e in std::fs::read_dir(&d).map_err(unread)? {
            let e = e.map_err(unread)?;
            let m = e.metadata().map_err(unread)?; // of the entry itself, never of what it leads to
            if m.file_attributes() & LEADS_AWAY != 0 { return Err(format!("{} in it is a link, or kept online", e.file_name().to_string_lossy())); }
            if m.is_dir() { todo.push(e.path()); }
        }
    }
    Ok(p)
}

/// Windows deletes for good what its Bin can't take (too big, or a drive without one). It says so just before: then this stops it.
#[implement(IFileOperationProgressSink)]
struct OnlyTheBin(Arc<Mutex<bool>>);
#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for OnlyTheBin_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> { if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 { Err(E_ABORT.into()) } else { Ok(()) } }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, done: HRESULT, there: Ref<IShellItem>) -> Result<()> { *self.0.lock().unwrap() = done.is_ok() && there.is_some(); Ok(()) }
    fn StartOperations(&self) -> Result<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Result<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> { Ok(()) }
    fn ResetTimer(&self) -> Result<()> { Ok(()) }
    fn PauseTimer(&self) -> Result<()> { Ok(()) }
    fn ResumeTimer(&self) -> Result<()> { Ok(()) }
}

/// Into the Recycle Bin, or an error and it's still there. Asks nothing and shows nothing.
pub fn recycle(p: &Path) -> std::result::Result<(), String> {
    // the shell's file operations want a thread of the apartment kind, so it gets one of its own
    std::thread::scope(|s| s.spawn(|| unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let binned = Arc::new(Mutex::new(false));
        let done = (|| {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOperationFlags(FOF_NO_UI | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOFX_EARLYFAILURE)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()), None)?;
            let sink: IFileOperationProgressSink = OnlyTheBin(binned.clone()).into();
            op.DeleteItem(&item, &sink)?;
            op.PerformOperations()
        })();
        CoUninitialize();
        done.map(|()| *binned.lock().unwrap())
    }).join().unwrap())
        .map_err(|e| format!("Windows didn't move it to the Recycle Bin: {}", e.message()))
        .and_then(|b| if b { Ok(()) } else { Err("Windows didn't move it to the Recycle Bin. A program may be using it, or the Bin is too small for it".into()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::{Progress, walk};
    use std::fs;
    use std::os::windows::process::CommandExt;

    fn cmd(line: &str) -> bool { std::process::Command::new("cmd").raw_arg(format!("/c {line}")).output().unwrap().status.success() }
    fn slashes(p: &Path) -> String { p.to_string_lossy().replace('\\', "/") }

    /// A folder of its own by its real name: CI's temp folder is written with a short one
    struct Fixture { _tmp: tempfile::TempDir, root: PathBuf, home: PathBuf }
    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = PathBuf::from(tmp.path().canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\"));
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir(root.join("outside")).unwrap();
        fs::write(root.join("outside/keep"), "untouched").unwrap();
        Fixture { _tmp: tmp, root, home }
    }
    fn big(p: PathBuf) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, vec![1u8; 21 << 20]).unwrap(); }

    #[test]
    fn only_known_caches_and_builds_of_your_own_repositories_are_listed() {
        let f = fixture();
        for x in ["AppData/Local/npm-cache/_cacache/a", "AppData/Local/pip/Cache/a", "AppData/Local/Google/Chrome/User Data/Default/History", "Documents/film.mov",
            // no repository, a program's own, or no package.json beside it
            "loose/node_modules/a", ".vscode/extensions/x/node_modules/a", "AppData/Roaming/npm/node_modules/a", "code/app/target/a", "code/other/node_modules/a",
            "code/app/node_modules/a", "code/tool/target/debug/a", "code/app/packages/web/node_modules/a"] { big(f.home.join(x)); }
        for x in ["loose", ".vscode/extensions/x", "AppData/Roaming/npm", "code/app", "code/app/packages/web"] { fs::write(f.home.join(x).join("package.json"), "{}").unwrap(); }
        fs::write(f.home.join("code/tool/Cargo.toml"), "").unwrap();
        for x in ["code/app/.git", "code/tool/.git", "code/other/.git", ".vscode/extensions/x/.git", "AppData/.git", ".git"] { fs::create_dir(f.home.join(x)).unwrap(); }
        fs::create_dir_all(f.home.join("AppData/Local/Yarn/Cache")).unwrap(); // too small to list
        let home = slashes(&f.home);
        let t = walk(&home, &[], &Progress::default());
        let list = |now| { let mut v: Vec<_> = findings(&t, &home, now).into_iter().map(|i| (i.id.replace(&home, "~"), i.pick)).collect(); v.sort(); v };
        let want = |old| vec![("AppData/Local/npm-cache".into(), true), ("AppData/Local/pip/Cache".into(), true),
            ("build:~/code/app/node_modules".to_string(), old), ("build:~/code/app/packages/web/node_modules".into(), old), ("build:~/code/tool/target".into(), old)];
        let now = crate::util::now_ms();
        assert_eq!(list(now), want(false), "what you work on isn't picked for you");
        assert_eq!(list(now + STALE + 60_000), want(true));
        assert!(findings(&t, "/Users/nobody", now).is_empty());
    }

    #[test]
    fn anything_that_leads_away_is_refused() {
        let f = fixture();
        let ok = |p: &str| safe(&slashes(&f.home.join(p)), &f.home);
        let no = |p: &str, why: &str| { let e = ok(p).unwrap_err(); assert!(e.contains(why), "{p}: {e}"); };
        for d in ["good/deep", "junction-in", "link-in", "file-link-in", "offline-in"] { fs::create_dir_all(f.home.join(d)).unwrap(); fs::write(f.home.join(d).join("a"), "x").unwrap(); }
        assert_eq!(ok("good").unwrap(), f.home.join("good"));
        no("nothing", "gone");
        no("good/a", "link"); // a file
        no("good/../good", "plain path");
        for (p, h) in [(f.root.join("outside"), &f.home), (f.home.clone(), &f.home), (f.home.with_file_name("home2"), &f.home), (f.home.join("good"), &PathBuf::from("C:/"))] {
            assert_eq!(safe(&slashes(&p), h).unwrap_err(), "Only things in your own folder");
        }
        let out = f.root.join("outside");
        // a junction and a symlink: itself, on the way there, and inside
        for (kind, name, inside) in [("/J", "junction", "junction-in"), ("/D", "link", "link-in")] {
            for at in [name.to_string(), format!("{inside}\\x")] { assert!(cmd(&format!("mklink {kind} \"{}\" \"{}\"", f.home.join(at).display(), out.display()))); }
            no(name, "behind a link");
            no(inside, "x in it is a link");
        }
        fs::create_dir(out.join("sub")).unwrap();
        no("junction/sub", "behind a link");
        assert!(cmd(&format!("mklink \"{}\" \"{}\"", f.home.join("file-link-in\\x").display(), out.join("keep").display())));
        no("file-link-in", "x in it is a link");
        assert!(cmd(&format!("attrib +o \"{}\"", f.home.join("offline-in\\a").display())));
        no("offline-in", "kept online");
        // a folder Hunt can't look into might hold any of these
        fs::create_dir_all(f.home.join("shut/in")).unwrap();
        assert!(cmd(&format!("icacls \"{}\" /deny *S-1-1-0:(RD)", f.home.join("shut\\in").display())));
        no("shut", "couldn't look");
        assert!(cmd(&format!("icacls \"{}\" /remove:d *S-1-1-0", f.home.join("shut\\in").display())));
        // another drive that shows as a folder, and one that shows as a letter (CI has both)
        if let Ok(volume) = std::process::Command::new("mountvol").args(["D:", "/L"]).output() {
            let volume = String::from_utf8_lossy(&volume.stdout).trim().to_string();
            fs::create_dir(f.home.join("mounted")).unwrap();
            if volume.starts_with(r"\\?\Volume") && cmd(&format!("mountvol \"{}\" {volume}", f.home.join("mounted").display())) {
                let refused = ok("mounted").unwrap_err();
                assert!(cmd(&format!("mountvol \"{}\" /D", f.home.join("mounted").display())));
                assert!(refused.contains("behind a link"), "{refused}");
            } else { assert!(std::env::var_os("CI").is_none(), "CI has a second drive: {volume}"); }
        }
        if Path::new("D:/").exists() { assert_eq!(safe("D:/a", &f.home).unwrap_err(), "Only things in your own folder"); }
        assert_eq!(fs::read_to_string(out.join("keep")).unwrap(), "untouched");
    }

    /// What OneDrive leaves for a file that isn't on this computer, made with the same calls
    #[test]
    fn a_file_kept_online_is_refused_and_takes_no_room() {
        use windows::Win32::Storage::CloudFilters::*;
        let f = fixture();
        let dir = f.home.join("cloud");
        fs::create_dir(&dir).unwrap();
        let (path, name, id) = (HSTRING::from(dir.as_os_str()), HSTRING::from("far.bin"), [1u8]);
        let reg = CF_SYNC_REGISTRATION { StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32, ProviderName: windows::core::w!("hunt test"), ProviderVersion: windows::core::w!("1"),
            ProviderId: windows::core::GUID::from_u128(0x5f1d_7c52_9f0c_4d0e_9a53_0b6c_7e0a_11d3), ..Default::default() };
        let policies = CF_SYNC_POLICIES { StructSize: size_of::<CF_SYNC_POLICIES>() as u32, Hydration: CF_HYDRATION_POLICY { Primary: CF_HYDRATION_POLICY_FULL, ..Default::default() },
            Population: CF_POPULATION_POLICY { Primary: CF_POPULATION_POLICY_ALWAYS_FULL, ..Default::default() }, ..Default::default() };
        unsafe { CfRegisterSyncRoot(&path, &reg, &policies, CF_REGISTER_FLAG_NONE) }.unwrap();
        let mut made = [CF_PLACEHOLDER_CREATE_INFO { RelativeFileName: PCWSTR(name.as_ptr()), FsMetadata: CF_FS_METADATA { FileSize: 64 << 20, ..Default::default() },
            FileIdentity: id.as_ptr().cast(), FileIdentityLength: 1, Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, ..Default::default() }];
        let ok = unsafe { CfCreatePlaceholders(&path, &mut made, CF_CREATE_FLAG_NONE, None) };
        let (itself, above) = (safe(&slashes(&dir), &f.home), { fs::create_dir(f.home.join("up")).unwrap(); safe(&slashes(&f.home), &f.root) });
        let t = walk(&slashes(&f.home), &[], &Progress::default());
        let len = fs::symlink_metadata(dir.join("far.bin")).map(|m| m.len());
        unsafe { CfUnregisterSyncRoot(&path) }.unwrap();
        ok.unwrap();
        assert_eq!(len.unwrap(), 64 << 20, "it says it's 64 MB");
        assert!(t.nodes[0].size < 1 << 20, "but takes none of the drive: {}", t.nodes[0].size);
        for r in [itself, above] { assert!(r.as_ref().is_err_and(|e| e.contains("kept online")), "{r:?}"); }
    }

    /// Only on CI: the Recycle Bin is the real one, whoever runs this
    #[test]
    fn it_goes_to_the_bin_whole_or_stays() {
        if std::env::var_os("CI").is_none() { return; }
        let f = fixture();
        let p = f.home.join("npm-cache");
        fs::create_dir_all(p.join("deep")).unwrap();
        fs::write(p.join("deep/a"), "x").unwrap();
        // a program has a file of it open
        let open = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("$f = [IO.File]::Open('{}', 'Open', 'Read', 'None'); 'open'; Start-Sleep 60", p.join("deep\\a").display())])
            .stdout(std::process::Stdio::piped()).spawn();
        let mut open = open.unwrap();
        std::io::Read::read_exact(open.stdout.as_mut().unwrap(), &mut [0u8; 4]).unwrap();
        let busy = recycle(&p);
        open.kill().unwrap();
        open.wait().unwrap();
        assert!(busy.is_err() && p.join("deep/a").exists(), "{busy:?}");
        recycle(&p).unwrap();
        assert!(!p.exists());
        assert!(recycle(&p).is_err());
    }
}
