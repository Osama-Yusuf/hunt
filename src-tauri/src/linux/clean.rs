//! What Storage may clean on Linux, and the only code that does it. Everything goes to your Trash whole,
//! where a file manager can put it back, or stays where it is: nothing here deletes.
//!
//! The list is an allow-list written for Linux: package caches at their usual places, and build folders
//! of your own projects. A path from the page is never used, only an entry of that list.
#[path = "../other/clean.rs"]
mod shared;
use shared::*;
pub use shared::{Item, findings};
use crate::walk::{holds, mounts};
use std::ffi::{CString, OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

/// Caches their tool fills again by itself: name, folder in your home, what happens next.
/// uv isn't here: it runs programs from its cache, and keeps a .git in it
const CACHES: [Cache; 8] = [
    // beside it is _npx: programs run from there may keep their files in it
    Cache { title: "npm cache", at: ".npm/_cacache", after: "npm downloads packages again when a project needs them", pick: true,
        known: |n| ["content-v2", "index-v5", "tmp", "_lastverified"].contains(&n) },
    Cache { title: "Yarn cache", at: ".cache/yarn/v6", after: "Yarn downloads packages again when a project needs them", pick: true, known: |n| n == ".tmp" || n.starts_with("npm-") },
    Cache { title: "pip cache", at: ".cache/pip", after: "pip downloads packages again when it installs them", pick: true,
        known: |n| ["http", "http-v2", "wheels", "selfcheck", "selfcheck.json", "CACHEDIR.TAG"].contains(&n) },
    // a `fuzz` folder is what days of fuzzing found: go clean -cache leaves it too
    Cache { title: "Go build cache", at: ".cache/go-build", after: "The next Go build compiles everything once", pick: true,
        known: |n| n.len() == 2 && hex(n, 2) || ["README", "trim.txt", "testexpire.txt", "size.txt"].contains(&n) },
    Cache { title: "Cargo download cache", at: ".cargo/registry/cache", after: "Cargo downloads crates again when a build needs them", pick: true,
        known: |n| n.rsplit_once('-').is_some_and(|(_, h)| h.len() == 16 && hex(h, 16)) },
    Cache { title: "node-gyp cache", at: ".cache/node-gyp", after: "node-gyp downloads Node's headers again", pick: true, known: version },
    Cache { title: "Electron download cache", at: ".cache/electron", after: "Electron is downloaded again on the next install", pick: true,
        known: |n| n.len() == 64 && hex(n, 64) || n.starts_with("electron-v") && n.ends_with(".zip") || n.starts_with("SHASUMS256.txt") },
    // offered, not picked: big downloads your tests stop without
    Cache { title: "Cypress", at: ".cache/Cypress", after: "npx cypress install downloads it again", pick: false, known: version },
];
const PLAYWRIGHT: &str = ".cache/ms-playwright";
/// where programs keep their files in your home, beside the names with a dot
const APART: &str = "snap";
const LINKED: &str = "It's behind a link";
const LINKS: &str = "Part of it can't be read, or is on another disk";
const MOUNTED: &str = "Another disk or folder is mounted on it, in it or above it";
const NOT_YOURS: &str = "It isn't yours, or something in it isn't";
const CHANGED: &str = "It isn't what it was when Hunt scanned it";

/// What a program says, or an error once the time is up. It and all it started are ended then.
fn within(mut c: std::process::Command, limit: std::time::Duration) -> Result<std::process::Output, String> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).spawn().map_err(|e| e.to_string())?;
    let group = child.id() as i32;
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(child.wait_with_output()));
    match told.recv_timeout(limit) {
        Ok(o) => o.map_err(|e| e.to_string()),
        Err(_) => { unsafe { libc::kill(-group, libc::SIGKILL) }; Err(format!("no answer in {} seconds", limit.as_secs())) }
    }
}

// ── folders held open: what was checked is what moves, whatever its path leads to by then ──
/// A name in a folder that's held open
fn at(dir: &File, name: impl AsRef<Path>) -> PathBuf { PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(name) }
/// A folder in it, never through a link
fn open(dir: &File, name: &OsStr) -> Result<File, String> { folder(&at(dir, name)) }
fn folder(p: &Path) -> Result<File, String> {
    OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW).open(p).map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) => "It's gone".into(),
        Some(libc::ENOTDIR | libc::ELOOP) => LINKED.into(),
        _ => unread(e),
    })
}
fn unread(e: Error) -> String { format!("Hunt couldn't look at everything in it: {e}") }
type Id = (u64, u64);
/// Which file or folder it is, of a link the link itself
fn id(p: &Path) -> Option<Id> { p.symlink_metadata().ok().map(|m| (m.dev(), m.ino())) }

struct Held { up: File, it: File, id: Id, name: OsString }
impl Held {
    fn new(p: &Path) -> Result<Held, String> {
        let mut names: Vec<&OsStr> = p.components().filter_map(|c| if let Component::Normal(n) = c { Some(n) } else { None }).collect();
        let name = names.pop().ok_or(CHANGED)?;
        let mut up = folder(Path::new("/"))?;
        for n in names { up = open(&up, n)?; }
        let it = open(&up, name)?;
        let m = it.metadata().map_err(unread)?;
        Ok(Held { up, it, id: (m.dev(), m.ino()), name: name.into() })
    }
}

/// Checks it and moves it to the Trash. Says where it is now
pub fn clean(path: &str, home: &Path) -> Result<PathBuf, String> { clean_to(Path::new(path), home, &bin(home)) }

fn clean_to(p: &Path, home: &Path, bin: &Path) -> Result<PathBuf, String> {
    plain(p, home)?;
    // before anything in it is looked at: what's mounted may be a server that no longer answers
    unmounted(p, home, &mountinfo()?)?;
    let held = Held::new(p)?;
    if !still(p, home) { return Err(CHANGED.into()); }
    stranger(p, home)?;
    if BUILDS.iter().any(|b| b.1.iter().any(|n| p.ends_with(n))) { tracked(p, home)?; }
    if let Some(who) = used_by(p) { return Err(format!("{who} is using it. Stop it first")); }
    let (m, me) = (home.metadata().map_err(unread)?, unsafe { libc::geteuid() });
    let size = inside(&held.it, Path::new(""), m.dev(), me, 0)?;
    let to = Bin::new(bin, m.dev(), me)?;
    let kde = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|d| d.is_absolute()).unwrap_or(home.join(".config")).join("ktrashrc");
    room(bin, size, &match std::fs::read_to_string(kde) { Err(e) if e.kind() == ErrorKind::NotFound => String::new(), r => r.map_err(|e| format!("Hunt couldn't tell how much your Trash can take: {e}"))? })?;
    // git can take its time: is it all where it was?
    unmounted(p, home, &mountinfo()?)?;
    if Held::new(p)?.id != held.id { return Err(CHANGED.into()); }
    trash(&held, p, &to)
}

fn plain(p: &Path, home: &Path) -> Result<(), String> {
    if p.as_os_str().as_bytes().iter().any(u8::is_ascii_control) || p.components().any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
        || p.components().collect::<PathBuf>().as_os_str() != p.as_os_str() { return Err("Not a plain path".into()); }
    if p == home || !p.starts_with(home) || home.components().count() < 2 { return Err("Only things in your own folder".into()); }
    Ok(())
}

fn mountinfo() -> Result<String, String> { std::fs::read_to_string("/proc/self/mountinfo").map_err(|e| format!("Hunt couldn't tell what's mounted: {e}")) }
/// Nothing is mounted on it, in it, or between it and your home. By name, since a folder of the same disk mounted
/// a second time has the same device number
fn unmounted(p: &Path, home: &Path, text: &str) -> Result<(), String> {
    let (p, home) = (p.to_string_lossy(), home.to_string_lossy());
    if mounts(text).iter().any(|m| holds(&p, &m.path) || m.path != home && holds(&home, &m.path) && holds(&m.path, &p)) { return Err(MOUNTED.into()); }
    Ok(())
}

/// Everything in it is on your home's disk and yours, and none of it is a repository. Says how much there is.
/// A link in it goes along as a link: it isn't followed, and what it leads to isn't counted and stays
fn inside(dir: &File, rel: &Path, disk: u64, me: u32, deep: u32) -> Result<u64, String> {
    if deep > 200 { return Err("Its folders go too deep".into()); }
    let mine = |m: &std::fs::Metadata| if m.dev() != disk { Err(MOUNTED.to_string()) } else if m.uid() != me { Err(NOT_YOURS.into()) } else { Ok(m.len().max(m.blocks() * 512)) };
    let mut size = mine(&dir.metadata().map_err(unread)?)?;
    let (mut bare, mut kids) = (Bare::default(), vec![]);
    for e in std::fs::read_dir(at(dir, "")).map_err(unread)? {
        let e = e.map_err(unread)?;
        let name = e.file_name();
        if [".git", ".hg", ".svn", ".jj"].iter().any(|n| name.eq_ignore_ascii_case(n)) || bare.with(&name) { return Err(format!("{OWN_GIT}: {}", rel.display())); }
        let m = e.metadata().map_err(unread)?; // of the entry itself, never of what it leads to
        if m.is_dir() { kids.push(name); } else { size += mine(&m)?; }
    }
    for k in kids { size += inside(&open(dir, &k)?, &rel.join(&k), disk, me, deep + 1)?; }
    Ok(size)
}

/// A program that runs from it, works in it, or has a file of it open
fn used_by(path: &Path) -> Option<String> {
    let under = |l: PathBuf| std::fs::read_link(l).is_ok_and(|l| l.starts_with(path));
    let loaded = format!(" {}/", path.display());
    crate::procs::all_pids().into_iter().filter(|p| *p != std::process::id() as i32).find(|p| {
        let of = Path::new("/proc").join(p.to_string());
        under(of.join("exe")) || under(of.join("cwd")) || std::fs::read_dir(of.join("fd")).is_ok_and(|l| l.flatten().any(|f| under(f.path())))
            || std::fs::read(of.join("maps")).is_ok_and(|b| String::from_utf8_lossy(&b).contains(&loaded))
    }).map(comm)
}

/// A program that runs now, and where: the folder it works in, its own file, and what it was started with
pub struct Program { pid: i32, at: Vec<PathBuf> }
pub fn programs() -> Vec<Program> {
    crate::procs::all_pids().into_iter().filter(|p| *p != std::process::id() as i32).map(|pid| {
        let cwd = crate::procs::cwd(pid);
        let args = crate::procs::argv(pid).unwrap_or_default().into_iter().filter_map(|a| cwd.as_ref().map_or_else(|| Some(PathBuf::from(&a)), |c| Some(c.join(&a))).filter(|p| p.is_absolute()));
        Program { pid, at: args.chain(cwd.clone()).chain(crate::procs::exe_path(pid).map(PathBuf::from)).collect() }
    }).collect()
}
/// A project with a program running in it isn't picked: Node reads a script and closes it, so nothing else tells
/// that it needs its packages. The innermost repository counts, for a workspace's packages may lie further up
pub fn in_use(items: &mut [Item], programs: &[Program]) {
    for i in items {
        let Some(project) = i.repos.last() else { continue };
        let mut who: Vec<String> = programs.iter().filter(|p| p.at.iter().any(|a| a.starts_with(project))).map(|p| comm(p.pid)).collect();
        who.sort();
        who.dedup();
        if who.is_empty() { continue; }
        i.pick = false;
        i.running = Some(if who.len() > 3 { format!("{}, {} and {} more", who[0], who[1], who.len() - 2) } else { who.join(", ") });
    }
}
fn comm(pid: i32) -> String { std::fs::read_to_string(format!("/proc/{pid}/comm")).map_or_else(|_| "A program".into(), |n| n.trim().to_string()) }

// ── the Trash, as freedesktop.org's specification has it ──
/// The one of your home. A snap's terminal points XDG_DATA_HOME into the snap, where no file manager looks
fn bin(home: &Path) -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|d| d.is_absolute() && !d.canonicalize().unwrap_or(d.clone()).starts_with(home.join("snap"))).unwrap_or(home.join(".local/share")).join("Trash")
}

struct Bin { files: File, info: File, path: PathBuf }
impl Bin {
    fn new(path: &Path, disk: u64, me: u32) -> Result<Bin, String> {
        let dir = |d: PathBuf| {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).map_err(fail)?;
            let f = folder(&d).map_err(|e| if e == LINKED { "Your Trash is a link to somewhere else".into() } else { e })?;
            let m = f.metadata().map_err(fail)?;
            if m.dev() != disk { return Err("Your Trash is on another disk, so it can't be moved there whole".to_string()); }
            if m.uid() != me { return Err("Your Trash belongs to another user".into()); }
            Ok(f)
        };
        dir(path.into())?;
        Ok(Bin { files: dir(path.join("files"))?, info: dir(path.join("info"))?, path: path.into() })
    }
}
fn fail(e: Error) -> String { format!("Couldn't move it to the Trash: {e}") }

/// KDE can delete the oldest or the biggest things in the Trash for good once it passes a size you chose
fn room(bin: &Path, size: u64, conf: &str) -> Result<(), String> {
    for part in conf.split("\n[") {
        let get = |k: &str| part.lines().filter_map(|l| l.split_once('=')).find(|x| x.0.trim() == k).map(|x| x.1.trim());
        if get("UseSizeLimit") == Some("false") || get("LimitReachedAction").is_none_or(|a| a == "0") { continue; }
        let unknown = || "Hunt couldn't tell how much your Trash can take".to_string();
        let most = get("Percent").map_or(Some(10.0), |p| p.parse::<f64>().ok()).ok_or_else(unknown)? / 100.0 * super::space(&bin.to_string_lossy()).ok_or_else(unknown)?.0 as f64;
        let (mut todo, mut held) = (vec![bin.join("files")], size);
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(d).map_err(|_| unknown())? {
                let e = e.map_err(|_| unknown())?;
                let m = e.metadata().map_err(|_| unknown())?;
                if m.is_dir() { todo.push(e.path()); }
                held += m.len().max(m.blocks() * 512);
            }
        }
        if held as f64 > most { return Err("Your Trash would pass the size set for it, and KDE may then delete older things in it for good. Empty the Trash first".into()); }
    }
    Ok(())
}

/// One name to another, in folders held open. Never over something that's there
fn rename(from: &File, a: &OsStr, to: &File, b: &OsStr) -> std::io::Result<()> {
    let (a, b) = (CString::new(a.as_bytes())?, CString::new(b.as_bytes())?);
    if unsafe { libc::renameat2(from.as_raw_fd(), a.as_ptr(), to.as_raw_fd(), b.as_ptr(), libc::RENAME_NOREPLACE) } == 0 { Ok(()) } else { Err(Error::last_os_error()) }
}

fn now() -> String {
    let (t, mut d): (_, libc::tm) = unsafe { (libc::time(std::ptr::null_mut()), std::mem::zeroed()) };
    unsafe { libc::localtime_r(&t, &mut d) };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", d.tm_year + 1900, d.tm_mon + 1, d.tm_mday, d.tm_hour, d.tm_min, d.tm_sec)
}

/// In one move, or an error and it's still there
fn trash(held: &Held, path: &Path, bin: &Bin) -> Result<PathBuf, String> {
    let from: String = path.as_os_str().as_bytes().iter().map(|&b| if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let text = format!("[Trash Info]\nPath={from}\nDeletionDate={}\n", now());
    for n in 1..10_000 {
        let mut name = held.name.clone();
        if n > 1 { name.push(format!(".{n}")); }
        let mut note = name.clone();
        note.push(".trashinfo");
        let note = at(&bin.info, note);
        // making the note takes the name
        let mut f = match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&note) { Err(e) if e.kind() == ErrorKind::AlreadyExists => continue, r => r.map_err(fail)? };
        if let Err(e) = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()).and_then(|()| rename(&held.up, &held.name, &bin.files, &name)) {
            let _ = std::fs::remove_file(&note); // this call's own, for something that didn't move
            match e.raw_os_error() {
                Some(libc::EEXIST) => continue, // something without a note has the name
                Some(libc::EXDEV) => return Err("Your Trash is on another disk, so it can't be moved there whole".into()),
                _ => return Err(fail(e)),
            }
        }
        // Linux can't keep a name in place, so something else may have had it by then
        if id(&at(&bin.files, &name)) == Some(held.id) { return Ok(bin.path.join("files").join(name)); }
        return Err(put_back(held, bin, &name, &note));
    }
    Err("Your Trash has too many of that name".into())
}

/// Something else than what was checked moved. When its place is taken it stays in the Trash, with its note
fn put_back(held: &Held, bin: &Bin, name: &OsStr, note: &Path) -> String {
    match rename(&bin.files, name, &held.up, &held.name) {
        Ok(()) => { let _ = std::fs::remove_file(note); "Something else took its place while Hunt was moving it. That is back where it was".into() }
        Err(e) => format!("Something else took its place while Hunt was moving it, and couldn't be put back ({e}). It's in your Trash: {}", bin.path.join("files").join(name).display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::{Progress, Tree, walk};
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::Duration;

    struct Fixture { _tmp: tempfile::TempDir, root: PathBuf, home: PathBuf, bin: PathBuf }
    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir(root.join("outside")).unwrap();
        fs::write(root.join("outside/keep"), "untouched").unwrap();
        Fixture { _tmp: tmp, root, bin: home.join(".local/share/Trash"), home }
    }
    fn big(p: PathBuf) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, vec![1u8; 21 << 20]).unwrap(); }
    fn me() -> u32 { unsafe { libc::geteuid() } }
    fn run_git(at: &Path, args: &[&str]) { let o = std::process::Command::new("git").arg("-C").arg(at).args(args).output().unwrap(); assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr)); }
    /// A project in a repository, with something installed in it
    fn project(f: &Fixture, name: &str) -> PathBuf {
        let p = f.home.join(name);
        big(p.join("node_modules/a"));
        fs::write(p.join("package.json"), "{}").unwrap();
        run_git(&p, &["init", "-q"]);
        run_git(&p, &["add", "package.json"]);
        p.join("node_modules")
    }
    /// Every file and folder under it, last changed this many days ago
    fn age(p: &Path, days: u64) {
        if p.is_symlink() { return; }
        if p.is_dir() { for e in fs::read_dir(p).unwrap() { age(&e.unwrap().path(), days); } }
        File::open(p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 86_400)).unwrap();
    }
    fn scanned(f: &Fixture) -> (Tree, String) { let h = f.home.to_string_lossy().into_owned(); (walk(&h, &[], &Progress::default()), h) }
    fn notes(f: &Fixture) -> Vec<String> { let mut v: Vec<_> = fs::read_dir(f.bin.join("info")).into_iter().flatten().flatten().map(|e| e.file_name().into_string().unwrap()).collect(); v.sort(); v }

    #[test]
    fn only_known_caches_and_builds_of_your_own_repositories_are_listed() {
        let f = fixture();
        for x in [".npm/_cacache/content-v2/a", ".npm/_npx/1/memory.jsonl", ".cache/pip/http-v2/a", ".cache/uv/archive-v0/a", ".cache/ms-playwright/chromium-1200/a", ".cache/ms-playwright/mcp-chrome-1a2b/a", ".cache/mozilla/firefox/a",
            ".config/google-chrome/Default/History", "Documents/film.mov",
            // no repository, a program's own, or no package.json beside it
            "loose/node_modules/a", ".vscode/extensions/x/node_modules/a", "snap/tool/common/x/node_modules/a", "code/app/target/a", "code/other/node_modules/a",
            "code/app/node_modules/a", "code/tool/target/debug/a", "code/app/packages/web/node_modules/a"] { big(f.home.join(x)); }
        for x in ["loose", ".vscode/extensions/x", "snap/tool/common/x", "code/app", "code/app/packages/web"] { fs::write(f.home.join(x).join("package.json"), "{}").unwrap(); }
        fs::write(f.home.join("code/tool/Cargo.toml"), "").unwrap();
        for x in ["code/app/.git", "code/tool/.git", "code/other/.git", ".vscode/extensions/x/.git", "snap/tool/common/x/.git", ".git"] { fs::create_dir(f.home.join(x)).unwrap(); }
        fs::create_dir_all(f.home.join(".cache/yarn/v6")).unwrap(); // too small to list
        let (t, home) = scanned(&f);
        let list = |now| { let mut v: Vec<_> = findings(&t, &home, now).into_iter().map(|i| (i.id.replace(&home, "~"), i.pick)).collect(); v.sort(); v };
        let want = |old| vec![(".cache/ms-playwright/chromium-1200".into(), false), (".cache/pip".into(), true), (".npm/_cacache".into(), true),
            ("build:~/code/app/node_modules".to_string(), old), ("build:~/code/app/packages/web/node_modules".into(), old), ("build:~/code/tool/target".into(), old)];
        let now = crate::util::now_ms();
        assert_eq!(list(now), want(false), "what you work on isn't picked for you");
        assert_eq!(list(now + STALE + 60_000), want(true));
        assert!(findings(&t, "/home/nobody", now).is_empty());
    }

    /// Editors that write into the file leave every folder's time as it was
    #[test]
    fn a_file_saved_in_place_is_work_on_the_project() {
        let f = fixture();
        let p = project(&f, "app");
        let src = p.with_file_name("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.js"), "one").unwrap();
        age(&f.home, 40);
        let picked = || {
            let (t, h) = scanned(&f);
            let saved = f.root.join("map");
            t.save(&saved, [0; 3]).unwrap();
            [t, Tree::load(&saved).unwrap().0].map(|t| { let v = findings(&t, &h, crate::util::now_ms()); assert_eq!(v.len(), 1); v[0].picked() })
        };
        assert_eq!(picked(), [true; 2]);
        let folder = fs::metadata(&src).unwrap().modified().unwrap();
        fs::write(src.join("main.js"), "two").unwrap();
        assert_eq!(fs::metadata(&src).unwrap().modified().unwrap(), folder, "only the file changed");
        assert_eq!(picked(), [false; 2]);
    }

    #[test]
    fn links_in_it_go_along_and_what_they_lead_to_stays() {
        let f = fixture();
        let p = project(&f, "app");
        let (mine, out) = (f.home.join("Documents"), f.root.join("outside/keep"));
        big(mine.join("film.mov"));
        fs::create_dir(p.join(".bin")).unwrap();
        let links = [(".bin/tool", PathBuf::from("../a")), ("docs", mine.clone()), ("file", out.clone()), ("nowhere", "/nowhere/x".into())];
        for (at, to) in &links { symlink(to, p.join(at)).unwrap(); }
        let (t, h) = scanned(&f);
        let item = &findings(&t, &h, 0)[0];
        assert!(item.blocked.is_none() && item.size < 22 << 20, "{} {:?}", item.size, item.blocked);
        let to = clean_to(&p, &f.home, &f.bin).unwrap();
        assert!(!p.exists() && to == f.bin.join("files/node_modules") && to.join("a").is_file());
        for (at, there) in &links { assert_eq!(&fs::read_link(to.join(at)).unwrap(), there); }
        assert_eq!((fs::metadata(mine.join("film.mov")).unwrap().len(), fs::read_to_string(&out).unwrap()), (21 << 20, "untouched".into()));
    }

    #[test]
    fn links_mounts_and_other_peoples_files_are_refused() {
        let f = fixture();
        let p = project(&f, "code/app");
        let no = |p: &Path, why: &str| { let e = clean_to(p, &f.home, &f.bin).unwrap_err(); assert!(e.contains(why), "{}: {e}", p.display()); };
        no(&f.home.join("code/none/node_modules"), "gone");
        for x in ["code/../code/app/node_modules", "code/./app/node_modules", "code/app/node_modules/", "code//app/node_modules", "co\nde/node_modules"] { no(&PathBuf::from(format!("{}/{x}", f.home.display())), "plain path"); }
        for x in [f.root.join("outside"), f.home.clone(), f.root.join("home2/node_modules")] { no(&x, "Only things in your own folder"); }
        assert!(clean_to(&p, Path::new("/"), &f.bin).unwrap_err().contains("Only things"));
        no(&f.home.join("code"), "isn't what it was"); // not on the list
        // a link itself, and on the way there
        symlink(f.home.join("code"), f.home.join("near")).unwrap();
        no(&f.home.join("near/app/node_modules"), LINKED);
        fs::rename(&p, f.root.join("real")).unwrap();
        symlink(f.root.join("real"), &p).unwrap();
        no(&p, LINKED);
        fs::remove_file(&p).unwrap();
        fs::rename(f.root.join("real"), &p).unwrap();
        // mounted on it, in it or on the way: the real ones are in scripts/cross-platform/clean.mjs
        let on = |at: &Path| unmounted(&p, &f.home, &format!("1 0 8:1 / / rw - ext4 /dev/sda1 rw\n2 1 8:1 /x {} rw - ext4 /dev/sda1 rw\n", at.display()));
        for x in [&p, &p.join("deep/er"), &f.home.join("code/app"), &f.home.join("code")] { assert_eq!(on(x).unwrap_err(), MOUNTED, "{}", x.display()); }
        for x in [&f.home, &f.root, &f.home.join("code/app/node_modules2"), &f.home.join("code/other")] { on(x).unwrap(); }
        // another user's, seen from the other side: to anyone else these files aren't theirs. And another disk's
        let (it, disk) = (Held::new(&p).unwrap().it, fs::metadata(&f.home).unwrap().dev());
        assert_eq!(inside(&it, Path::new(""), disk, me() + 1, 0).unwrap_err(), NOT_YOURS);
        assert_eq!(inside(&it, Path::new(""), disk + 1, me(), 0).unwrap_err(), MOUNTED);
        // a folder Hunt can't look into might hold any of these
        fs::create_dir(p.join("deep")).unwrap();
        fs::set_permissions(p.join("deep"), fs::Permissions::from_mode(0o0)).unwrap();
        if fs::read_dir(p.join("deep")).is_err() { no(&p, "couldn't look"); }
        fs::set_permissions(p.join("deep"), fs::Permissions::from_mode(0o700)).unwrap();
        // work of yours in it: a checkout, a bare repository, what git tracks
        run_git(&p.join("deep"), &["init", "-q"]);
        no(&p, "git repository of its own");
        fs::remove_dir_all(p.join("deep/.git")).unwrap();
        run_git(&p, &["init", "-q", "--bare", "deep/mine.git"]);
        no(&p, "git repository of its own");
        fs::remove_dir_all(p.join("deep/mine.git")).unwrap();
        run_git(p.parent().unwrap(), &["add", "-f", "node_modules/a"]);
        no(&p, "Git tracks");
        // and a cache with something its tool didn't put there
        big(f.home.join(".npm/_cacache/content-v2/a"));
        fs::write(f.home.join(".npm/_cacache/mine"), "").unwrap();
        no(&f.home.join(".npm/_cacache"), "mine in it");
        assert!(p.join("a").exists() && notes(&f).is_empty());
        assert_eq!(fs::read_to_string(f.root.join("outside/keep")).unwrap(), "untouched");
        fs::remove_file(f.home.join(".npm/_cacache/mine")).unwrap();
        clean_to(&f.home.join(".npm/_cacache"), &f.home, &f.bin).unwrap();
    }

    #[test]
    fn it_goes_to_the_trash_whole_with_a_note_of_where_it_was() {
        let f = fixture();
        let p = f.home.join("a b%é");
        let disk = fs::metadata(&f.home).unwrap().dev();
        let make = || { fs::create_dir_all(p.join("deep")).unwrap(); fs::write(p.join("deep/x"), "x").unwrap(); Held::new(&p).unwrap() };
        let go = || { let h = make(); trash(&h, &p, &Bin::new(&f.bin, disk, me()).unwrap()) };
        assert_eq!(go().unwrap(), f.bin.join("files/a b%é"));
        assert!(!p.exists() && f.bin.join("files/a b%é/deep/x").exists());
        let note = fs::read_to_string(f.bin.join("info/a b%é.trashinfo")).unwrap();
        assert!(note.starts_with(&format!("[Trash Info]\nPath={}/a%20b%25%C3%A9\nDeletionDate=20", f.home.display())), "{note}");
        // the same name again keeps both, also when only the file or only another's note is there
        fs::create_dir(f.bin.join("files/a b%é.2")).unwrap();
        fs::write(f.bin.join("info/a b%é.3.trashinfo"), "another's").unwrap();
        assert_eq!(go().unwrap(), f.bin.join("files/a b%é.4"));
        assert_eq!(notes(&f), ["a b%é.3.trashinfo", "a b%é.4.trashinfo", "a b%é.trashinfo"]);
        assert_eq!(fs::read_to_string(f.bin.join("info/a b%é.3.trashinfo")).unwrap(), "another's");
        for d in ["", "files", "info"] { assert_eq!(fs::metadata(f.bin.join(d)).unwrap().permissions().mode() & 0o777, 0o700); }
        // a failed move leaves no note
        let h = make();
        fs::rename(&p, f.home.join("moved")).unwrap();
        trash(&h, &p, &Bin::new(&f.bin, disk, me()).unwrap()).unwrap_err();
        assert_eq!(notes(&f).len(), 3);
        // a Trash that leads somewhere else, or is another's
        symlink(f.root.join("outside"), f.home.join("bin2")).unwrap();
        assert!(Bin::new(&f.home.join("bin2"), disk, me()).err().unwrap().contains("link"));
        fs::create_dir(f.home.join("bin3")).unwrap();
        symlink(f.root.join("outside"), f.home.join("bin3/files")).unwrap();
        assert!(Bin::new(&f.home.join("bin3"), disk, me()).err().unwrap().contains("link"));
        assert!(Bin::new(&f.bin, disk, me() + 1).err().unwrap().contains("another user"));
        assert!(Bin::new(&f.bin, disk + 1, me()).err().unwrap().contains("another disk"));
        assert_eq!(fs::read_dir(f.root.join("outside")).unwrap().count(), 1);
    }

    /// After the last look and before the move, something else gets the name
    #[test]
    fn a_swap_after_the_check_is_undone_or_said() {
        let f = fixture();
        let (p, out) = (f.home.join("node_modules"), f.root.join("outside"));
        fs::create_dir(&p).unwrap();
        let (held, bin) = (Held::new(&p).unwrap(), Bin::new(&f.bin, fs::metadata(&f.home).unwrap().dev(), me()).unwrap());
        fs::rename(&p, f.home.join("checked")).unwrap();
        symlink(&out, &p).unwrap();
        assert!(trash(&held, &p, &bin).unwrap_err().contains("back where it was"));
        assert_eq!(fs::read_link(&p).unwrap(), out);
        assert!(notes(&f).is_empty() && fs::read_dir(f.bin.join("files")).unwrap().count() == 0);
        // its place is taken again by the time it goes back
        fs::rename(&p, f.bin.join("files/node_modules")).unwrap();
        fs::write(f.bin.join("info/node_modules.trashinfo"), "its note").unwrap();
        fs::write(&p, "a third thing").unwrap();
        let said = put_back(&held, &bin, OsStr::new("node_modules"), &f.bin.join("info/node_modules.trashinfo"));
        assert!(said.contains(&*f.bin.join("files/node_modules").to_string_lossy()), "{said}");
        assert_eq!((fs::read_to_string(&p).unwrap(), notes(&f)), ("a third thing".into(), vec!["node_modules.trashinfo".to_string()]));
        // a folder on the way there: the one that was checked is moved, wherever it is by then
        let q = f.home.join("code/node_modules");
        fs::create_dir_all(&q).unwrap();
        let held = Held::new(&q).unwrap();
        fs::rename(f.home.join("code"), f.home.join("code2")).unwrap();
        fs::create_dir(out.join("node_modules")).unwrap();
        symlink(&out, f.home.join("code")).unwrap();
        trash(&held, &q, &bin).unwrap();
        assert!(out.join("node_modules").exists() && !f.home.join("code2/node_modules").exists());
        assert_eq!(fs::read_to_string(out.join("keep")).unwrap(), "untouched");
    }

    #[test]
    fn a_trash_kde_would_empty_is_left_alone() {
        let f = fixture();
        big(f.bin.join("files/older"));
        let conf = |more: &str| format!("[{}]\nDays=7\n{more}", f.bin.display());
        let said = |more: &str| room(&f.bin, 1, &conf(more));
        for fine in ["", "Percent=0.000001\nLimitReachedAction=0", "Percent=0.000001\nUseSizeLimit=false\nLimitReachedAction=1", "Percent=100\nLimitReachedAction=2"] { assert_eq!(said(fine), Ok(()), "{fine}"); }
        assert!(said("Percent=0.000001\nUseSizeLimit=true\nLimitReachedAction=1").unwrap_err().contains("Empty the Trash first"));
        assert!(said("Percent=x\nLimitReachedAction=1").unwrap_err().contains("couldn't tell"));
        assert_eq!(room(&f.bin, 1, ""), Ok(()));
    }

    #[test]
    fn a_folder_a_program_uses_is_in_use() {
        let f = fixture();
        assert_eq!(used_by(&f.home), None);
        fs::write(f.home.join("log"), "").unwrap();
        for how in 0..2 {
            let mut c = std::process::Command::new("sleep");
            c.arg("60");
            if how == 0 { c.current_dir(&f.home); } else { c.stdin(File::open(f.home.join("log")).unwrap()); }
            let mut p = c.spawn().unwrap();
            for _ in 0..50 { if used_by(&f.home).as_deref() == Some("sleep") { break; } std::thread::sleep(Duration::from_millis(20)); }
            let by = used_by(&f.home);
            p.kill().unwrap();
            p.wait().unwrap();
            assert_eq!(by.as_deref(), Some("sleep"), "{how}");
        }
    }

    #[test]
    fn a_program_running_in_the_project_keeps_it_from_being_picked() {
        let f = fixture();
        project(&f, "app");
        project(&f, "other");
        // a workspace: the program runs in one part, the packages are another's
        let web = f.home.join("app/packages/web");
        big(web.join("node_modules/a"));
        fs::write(web.join("package.json"), "{}").unwrap();
        fs::create_dir(f.home.join("app/bot")).unwrap();
        age(&f.home, 40);
        let list = || {
            let (t, h) = scanned(&f);
            let mut v = findings(&t, &h, crate::util::now_ms());
            in_use(&mut v, &programs());
            let mut v: Vec<_> = v.iter().map(|i| (i.title.clone(), i.picked(), i.running.clone(), i.json()["after"].as_str().unwrap().starts_with("sleep is running in this project. "))).collect();
            v.sort();
            v
        };
        let want = |app: bool| { let who = app.then(|| "sleep".to_string()); vec![("app · node_modules".to_string(), !app, who.clone(), app), ("other · node_modules".into(), true, None, false), ("web · node_modules".into(), !app, who, app)] };
        let during = |cwd: &Path, file: Option<&str>| {
            let mut c = std::process::Command::new("sleep");
            // only its arguments tell: `node app/bot/server.js` from the folder above
            if let Some(a) = file { std::os::unix::process::CommandExt::arg0(&mut c, a); }
            let mut p = c.arg("60").current_dir(cwd).spawn().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            let v = list();
            p.kill().unwrap();
            p.wait().unwrap();
            v
        };
        assert_eq!(list(), want(false));
        assert_eq!(during(&f.home.join("app/bot"), None), want(true));
        assert_eq!(during(&f.home, Some("app/bot/server.js")), want(true));
        assert_eq!(during(&f.home, None), want(false), "in the folder above, with nothing of the project");
        // by hand it still goes: only a program that uses the build folder itself is in the way
        let mut p = std::process::Command::new("sleep").arg("60").current_dir(f.home.join("app")).spawn().unwrap();
        let done = clean_to(&f.home.join("app/node_modules"), &f.home, &f.bin);
        p.kill().unwrap();
        p.wait().unwrap();
        done.unwrap();
    }

    #[test]
    fn git_that_does_not_answer_is_ended_with_what_it_started() {
        let f = fixture();
        project(&f, "app");
        let (began, late) = (f.root.join("began"), f.root.join("late"));
        let alias = format!("alias.stall=!touch '{}'; sleep 3; touch '{}'", began.display(), late.display());
        let said = within(git(&f.home.join("app"), &["-c", &alias, "stall"]).unwrap(), Duration::from_secs(1)).unwrap_err();
        assert!(said.contains("no answer in 1 seconds") && began.exists(), "{said}");
        std::thread::sleep(Duration::from_secs(4));
        assert!(!late.exists(), "what it started ran on");
    }
}
