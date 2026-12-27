//! What Storage may clean on Windows, and the only code that does it. Everything goes to the Recycle
//! Bin, whole and restorable, or stays where it is: nothing here deletes.
//!
//! The list is an allow-list written for Windows: package caches at their usual places, and build
//! folders of your own projects. A path from the page is never used, only an entry of that list.
use crate::walk::{AWAY, CHECKOUT, MARKERS, Tree};
use serde_json::{Value, json};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::*;
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE};

const MIN_ITEM: u64 = 20 << 20;
/// a project untouched this long has its build folders picked for you
const STALE: i64 = 30 * 86_400_000;

struct Cache { title: &'static str, at: &'static str, after: &'static str, pick: bool,
    /// what the tool itself puts there. With anything else in it, the folder stays: it may be yours
    known: fn(&str) -> bool }
fn hex(s: &str, n: usize) -> bool { s.len() >= n && s.bytes().take(n).all(|b| b.is_ascii_hexdigit()) }
/// 20.11.0, 23.0.0-nightly…
fn version(s: &str) -> bool { s.starts_with(|c: char| c.is_ascii_digit()) && s.contains('.') }
/// chromium-1200, firefox_beta-1500: the names Playwright downloads under. Its MCP server and its agents keep
/// profiles, with sign-ins, beside them (mcp-chrome-…, daemon)
fn browser(s: &str) -> bool {
    s.rsplit_once('-').is_some_and(|(name, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && ["chromium", "chromium_headless_shell", "chromium_tip_of_tree",
        "chromium_tip_of_tree_headless_shell", "firefox", "firefox_beta", "webkit", "ffmpeg", "winldd", "android"].contains(&name))
}

/// Caches their tool fills again by itself: name, folder in your profile, what happens next
const CACHES: [Cache; 9] = [
    // beside it is _npx: programs run from there may keep their files in it
    Cache { title: "npm cache", at: "AppData/Local/npm-cache/_cacache", after: "npm downloads packages again when a project needs them", pick: true,
        known: |n| ["content-v2", "index-v5", "tmp", "_lastverified"].contains(&n) },
    Cache { title: "Yarn cache", at: "AppData/Local/Yarn/Cache/v6", after: "Yarn downloads packages again when a project needs them", pick: true, known: |n| n == ".tmp" || n.starts_with("npm-") },
    Cache { title: "pip cache", at: "AppData/Local/pip/Cache", after: "pip downloads packages again when it installs them", pick: true,
        known: |n| ["http", "http-v2", "wheels", "selfcheck", "selfcheck.json", "CACHEDIR.TAG"].contains(&n) },
    Cache { title: "NuGet download cache", at: "AppData/Local/NuGet/v3-cache", after: "NuGet asks its servers again", pick: true, known: |n| hex(n, 40) },
    // a `fuzz` folder is what days of fuzzing found: go clean -cache leaves it too
    Cache { title: "Go build cache", at: "AppData/Local/go-build", after: "The next Go build compiles everything once", pick: true,
        known: |n| n.len() == 2 && hex(n, 2) || ["README", "trim.txt", "testexpire.txt", "size.txt"].contains(&n) },
    Cache { title: "Cargo download cache", at: ".cargo/registry/cache", after: "Cargo downloads crates again when a build needs them", pick: true,
        known: |n| n.rsplit_once('-').is_some_and(|(_, h)| h.len() == 16 && hex(h, 16)) },
    Cache { title: "node-gyp cache", at: "AppData/Local/node-gyp/Cache", after: "node-gyp downloads Node's headers again", pick: true, known: version },
    Cache { title: "Electron download cache", at: "AppData/Local/electron/Cache", after: "Electron is downloaded again on the next install", pick: true,
        known: |n| n.len() == 64 && hex(n, 64) || n.starts_with("electron-v") && n.ends_with(".zip") || n.starts_with("SHASUMS256.txt") },
    // offered, not picked: big downloads your tests stop without
    Cache { title: "Cypress", at: "AppData/Local/Cypress/Cache", after: "npx cypress install downloads it again", pick: false, known: version },
];
const PLAYWRIGHT: &str = "AppData/Local/ms-playwright";
/// What a project builds into, by the file that makes it one
const BUILDS: [(&str, &[&str], &str); 2] = [
    ("package.json", &["node_modules", ".next", ".nuxt", ".turbo"], "Installing or building the project again brings it back"),
    ("Cargo.toml", &["target"], "The next cargo build makes it again"),
];

pub struct Item { pub id: String, group: &'static str, title: String, pub path: String, pub size: u64, shared: u64, after: &'static str, pick: bool, age: Option<i64>, pub blocked: Option<String>,
    /// the repositories it's in, outermost first
    repos: Vec<String> }
impl Item {
    pub fn picked(&self) -> bool { self.pick && self.blocked.is_none() }
    pub fn json(&self) -> Value {
        json!({ "id": self.id, "group": self.group, "title": self.title, "path": self.path, "size": self.size, "shared": self.shared, "how": "trash",
            "after": self.after, "pick": self.picked(), "age": self.age, "blocked": self.blocked })
    }

    /// The scan's word against the disk as it is now. False when it's gone or isn't what it was
    pub fn look(&mut self, root: &str, home: &Path, now: i64) -> bool {
        let p = PathBuf::from(format!("{root}{}", self.path));
        if !still(&p, home) { return false; }
        if self.blocked.is_none() { self.blocked = stranger(&p, home).err(); }
        if self.blocked.is_none() && !self.repos.is_empty() && crate::util::find_bin("git").is_none() { self.blocked = Some(NO_GIT.into()); }
        // git writes these at a commit, a checkout or a look at what changed: used since the scan, or no telling
        let idle = |r: &String| {
            let git = PathBuf::from(format!("{root}{r}/.git"));
            let at = ["index", "HEAD", "logs/HEAD"].iter().filter_map(|f| std::fs::metadata(git.join(f)).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()).max();
            at.is_some_and(|u| now - u.as_millis() as i64 > STALE)
        };
        self.pick = self.pick && self.repos.iter().all(idle);
        true
    }
}

const LINKS: &str = "It has links or files kept online in it, as pnpm and workspaces make them. Hunt leaves those alone";
const OWN_GIT: &str = "It has a git repository of its own in it, which may hold work of yours";
const NO_GIT: &str = "Hunt asks git whether it's part of the project, and git isn't installed";

/// The list, from a scan that ended at `at`. `h` is your profile as the map has it: /Users/you
pub fn findings(t: &Tree, h: &str, at: i64) -> Vec<Item> {
    let mut out = vec![];
    let marker = |i: u32, m: &str| t.nodes[i as usize].markers & 1 << MARKERS.iter().position(|x| *x == m).unwrap() != 0;
    let mut add = |group, id: String, title: String, i: u32, after, pick: bool, age, repos| {
        let n = &t.nodes[i as usize];
        if n.closed || n.size + n.shared < MIN_ITEM { return; }
        out.push(Item { id, group, title, path: t.path(i), size: n.size, shared: n.shared, after, pick: pick && n.size >= MIN_ITEM, age, repos,
            blocked: if n.notes & CHECKOUT != 0 || marker(i, ".git") { Some(OWN_GIT.into()) } else { (n.notes & AWAY != 0).then(|| LINKS.into()) } });
    };
    for c in &CACHES {
        if let Some(i) = t.find(&format!("{h}/{}", c.at)) { add("caches", c.at.into(), c.title.into(), i, c.after, c.pick, None, vec![]); }
    }
    for &k in t.find(&format!("{h}/{PLAYWRIGHT}")).iter().flat_map(|i| &t.nodes[*i as usize].kids) {
        let name = &t.nodes[k as usize].name;
        if browser(name) { add("caches", format!("{PLAYWRIGHT}/{name}"), format!("Playwright's {name}"), k, "npx playwright install downloads it again", false, None, vec![]); }
    }
    let Some(top) = t.find(h) else { return out };
    // your own folders only: not AppData, and nothing under a name with a dot, where programs keep theirs
    let mut todo: Vec<(u32, Vec<u32>)> = vec![(top, vec![])];
    while let Some((i, mut repos)) = todo.pop() {
        let n = &t.nodes[i as usize];
        // a repository, so what it's made from is somewhere else too
        if i != top && marker(i, ".git") { repos.push(i); }
        let builds: Vec<_> = BUILDS.iter().filter(|b| !repos.is_empty() && marker(i, b.0)).collect();
        for &k in &n.kids {
            let kid = &t.nodes[k as usize];
            if let Some(b) = builds.iter().find(|b| b.1.contains(&&*kid.name)) {
                // the newest file or folder anywhere in the outermost repository, every .git among them: a package is in use
                // when its neighbours are. No telling when part of it can't be seen, or a .git is a file that points elsewhere
                let whole = &t.nodes[repos[0] as usize];
                let own = |r: &u32| t.nodes[*r as usize].kids.iter().any(|g| { let g = &t.nodes[*g as usize]; &*g.name == ".git" && !g.closed });
                let seen = whole.newest > 0 && !whole.closed && repos.iter().all(own);
                let age = seen.then(|| (at - whole.newest * 1000).max(0));
                add("builds", format!("build:{}", t.path(k)), format!("{} · {}", n.name, kid.name), k, b.2, whole.notes & AWAY == 0 && age.is_some_and(|a| a > STALE), age, repos.iter().map(|r| t.path(*r)).collect());
            } else if !kid.closed && !kid.folded && !kid.name.starts_with('.') && !(i == top && kid.name.eq_ignore_ascii_case("AppData")) { todo.push((k, repos.clone())); }
        }
    }
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.id.cmp(&b.id)));
    out
}

/// `\\?\C:\Users`: no length limit, and the name as it is
fn long(p: &Path) -> PathBuf { format!(r"\\?\{}", p.display()).into() }

/// Is it still what the scan saw? A build folder is one only beside its project's file, and `target` only with what
/// cargo writes in it: Maven and people use that name too.
fn still(p: &Path, home: &Path) -> bool {
    let Ok(rel) = p.strip_prefix(home) else { return false };
    if !p.exists() { return false; }
    CACHES.iter().any(|c| rel == Path::new(c.at)) || rel.parent() == Some(Path::new(PLAYWRIGHT)) && rel.file_name().is_some_and(|n| browser(&n.to_string_lossy()))
        || BUILDS.iter().any(|b| b.1.iter().any(|n| p.ends_with(n)) && p.with_file_name(b.0).is_file())
            && (!p.ends_with("target") || ["CACHEDIR.TAG", ".rustc_info.json"].iter().any(|f| p.join(f).is_file()))
}

/// Something in a cache that its tool didn't put there
fn stranger(p: &Path, home: &Path) -> std::result::Result<(), String> {
    let Some(c) = CACHES.iter().find(|c| p.strip_prefix(home).is_ok_and(|r| r == Path::new(c.at))) else { return Ok(()) };
    let unread = |e: std::io::Error| format!("Hunt couldn't look at everything in it: {e}");
    // of a link, not what it leads to
    if !std::fs::symlink_metadata(p).map_err(unread)?.is_dir() { return Err("It's behind a link, or kept online".into()); }
    for e in std::fs::read_dir(p).map_err(unread)? {
        let name = e.map_err(unread)?.file_name().to_string_lossy().into_owned();
        if !(c.known)(&name) { return Err(format!("{name} in it isn't something Hunt knows, so it may be yours")); }
    }
    Ok(())
}

/// A repository's own settings can name programs for git to run, and one cloned in part has git fetch what's missing.
/// GIT_NO_LAZY_FETCH is new in git 2.44; without it, no protocol is allowed either
const QUIET: [(&str, &str); 5] = [("LC_ALL", "C"), ("GIT_ALLOW_PROTOCOL", "none"), ("GIT_NO_LAZY_FETCH", "1"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0")];

fn git(at: &Path, args: &[&str]) -> std::result::Result<std::process::Command, String> {
    let mut git = std::process::Command::new(crate::util::find_bin("git").ok_or(NO_GIT)?);
    for (k, _) in std::env::vars_os().filter(|v| v.0.to_string_lossy().to_uppercase().starts_with("GIT_")) { git.env_remove(k); }
    git.envs(QUIET).args(["--no-pager", "-c", "core.fsmonitor=false", "-C"]).arg(at).args(args);
    Ok(git)
}

/// What a program says, or an error once the time is up. It and all it started are ended then.
fn within(mut c: std::process::Command, limit: std::time::Duration) -> std::result::Result<std::process::Output, String> {
    use std::os::windows::{io::{AsRawHandle, FromRawHandle, OwnedHandle}, process::CommandExt};
    use windows_sys::Win32::System::{JobObjects::*, Threading::CREATE_NO_WINDOW};
    let failed = |e: std::io::Error| e.to_string();
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() { return Err(failed(std::io::Error::last_os_error())); }
    let job = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut set = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    set.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe { SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const set).cast(), size_of_val(&set) as u32) } == 0 { return Err(failed(std::io::Error::last_os_error())); }
    let mut child = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).creation_flags(CREATE_NO_WINDOW).spawn().map_err(failed)?;
    // ponytail: what it starts before this line isn't in the job. git takes longer than that to start anything
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let e = failed(std::io::Error::last_os_error());
        let _ = child.kill();
        return Err(e);
    }
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(child.wait_with_output()));
    match told.recv_timeout(limit) { Ok(o) => o.map_err(failed), Err(_) => Err(format!("no answer in {} seconds", limit.as_secs())) }
}

/// Some projects keep a build folder in git. Asked right before the move, of every repository it's in; no answer is a no.
fn tracked(p: &Path, home: &Path) -> std::result::Result<(), String> {
    let unsure = |e: String| format!("Hunt couldn't ask git whether it's part of the project: {e}");
    let mut asked = false;
    for repo in p.ancestors().skip(1).take_while(|a| a.starts_with(home)).filter(|a| a.join(".git").exists()) {
        // every name it tracks, compared here: git's own patterns know neither [names] nor Ä and ä. Its settings may put
        // its files elsewhere, so it's told where they are. --sparse: a folder it left out is named as one, `packages/`, also when
        // it's on the disk (the sparse. setting). Else git reads what's in there, and when it can't it may leave those names
        // out and still say all went well
        let out = within(git(repo, &["-c", "sparse.expectFilesOutsideOfPatterns=true", "--work-tree=.", "ls-files", "--sparse", "-z"])?, std::time::Duration::from_secs(30)).map_err(unsure)?;
        let wrong = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || wrong.lines().any(|l| l.starts_with("error:")) { return Err(unsure(wrong.trim().into())); }
        let here = p.strip_prefix(repo).map_err(|e| unsure(e.to_string()))?.to_string_lossy().replace('\\', "/").to_lowercase();
        for name in out.stdout.split(|b| *b == 0).map(|n| String::from_utf8_lossy(n).to_lowercase()) {
            if name.strip_prefix(&here).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) { return Err("Git tracks files in it, so it's part of the project".into()); }
            if name.ends_with('/') && here.starts_with(&name) { return Err(unsure(format!("its sparse checkout leaves {name} out"))); }
        }
        asked = true;
    }
    if asked { Ok(()) } else { Err(unsure("it isn't in a repository any more".into())) }
}

/// Checks it and moves it. The folders above it are held open meanwhile, which keeps anyone from
/// putting something else in their place. What's put in the folder itself after the check moves along
/// as it is: a link goes to the Bin as a link, and what it leads to stays.
pub fn clean(path: &str, home: &Path) -> std::result::Result<(), String> {
    let _held = hold(path, home)?;
    let (p, size) = safe(path, home)?;
    if !still(&p, home) { return Err("It isn't what it was when Hunt scanned it".into()); }
    stranger(&p, home)?;
    if BUILDS.iter().any(|b| b.1.iter().any(|n| p.ends_with(n))) { tracked(&p, home)?; }
    room(&p, size)?;
    recycle(&p)
}

/// Nothing moves into a Bin it would fill past its limit. Microsoft's forums say Windows then deletes the oldest
/// things in it for good, and those are yours. On CI it didn't: it went over the limit and kept them (the test
/// below prints it). Nothing promises that, so Hunt doesn't count on it
fn room(p: &Path, size: u64) -> std::result::Result<(), String> {
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetVolumeNameForVolumeMountPointW};
    use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    let unknown = || "Hunt couldn't tell how much the Recycle Bin can take".to_string();
    let drive = HSTRING::from(p.ancestors().last().unwrap_or(p).as_os_str());
    let mut now = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    unsafe { SHQueryRecycleBinW(&drive, &mut now) }.map_err(|_| unknown())?;
    let mut name = [0u16; 64];
    if unsafe { GetVolumeNameForVolumeMountPointW(drive.as_ptr(), name.as_mut_ptr(), 64) } == 0 { return Err(unknown()); }
    let name = String::from_utf16_lossy(&name);
    let id = name.split_once("Volume").map(|x| x.1.trim_end_matches(['\0', '\\'])).ok_or_else(unknown)?;
    const AT: &str = r"Software\Microsoft\Windows\CurrentVersion";
    let number = |of: HKEY, key: String, name: PCWSTR| {
        let (key, mut n, mut len) = (HSTRING::from(key), 0u32, 4u32);
        (unsafe { RegGetValueW(of, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut n).cast(), &mut len) } == 0).then_some(n as u64)
    };
    let mut total = 0u64;
    if unsafe { GetDiskFreeSpaceExW(drive.as_ptr(), std::ptr::null_mut(), &mut total, std::ptr::null_mut()) } == 0 { return Err(unknown()); }
    // not written down until the Bin is first used or set: Windows then gives it 5% of the drive or more
    let own = number(HKEY_CURRENT_USER, format!(r"{AT}\Explorer\BitBucket\Volume\{id}"), windows::core::w!("MaxCapacity")).map_or(total / 20, |mb| mb << 20);
    // "Maximum allowed Recycle Bin size", a policy: a percentage of the drive
    let most = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().filter_map(|k| number(k, format!(r"{AT}\Policies\Explorer"), windows::core::w!("RecycleBinSize")))
        .map(|percent| total / 100 * percent).fold(own, u64::min);
    if now.i64Size as u64 + size > most { return Err("The Recycle Bin has no room for it, and Windows might delete older things in it for good. Empty the Recycle Bin first".into()); }
    Ok(())
}

fn hold(path: &str, home: &Path) -> std::result::Result<Vec<std::fs::File>, String> {
    let (p, home) = (PathBuf::from(path.replace('/', "\\")), PathBuf::from(home.to_string_lossy().replace('/', "\\")));
    p.ancestors().skip(1).take_while(|a| a.starts_with(&home)).map(|a| {
        // shared for reading and writing, not for renaming or deleting; a link is opened itself
        std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(long(a))
            .map_err(|e| format!("Hunt couldn't hold {} still: {e}", a.display()))
    }).collect()
}

/// The one check before anything moves: a folder inside your profile, reached and filled without a
/// single junction, symlink, mounted drive or file kept online. When in doubt it says no.
/// Says where it is and how much is in it.
pub fn safe(path: &str, home: &Path) -> std::result::Result<(PathBuf, u64), String> {
    let p = PathBuf::from(path.replace('/', "\\"));
    let home = PathBuf::from(home.to_string_lossy().replace('/', "\\"));
    if path.chars().any(|c| c.is_control()) || p.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir)) { return Err("Not a plain path".into()); }
    // Windows' own dialogs and file operations drop a dot or space at the end of a name, and that's another folder
    if p.components().any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().ends_with(['.', ' ']))) { return Err("Not a plain path".into()); }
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
    let (mut todo, mut size) = (vec![long(&p)], 0);
    while let Some(d) = todo.pop() {
        let unread = |e: std::io::Error| format!("Hunt couldn't look at everything in it: {e}");
        for e in std::fs::read_dir(&d).map_err(unread)? {
            let e = e.map_err(unread)?;
            let m = e.metadata().map_err(unread)?; // of the entry itself, never of what it leads to
            if m.file_attributes() & LEADS_AWAY != 0 { return Err(format!("{} in it is a link, or kept online", e.file_name().to_string_lossy())); }
            if [".git", ".hg", ".svn", ".jj"].iter().any(|n| e.file_name().eq_ignore_ascii_case(n)) { return Err(format!("{OWN_GIT}: {}", d.strip_prefix(long(&p)).unwrap_or(&d).display())); }
            if m.is_dir() { todo.push(e.path()); } else { size += m.len(); }
        }
    }
    Ok((p, size))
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
        // Windows' own words for these are "Operation aborted", or none
        .map_err(|e| if e.code() == E_ABORT { "The Recycle Bin can't take it: it's turned off, missing or too small, and Windows would delete it for good".into() }
            else { format!("Windows didn't move it to the Recycle Bin. A program may be using it ({:#010x})", e.code().0) })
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
        for x in ["AppData/Local/npm-cache/_cacache/content-v2/a", "AppData/Local/npm-cache/_npx/1/memory.jsonl", "AppData/Local/pip/Cache/http-v2/a", "AppData/Local/ms-playwright/chromium-1200/a", "AppData/Local/ms-playwright/mcp-chrome-1a2b/a", "AppData/Local/ms-playwright/mcp-chrome-12/a", "AppData/Local/ms-playwright/daemon/a", "AppData/Local/Google/Chrome/User Data/Default/History", "Documents/film.mov",
            // no repository, a program's own, or no package.json beside it
            "loose/node_modules/a", ".vscode/extensions/x/node_modules/a", "AppData/Roaming/npm/node_modules/a", "code/app/target/a", "code/other/node_modules/a",
            "code/app/node_modules/a", "code/tool/target/debug/a", "code/app/packages/web/node_modules/a"] { big(f.home.join(x)); }
        for x in ["loose", ".vscode/extensions/x", "AppData/Roaming/npm", "code/app", "code/app/packages/web"] { fs::write(f.home.join(x).join("package.json"), "{}").unwrap(); }
        fs::write(f.home.join("code/tool/Cargo.toml"), "").unwrap();
        for x in ["code/app/.git", "code/tool/.git", "code/other/.git", ".vscode/extensions/x/.git", "AppData/.git", ".git"] { fs::create_dir(f.home.join(x)).unwrap(); }
        fs::create_dir_all(f.home.join("AppData/Local/Yarn/Cache/v6")).unwrap(); // too small to list
        let home = slashes(&f.home);
        let t = walk(&home, &[], &Progress::default());
        let list = |now| { let mut v: Vec<_> = findings(&t, &home, now).into_iter().map(|i| (i.id.replace(&home, "~"), i.pick)).collect(); v.sort(); v };
        let want = |old| vec![("AppData/Local/ms-playwright/chromium-1200".into(), false), ("AppData/Local/npm-cache/_cacache".into(), true), ("AppData/Local/pip/Cache".into(), true),
            ("build:~/code/app/node_modules".to_string(), old), ("build:~/code/app/packages/web/node_modules".into(), old), ("build:~/code/tool/target".into(), old)];
        let now = crate::util::now_ms();
        assert_eq!(list(now), want(false), "what you work on isn't picked for you");
        assert_eq!(list(now + STALE + 60_000), want(true));
        assert!(findings(&t, "/Users/nobody", now).is_empty());
    }

    /// A project with real git in it, everything in it as old as `days`
    fn project(f: &Fixture, name: &str) -> PathBuf {
        let p = f.home.join(name);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("package.json"), "{}").unwrap();
        run_git(&p, &["init", "-q"]);
        p
    }
    fn run_git(at: &Path, args: &[&str]) {
        let o = std::process::Command::new("git").arg("-C").arg(at).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }
    /// Every file and folder under it, last changed this many days ago
    fn age(p: &Path, days: u64) {
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        if p.is_dir() { for e in fs::read_dir(p).unwrap() { age(&e.unwrap().path(), days); } }
        let f = fs::OpenOptions::new().access_mode(0x100).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(p).unwrap(); // FILE_WRITE_ATTRIBUTES
        f.set_modified(at).unwrap();
    }
    fn scanned(f: &Fixture) -> (Tree, String) { let h = slashes(&f.home); (walk(&h, &[], &Progress::default()), h) }

    #[test]
    fn a_cache_with_something_unknown_in_it_stays() {
        let f = fixture();
        let known = [("npm-cache/_cacache", "content-v2 index-v5 tmp"), ("Yarn/Cache/v6", "npm-@babel-core-7.0.0-abc-integrity .tmp"), ("pip/Cache", "http http-v2 wheels selfcheck"),
            ("NuGet/v3-cache", "670c1461c29885f9aa22c281d8b7da90845b38e4$ps_api.nuget.org_v3_index.json"), ("go-build", "00 a7 ff size.txt"), ("node-gyp/Cache", "20.11.0 23.0.0-nightly2024"),
            ("electron/Cache", "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9"), ("Cypress/Cache", "13.6.0")];
        let mut all: Vec<_> = known.map(|(at, kids)| (format!("AppData/Local/{at}"), kids)).into();
        all.push((".cargo/registry/cache".into(), "index.crates.io-1949cf8c6b5b557f github.com-1ecc6299db9ec823"));
        assert_eq!(all.len(), CACHES.len());
        for (at, kids) in all {
            let p = f.home.join(&at);
            for k in kids.split(' ') { fs::create_dir_all(p.join(k)).unwrap(); }
            assert!(still(&p, &f.home), "{at}");
            assert_eq!(stranger(&p, &f.home), Ok(()), "{at}");
            for mine in ["fuzz", "memory.jsonl", "mcp-chrome-1a2b", "notes"] {
                fs::write(p.join(mine), "x").unwrap();
                assert!(stranger(&p, &f.home).unwrap_err().contains(mine), "{at}");
                assert!(clean(&slashes(&p), &f.home).unwrap_err().contains(mine), "{at}");
                fs::remove_file(p.join(mine)).unwrap();
            }
        }
        for (name, is) in [("chromium-1200", true), ("chromium_headless_shell-1200", true), ("firefox_beta-1500", true), ("winldd-1007", true), ("daemon", false), ("mcp-chrome-12", false), ("chromium", false), ("chromium-mine", false), (".links", false)] {
            fs::create_dir_all(f.home.join(PLAYWRIGHT).join(name)).unwrap();
            assert_eq!(still(&f.home.join(PLAYWRIGHT).join(name), &f.home), is, "{name}");
        }
    }

    /// A file saved in place in another package leaves every folder's time as it was
    #[test]
    fn a_repository_in_use_is_not_picked() {
        let f = fixture();
        let repo = project(&f, "mono");
        big(repo.join("packages/web/node_modules/a"));
        big(repo.join("packages/web/node_modules/b"));
        fs::write(repo.join("packages/web/package.json"), "{}").unwrap();
        fs::create_dir_all(repo.join("packages/api/src")).unwrap();
        fs::write(repo.join("packages/api/src/main.js"), "1").unwrap();
        let old = || { run_git(&repo, &["add", "packages/api"]); age(&repo, 40); };
        let picked = || {
            let (t, h) = scanned(&f);
            let now = crate::util::now_ms();
            let mut v = findings(&t, &h, now);
            assert!(v.iter_mut().all(|i| i.look("", &f.home, now)));
            v.iter().map(|i| (i.picked(), i.age.is_some_and(|a| a > STALE))).collect::<Vec<_>>()
        };
        old();
        assert_eq!(picked(), [(true, true)]);
        // written into the same file: no folder's time changes
        std::io::Write::write_all(&mut fs::OpenOptions::new().write(true).open(repo.join("packages/api/src/main.js")).unwrap(), b"2").unwrap();
        assert_eq!(picked(), [(false, false)]);
        old();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
        assert_eq!(picked(), [(false, false)]);
        // used since a scan from before
        old();
        let (t, h) = scanned(&f);
        fs::write(repo.join(".git/index"), fs::read(repo.join(".git/index")).unwrap()).unwrap();
        let now = crate::util::now_ms();
        let mut v = findings(&t, &h, now);
        assert!(v[0].picked() && v[0].look("", &f.home, now) && !v[0].picked());
        // a worktree's .git is a file: what git did there is written elsewhere
        fs::rename(repo.join(".git"), f.root.join("real.git")).unwrap();
        fs::write(repo.join(".git"), "gitdir: elsewhere").unwrap();
        age(&repo, 40);
        assert_eq!(picked(), [(false, false)]);
    }

    /// As pnpm and npm's workspaces make them: junctions in node_modules
    #[test]
    fn a_build_folder_with_links_is_blocked_from_the_start() {
        let f = fixture();
        for name in ["pnpm", "plain"] { big(project(&f, name).join("node_modules/dep/a")); }
        fs::write(f.home.join("pnpm/node_modules/dep/b"), "x").unwrap();
        fs::create_dir_all(f.home.join("pnpm/node_modules/deep")).unwrap();
        assert!(cmd(&format!("mklink /J \"{}\" \"{}\"", f.home.join("pnpm\\node_modules\\deep\\link").display(), f.root.join("outside").display())));
        age(&f.home.join("plain"), 40);
        let (t, h) = scanned(&f);
        let saved = f.root.join("map");
        t.save(&saved, [0; 3]).unwrap();
        for t in [t, Tree::load(&saved).unwrap().0] {
            let mut v: Vec<_> = findings(&t, &h, crate::util::now_ms() + STALE * 2).into_iter().map(|i| (i.title.clone(), i.picked(), i.blocked.is_some())).collect();
            v.sort();
            assert_eq!(v, [("plain · node_modules".into(), true, false), ("pnpm · node_modules".to_string(), false, true)]);
        }
    }

    fn mono(f: &Fixture) -> (PathBuf, PathBuf) {
        let outer = project(f, "outer");
        let p = project(f, "outer/inner").join("node_modules");
        big(p.join("a"));
        run_git(&outer, &["add", "package.json"]);
        run_git(&outer.join("inner"), &["add", "package.json"]);
        age(&outer, 40);
        (outer, p)
    }

    #[test]
    fn every_repository_on_the_way_down_counts() {
        let f = fixture();
        let (outer, p) = mono(&f);
        let now = crate::util::now_ms();
        let picked = |t: &Tree, h: &str| { let mut v = findings(t, h, now); assert_eq!(v.len(), 1); assert!(v[0].look("", &f.home, now)); v[0].picked() };
        let (t, h) = scanned(&f);
        assert!(picked(&t, &h));
        for r in [&outer, &outer.join("inner")] {
            fs::write(r.join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
            assert!(!picked(&t, &h), "{} was used since", r.display());
            age(&outer, 40);
            assert!(picked(&t, &h));
        }
        // a submodule's .git is a file
        fs::rename(outer.join("inner/.git"), f.root.join("real.git")).unwrap();
        fs::write(outer.join("inner/.git"), "gitdir: elsewhere").unwrap();
        age(&outer, 40);
        let (t, h) = scanned(&f);
        assert!(!findings(&t, &h, now)[0].picked() && !picked(&t, &h));
        // and what the outer one tracks stays, though the inner one knows nothing of it
        fs::remove_file(outer.join("inner/.git")).unwrap();
        run_git(&outer, &["add", "-f", "inner/node_modules/a"]);
        run_git(&outer.join("inner"), &["init", "-q"]);
        assert!(tracked(&p, &f.home).unwrap_err().contains("Git tracks"));
        run_git(&outer, &["rm", "-q", "--cached", "inner/node_modules/a"]);
        assert_eq!(tracked(&p, &f.home), Ok(()));
        run_git(&outer.join("inner"), &["add", "-f", "node_modules/a"]);
        assert!(tracked(&p, &f.home).unwrap_err().contains("Git tracks"));
    }

    #[test]
    fn a_checkout_in_a_build_folder_stays() {
        let f = fixture();
        for (name, build, inside) in [("web", "node_modules", "mylib"), ("tool", "target", "deep/mine")] {
            let p = project(&f, name).join(build);
            fs::write(p.with_file_name("Cargo.toml"), "").unwrap();
            big(p.join("a"));
            fs::write(p.join("CACHEDIR.TAG"), "").unwrap();
            fs::create_dir_all(p.join(inside).join("src")).unwrap();
            let (t, h) = scanned(&f);
            assert!(findings(&t, &h, 0).iter().any(|i| slashes(&p) == i.path && i.blocked.is_none()), "{name}");
            run_git(&p.join(inside), &["init", "-q"]);
            let (t, h) = scanned(&f);
            assert!(findings(&t, &h, 0).iter().any(|i| slashes(&p) == i.path && i.blocked.as_deref() == Some(OWN_GIT)), "{name}");
            assert!(clean(&slashes(&p), &f.home).unwrap_err().contains("git repository of its own"));
            assert!(p.join("a").exists());
        }
    }

    /// Tracked as Packages/web and [old] Ä, whatever the disk calls them now and whatever the caller's own settings say
    #[test]
    fn tracked_is_found_by_any_spelling() {
        let f = PathBuf::from(std::env::var("HUNT_GIT_TEST").unwrap_or_default());
        if !f.as_os_str().is_empty() {
            let said = |p: &str| tracked(&f.join(p), &f).err().unwrap_or("untracked".into());
            for p in ["app/packages/web/node_modules", "app/[old] ä/node_modules"] { assert!(said(p).contains("Git tracks"), "{p}: {}", said(p)); }
            for p in ["app/o/node_modules", "app/packages/we/node_modules"] { assert_eq!(said(p), "untracked", "{p}"); }
            return;
        }
        let f = fixture();
        let p = project(&f, "app");
        for d in ["Packages/web", "[old] Ä", "o", "Packages/we"] { fs::create_dir_all(p.join(d).join("node_modules")).unwrap(); fs::write(p.join(d).join("node_modules/a"), "x").unwrap(); }
        run_git(&p, &["--literal-pathspecs", "add", "-f", "Packages/web/node_modules/a", "[old] Ä/node_modules/a"]);
        for (a, b) in [("Packages", "packages"), ("[old] Ä", "[old] ä")] { fs::rename(p.join(a), p.join("between")).unwrap(); fs::rename(p.join("between"), p.join(b)).unwrap(); }
        for (k, v) in [("GIT_LITERAL_PATHSPECS", "1"), ("GIT_DIR", "C:/nowhere"), ("GIT_INDEX_FILE", "C:/nowhere/index")] {
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "sources::storage::clean::tests::tracked_is_found_by_any_spelling", "--nocapture"])
                .env("HUNT_GIT_TEST", &f.home).env(k, v).output().unwrap();
            let s = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success() && s.contains("1 passed"), "{k}: {s}");
        }
    }

    /// A partial clone whose index leaves a folder out: listing it has git fetch, through the program its settings name
    #[test]
    fn git_runs_nothing_a_repository_names() {
        let f = fixture();
        let partial = |name: &str| {
            let p = project(&f, name);
            for d in ["a", "packages/web"] { fs::create_dir_all(p.join(d)).unwrap(); fs::write(p.join(d).join("x"), d).unwrap(); }
            fs::create_dir(p.join("node_modules")).unwrap();
            run_git(&p, &["add", "a", "packages", "package.json"]);
            run_git(&p, &["commit", "-qm", "x"]);
            run_git(&p, &["sparse-checkout", "set", "--cone", "--sparse-index", "a"]);
            let tree = std::process::Command::new("git").arg("-C").arg(&p).args(["rev-parse", "HEAD:packages"]).output().unwrap().stdout;
            let tree = String::from_utf8(tree).unwrap();
            let gone = p.join(".git/objects").join(&tree[..2]).join(tree[2..].trim());
            assert!(cmd(&format!("del /f /a \"{}\"", slashes(&gone).replace('/', "\\"))) && !gone.exists());
            let ran = f.root.join(format!("{name}-ran"));
            for (k, v) in [("extensions.partialClone", "origin"), ("remote.origin.url", "ssh://nowhere.invalid/x"), ("remote.origin.promisor", "true"), ("remote.origin.partialclonefilter", "tree:0"),
                ("core.repositoryformatversion", "1"), ("core.sshCommand", &format!("touch '{}' #", slashes(&ran)))] { run_git(&p, &["config", k, v]); }
            (p, ran)
        };
        // git left to itself does run it, or this test shows nothing. In a repository of its own: it may still be at it later
        let (p, ran) = partial("left-to-itself");
        let plain = std::process::Command::new("git").arg("-C").arg(&p).args(["ls-files"]).output().unwrap();
        assert!(ran.exists(), "{}", String::from_utf8_lossy(&plain.stderr));
        let (p, ran) = partial("app");
        // as a git without GIT_NO_LAZY_FETCH, or one that reads the folder for another reason
        for left_out in ["GIT_NO_LAZY_FETCH", ""] {
            let mut c = git(&p, &["ls-files"]).unwrap();
            if !left_out.is_empty() { c.env_remove(left_out); }
            let o = within(c, std::time::Duration::from_secs(30)).unwrap();
            assert!(!ran.exists(), "without {left_out}: {}", String::from_utf8_lossy(&o.stderr));
        }
        assert_eq!(tracked(&p.join("node_modules"), &f.home), Ok(()));
        // on the disk again, in the folder git left out: what it tracks there can't be told
        fs::create_dir_all(p.join("Packages/web/node_modules")).unwrap();
        assert!(tracked(&p.join("Packages/web/node_modules"), &f.home).unwrap_err().contains("leaves packages/ out"));
        assert!(!ran.exists());
    }

    #[test]
    fn git_that_does_not_answer_is_ended_with_what_it_started() {
        let f = fixture();
        let p = project(&f, "app");
        let (began, late) = (f.root.join("began"), f.root.join("late"));
        let alias = format!("alias.stall=!touch '{}'; sleep 5; touch '{}'", slashes(&began), slashes(&late));
        let from = std::time::Instant::now();
        let said = within(git(&p, &["-c", &alias, "stall"]).unwrap(), std::time::Duration::from_secs(3)).unwrap_err();
        assert!(said.contains("no answer in 3 seconds") && from.elapsed().as_secs() < 5, "{said}");
        assert!(began.exists(), "it did start");
        std::thread::sleep(std::time::Duration::from_secs(5));
        assert!(!late.exists(), "what it started ran on");
    }

    /// In a process of its own, whose PATH has no git
    #[test]
    fn without_git_a_build_folder_is_blocked() {
        if let Ok(home) = std::env::var("HUNT_NO_GIT_TEST") {
            let home = PathBuf::from(home);
            let h = slashes(&home);
            let mut v = findings(&walk(&h, &[], &Progress::default()), &h, 0);
            assert!(v.len() == 1 && v[0].blocked.is_none() && v[0].look("", &home, 0));
            assert_eq!(v[0].blocked.as_deref(), Some(NO_GIT));
            assert!(clean(&v[0].path, &home).unwrap_err().contains("git isn't installed"));
            return;
        }
        let f = fixture();
        big(project(&f, "app").join("node_modules/a"));
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "sources::storage::clean::tests::without_git_a_build_folder_is_blocked", "--nocapture"])
            .env("HUNT_NO_GIT_TEST", &f.home).env("PATH", format!(r"{}\System32", std::env::var("SystemRoot").unwrap())).output().unwrap();
        let s = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() && s.contains("1 passed"), "{s}");
    }

    #[test]
    fn only_cargos_own_target_and_nothing_git_tracks() {
        let f = fixture();
        let p = project(&f, "app");
        fs::write(p.join("Cargo.toml"), "").unwrap();
        for d in ["target", "node_modules"] { fs::create_dir(p.join(d)).unwrap(); fs::write(p.join(d).join("a"), "x").unwrap(); }
        assert!(!still(&p.join("target"), &f.home), "cargo wrote nothing in it");
        assert!(clean(&slashes(&p.join("target")), &f.home).is_err());
        for tag in ["CACHEDIR.TAG", ".rustc_info.json"] {
            fs::write(p.join("target").join(tag), "").unwrap();
            assert!(still(&p.join("target"), &f.home), "{tag}");
            fs::remove_file(p.join("target").join(tag)).unwrap();
        }
        assert_eq!(tracked(&p.join("node_modules"), &f.home), Ok(()));
        run_git(&p, &["add", "-f", "node_modules/a"]);
        assert!(clean(&slashes(&p.join("node_modules")), &f.home).unwrap_err().contains("Git tracks"));
        fs::rename(p.join(".git"), p.join("git")).unwrap();
        assert!(clean(&slashes(&p.join("node_modules")), &f.home).unwrap_err().contains("couldn't ask git"));
        assert!(p.join("node_modules/a").exists());
    }

    #[test]
    fn anything_that_leads_away_is_refused() {
        let f = fixture();
        let ok = |p: &str| safe(&slashes(&f.home.join(p)), &f.home);
        let no = |p: &str, why: &str| { let e = ok(p).unwrap_err(); assert!(e.contains(why), "{p}: {e}"); };
        for d in ["good/deep", "junction-in", "link-in", "file-link-in", "offline-in"] { fs::create_dir_all(f.home.join(d)).unwrap(); fs::write(f.home.join(d).join("a"), "x").unwrap(); }
        assert_eq!(ok("good").unwrap(), (f.home.join("good"), 1));
        no("nothing", "gone");
        no("good/deep/a", "link"); // a file
        no("good/../good", "plain path");
        // the shell would take these for `good`
        for name in ["good.", "good "] { fs::create_dir_all(long(&f.home.join(name)).join("deep")).unwrap(); no(name, "plain path"); no(&format!("{name}/deep"), "plain path"); fs::remove_dir_all(long(&f.home.join(name))).unwrap(); }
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
        crate::sys::no_backup_right();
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

    /// Something else put in its place after the check: what's above can't be swapped, and a link moves as a link
    #[test]
    fn a_swap_after_the_check_leads_nowhere() {
        let f = fixture();
        let (p, out) = (f.home.join(r"code\app\node_modules"), f.root.join("outside"));
        fs::create_dir_all(&p).unwrap();
        let link = |at: &Path| assert!(cmd(&format!("mklink /J \"{}\" \"{}\"", at.display(), out.display())));
        let held = hold(&slashes(&p), &f.home).unwrap();
        safe(&slashes(&p), &f.home).unwrap();
        for up in ["code/app", "code", ""] { let up = f.home.join(up); assert!(fs::rename(&up, f.root.join("elsewhere")).is_err(), "{}", up.display()); }
        if std::env::var_os("CI").is_some() {
            fs::write(p.join("a"), "x").unwrap();
            link(&p.join("in"));
            recycle(&p).unwrap();
            link(&p);
            let _ = recycle(&p);
        }
        drop(held);
        fs::rename(f.home.join("code"), f.home.join("moved")).unwrap(); // it was the holding that stopped it
        assert_eq!(fs::read_to_string(out.join("keep")).unwrap(), "untouched");
    }

    /// Every file under it with its size, or nothing if it isn't there
    fn all(d: &Path) -> Vec<(String, u64)> {
        let (mut out, mut todo) = (vec![], vec![long(d)]);
        while let Some(x) = todo.pop() { for e in fs::read_dir(x).into_iter().flatten().flatten() {
            let m = e.metadata().unwrap();
            if m.is_dir() { todo.push(e.path()) } else { out.push((e.path().strip_prefix(long(d)).unwrap().to_string_lossy().into_owned(), m.len())) }
        } }
        out.sort();
        out
    }
    /// The folder in this drive's Bin that holds a file of this name at its top
    fn in_bin(mark: &str) -> Option<PathBuf> {
        fs::read_dir(r"C:\$Recycle.Bin").unwrap().flatten().flat_map(|u| fs::read_dir(u.path()).into_iter().flatten().flatten()).map(|e| e.path()).find(|p| p.join(mark).is_file())
    }
    const CHILD: &str = "sources::storage::clean::tests::it_goes_to_the_bin_whole_or_stays";

    /// Only on CI: the Recycle Bin is the real one, and its settings change. Each move is a process of its own, which reads them afresh.
    #[test]
    fn it_goes_to_the_bin_whole_or_stays() {
        if let Some(p) = std::env::var_os("HUNT_BIN_TEST") { println!("said: {:?}", recycle(Path::new(&p))); return; }
        if std::env::var_os("CI").is_none() { return; }
        let f = fixture();
        // names of this run only: what an earlier one moved is still in the Bin
        let run = crate::util::now_ms();
        let in_bin = |name: &str| in_bin(&format!("{name}-{run}"));
        let make = |name: &str| { let p = f.home.join(name).join("npm-cache"); fs::create_dir_all(p.join("deep")).unwrap(); fs::write(p.join(format!("{name}-{run}")), name).unwrap(); fs::write(p.join("deep/a"), vec![1u8; 21 << 20]).unwrap(); p };
        let bin = |p: &Path| { let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", CHILD, "--nocapture"]).env("HUNT_BIN_TEST", p).output().unwrap();
            let s = String::from_utf8_lossy(&o.stdout).into_owned(); s.split_once("said: ").unwrap_or_else(|| panic!("{s}")).1.lines().next().unwrap().to_string() };
        // whole in one place, and it said which
        let whole = |name: &str, p: &Path, before: &[(String, u64)], said: &str| {
            println!("{name}: {said}");
            let binned = in_bin(name);
            let (here, there) = (all(p), binned.as_deref().map(all).unwrap_or_default());
            if said == "Ok(())" { assert!(here.is_empty() && !p.exists() && there == before, "{name}: {here:?} {there:?}"); } else { assert!(there.is_empty() && here == before, "{name}: {here:?} {there:?}"); }
        };

        let id = String::from_utf8_lossy(&std::process::Command::new("mountvol").args(["C:", "/L"]).output().unwrap().stdout).trim().trim_start_matches(r"\\?\Volume").trim_end_matches('\\').to_string();
        assert!(id.starts_with('{'), "{id}");
        const EXPLORER: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion";
        let volume = format!(r"{EXPLORER}\Explorer\BitBucket\Volume\{id}");

        let p = make("plain");
        let before = all(&p);
        // a program has a file of it open for itself
        let open = fs::OpenOptions::new().read(true).share_mode(0).open(p.join("deep/a")).unwrap();
        let said = bin(&p);
        whole("plain", &p, &before, &said);
        assert!(said.starts_with("Err"), "{said}");
        drop(open);
        let said = bin(&p);
        whole("plain", &p, &before, &said);
        assert_eq!(said, "Ok(())");
        println!("the Bin's size is written down after its first use: {}", cmd(&format!("reg query \"{volume}\" /v MaxCapacity")));
        room(&p, 1).unwrap();
        assert!(bin(&p).starts_with("Err"), "it's gone");

        // written to all the while, by a program that lets others move its files
        for n in 0..4 {
            let name = format!("busy{n}");
            let p = make(&name);
            let (stop, at) = (Arc::new(Mutex::new(false)), p.join("deep"));
            let writer = std::thread::spawn({ let stop = stop.clone(); move || { let mut i = 0; while !*stop.lock().unwrap() && fs::write(at.join(format!("w{i}")), "x").is_ok() { i += 1; } i } });
            let said = bin(&p);
            *stop.lock().unwrap() = true;
            let wrote = writer.join().unwrap();
            println!("{name}: {said}, {wrote} written");
            let (here, there) = (all(&p), in_bin(&name).map(|b| all(&b)).unwrap_or_default());
            let (full, empty) = if said == "Ok(())" { (&there, &here) } else { (&here, &there) };
            assert!(wrote > 0 && empty.is_empty(), "{name}: {said}, {} and {}", here.len(), there.len());
            assert!(full.contains(&("deep\\a".into(), 21 << 20)) && (0..wrote).all(|i| full.iter().any(|f| f.0 == format!("deep\\w{i}"))), "{name}: {said}, {} of {wrote}", full.len());
        }

        // paths past 260 characters: inside it, and its own
        let p = make("long");
        let far = (0..8).fold(long(&p), |d, _| d.join("d".repeat(60)));
        fs::create_dir_all(&far).unwrap();
        fs::write(far.join("end"), "far").unwrap();
        let before = all(&p);
        whole("long", &p, &before, &bin(&p));
        let p = (0..5).fold(f.home.clone(), |d, _| d.join("e".repeat(60)));
        fs::create_dir_all(long(&p)).unwrap();
        fs::write(long(&p).join(format!("own-{run}")), "x").unwrap();
        let before = all(&p);
        whole("own", &p, &before, &bin(&p));

        // a place without a Bin
        let p = make("share");
        let before = all(&p);
        let said = bin(Path::new(&p.to_string_lossy().replacen("C:", r"\\localhost\C$", 1)));
        whole("share", &p, &before, &said);
        assert!(said.starts_with("Err"), "{said}");

        // the Bin turned off for this drive, turned off by a policy, and too small
        let saved = f.root.join("volume.reg");
        let had = cmd(&format!("reg export \"{volume}\" \"{}\"", saved.display()));
        let mut said = vec![];
        for (name, key, set) in [("off", volume.clone(), vec![("NukeOnDelete", 1), ("MaxCapacity", 50_000)]), ("policy", format!(r"{EXPLORER}\Policies\Explorer"), vec![("NoRecycleFiles", 1)]), ("small", volume.clone(), vec![("NukeOnDelete", 0), ("MaxCapacity", 5)])] {
            let p = make(name);
            let before = all(&p);
            for (v, n) in &set { assert!(cmd(&format!("reg add \"{key}\" /v {v} /t REG_DWORD /d {n} /f"))); }
            said.push((name, p.clone(), before, bin(&p)));
            for (v, _) in &set { assert!(cmd(&format!("reg delete \"{key}\" /v {v} /f"))); }
        }
        // a policy that gives it a share of the drive, smaller than its own setting
        let p = make("share of it");
        let drive = (crate::sys::disk("/").unwrap().0 * 1048576.0) as u64;
        let policy = format!(r"{EXPLORER}\Policies\Explorer");
        let big = drive / 50;
        room(&p, big).unwrap();
        assert!(cmd(&format!("reg add \"{policy}\" /v RecycleBinSize /t REG_DWORD /d 1 /f")));
        let limited = room(&p, big);
        assert!(cmd(&format!("reg delete \"{policy}\" /v RecycleBinSize /f")));
        assert!(limited.is_err_and(|e| e.contains("no room")));

        // a Bin with a limit, and too much in it already: Hunt says so. What Windows does by itself is printed, not relied on
        let p = make("full");
        assert!(cmd(&format!("reg add \"{volume}\" /v MaxCapacity /t REG_DWORD /d 50 /f")));
        let full = room(&p, 21 << 20);
        let there = in_bin("plain").is_some();
        let more: Vec<_> = ["full", "full2", "full3"].iter().map(|n| bin(&if *n == "full" { p.clone() } else { make(n) })).collect();
        std::thread::sleep(std::time::Duration::from_secs(10));
        println!("full: {full:?}; without Hunt's check {more:?}, and 10 s later the Bin still has {:?}", ["plain", "long", "full", "full2", "full3"].iter().filter(|n| in_bin(n).is_some()).collect::<Vec<_>>());
        assert!(cmd(&format!("reg delete \"{volume}\" /v MaxCapacity /f")));
        if had { assert!(cmd(&format!("reg import \"{}\"", saved.display()))); }
        assert!(there && full.is_err_and(|e| e.contains("no room")));
        for (name, p, before, said) in said { whole(name, &p, &before, &said); assert!(said.contains("delete it for good"), "{name}: {said}"); }
    }
}
