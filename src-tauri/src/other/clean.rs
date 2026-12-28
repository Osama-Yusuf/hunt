//! What cleaning means the same on Windows and Linux: what may be listed, when it's picked, and what git is
//! asked before a build folder moves. The caches, the checks of the disk and the move are each system's own.
use super::{APART, CACHES, LINKED, LINKS, PLAYWRIGHT, comm, within};
use crate::walk::{AWAY, CHECKOUT, MARKERS, Tree};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) const MIN_ITEM: u64 = 20 << 20;
/// a project untouched this long has its build folders picked for you
pub(super) const STALE: i64 = 30 * 86_400_000;

pub(super) struct Cache { pub title: &'static str, pub at: &'static str, pub after: &'static str, pub pick: bool,
    /// what the tool itself puts there. With anything else in it, the folder stays: it may be yours
    pub known: fn(&str) -> bool }
pub(super) fn hex(s: &str, n: usize) -> bool { s.len() >= n && s.bytes().take(n).all(|b| b.is_ascii_hexdigit()) }
/// 20.11.0, 23.0.0-nightly…
pub(super) fn version(s: &str) -> bool { s.starts_with(|c: char| c.is_ascii_digit()) && s.contains('.') }
/// chromium-1200, firefox_beta-1500: the names Playwright downloads under. Its MCP server and its agents keep
/// profiles, with sign-ins, beside them (mcp-chrome-…, daemon)
pub(super) fn browser(s: &str) -> bool {
    s.rsplit_once('-').is_some_and(|(name, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && ["chromium", "chromium_headless_shell", "chromium_tip_of_tree",
        "chromium_tip_of_tree_headless_shell", "firefox", "firefox_beta", "webkit", "ffmpeg", "winldd", "android"].contains(&name))
}

/// What a project builds into, by the file that makes it one
pub(super) const BUILDS: [(&str, &[&str], &str); 2] = [
    ("package.json", &["node_modules", ".next", ".nuxt", ".turbo"], "Installing or building the project again brings it back"),
    ("Cargo.toml", &["target"], "The next cargo build makes it again"),
];

pub struct Item { pub id: String, group: &'static str, pub(super) title: String, pub path: String, pub size: u64, shared: u64, after: &'static str, pub(super) pick: bool, pub(super) age: Option<i64>, pub blocked: Option<String>,
    /// the repositories it's in, outermost first
    pub(super) repos: Vec<String>,
    /// what runs in the innermost of them
    pub running: Option<String> }
impl Item {
    pub fn picked(&self) -> bool { self.pick && self.blocked.is_none() }
    pub fn json(&self) -> Value {
        json!({ "id": self.id, "group": self.group, "title": self.title, "path": self.path, "size": self.size, "shared": self.shared, "how": "trash",
            "after": match &self.running { Some(who) => format!("{who} is running in this project. {}", self.after), None => self.after.into() }, "pick": self.picked(), "age": self.age, "blocked": self.blocked })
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

pub(super) const OWN_GIT: &str = "It has a git repository of its own in it, which may hold work of yours";
/// A git repository without a folder of its files: HEAD, objects and refs, all in one folder
#[derive(Default)]
pub(super) struct Bare(u8);
impl Bare {
    /// One more name of the folder. True once it has all three
    pub(super) fn with(&mut self, name: &std::ffi::OsStr) -> bool {
        if let Some(i) = ["HEAD", "objects", "refs"].iter().position(|n| name.eq_ignore_ascii_case(n)) { self.0 |= 1 << i; }
        self.0 == 7
    }
}
pub(super) const NO_GIT: &str = "Hunt asks git whether it's part of the project, and git isn't installed";

/// The list, from a scan that ended at `at`. `h` is your profile as the map has it: /Users/you
pub fn findings(t: &Tree, h: &str, at: i64) -> Vec<Item> {
    let mut out = vec![];
    let marker = |i: u32, m: &str| t.nodes[i as usize].markers & 1 << MARKERS.iter().position(|x| *x == m).unwrap() != 0;
    let mut add = |group, id: String, title: String, i: u32, after, pick: bool, age, repos| {
        let n = &t.nodes[i as usize];
        if n.closed || n.size + n.shared < MIN_ITEM { return; }
        out.push(Item { id, group, title, path: t.path(i), size: n.size, shared: n.shared, after, pick: pick && n.size >= MIN_ITEM, age, repos,
            running: None, blocked: if n.notes & CHECKOUT != 0 || marker(i, ".git") { Some(OWN_GIT.into()) } else { (n.notes & AWAY != 0).then(|| LINKS.into()) } });
    };
    for c in &CACHES {
        if let Some(i) = t.find(&format!("{h}/{}", c.at)) { add("caches", c.at.into(), c.title.into(), i, c.after, c.pick, None, vec![]); }
    }
    for &k in t.find(&format!("{h}/{PLAYWRIGHT}")).iter().flat_map(|i| &t.nodes[*i as usize].kids) {
        let name = &t.nodes[k as usize].name;
        if browser(name) { add("caches", format!("{PLAYWRIGHT}/{name}"), format!("Playwright's {name}"), k, "npx playwright install downloads it again", false, None, vec![]); }
    }
    let Some(top) = t.find(h) else { return out };
    // your own folders only: not where programs keep theirs, and nothing under a name with a dot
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
            } else if !kid.closed && !kid.folded && !kid.name.starts_with('.') && !(i == top && kid.name.eq_ignore_ascii_case(APART)) { todo.push((k, repos.clone())); }
        }
    }
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.id.cmp(&b.id)));
    out
}

/// A program that runs now, and where: the folder it works in, its own file, and what it was started with.
/// On Windows in lower case, for there a name is the same in any case
pub struct Program { pub(super) pid: i32, pub(super) at: Vec<PathBuf> }
/// A path without its `.` and `..`, by its text alone: npm's own commands start `…/.bin/../vite/bin/vite.js`
pub(super) fn tidy(p: &Path) -> PathBuf {
    use std::path::Component::*;
    p.components().fold(PathBuf::new(), |mut to, c| { match c { CurDir => {} ParentDir => { to.pop(); } c => to.push(c) } to })
}
/// A project with a program running in it isn't picked: Node reads a script and closes it, so nothing else tells
/// that it needs its packages. The innermost repository counts, for a workspace's packages may lie further up
pub fn in_use(items: &mut [Item], programs: &[Program], root: &str) {
    for i in items {
        let Some(project) = i.repos.last().map(|r| format!("{root}{r}")) else { continue };
        let project = if cfg!(windows) { project.to_lowercase() } else { project };
        let mut who: Vec<String> = programs.iter().filter(|p| p.at.iter().any(|a| a.starts_with(&project))).map(|p| comm(p.pid)).collect();
        who.sort();
        who.dedup();
        if who.is_empty() { continue; }
        i.pick = false;
        i.running = Some(if who.len() > 3 { format!("{}, {} and {} more", who[0], who[1], who.len() - 2) } else { who.join(", ") });
    }
}

/// Is it still what the scan saw? A build folder is one only beside its project's file, and `target` only with what
/// cargo writes in it: Maven and people use that name too.
pub(super) fn still(p: &Path, home: &Path) -> bool {
    let Ok(rel) = p.strip_prefix(home) else { return false };
    if !p.exists() { return false; }
    CACHES.iter().any(|c| rel == Path::new(c.at)) || rel.parent() == Some(Path::new(PLAYWRIGHT)) && rel.file_name().is_some_and(|n| browser(&n.to_string_lossy()))
        || BUILDS.iter().any(|b| b.1.iter().any(|n| p.ends_with(n)) && p.with_file_name(b.0).is_file())
            && (!p.ends_with("target") || ["CACHEDIR.TAG", ".rustc_info.json"].iter().any(|f| p.join(f).is_file()))
}

/// Something in a cache that its tool didn't put there
pub(super) fn stranger(p: &Path, home: &Path) -> std::result::Result<(), String> {
    let Some(c) = CACHES.iter().find(|c| p.strip_prefix(home).is_ok_and(|r| r == Path::new(c.at))) else { return Ok(()) };
    let unread = |e: std::io::Error| format!("Hunt couldn't look at everything in it: {e}");
    // of a link, not what it leads to
    if !std::fs::symlink_metadata(p).map_err(unread)?.is_dir() { return Err(LINKED.into()); }
    for e in std::fs::read_dir(p).map_err(unread)? {
        let name = e.map_err(unread)?.file_name().to_string_lossy().into_owned();
        if !(c.known)(&name) { return Err(format!("{name} in it isn't something Hunt knows, so it may be yours")); }
    }
    Ok(())
}

/// A repository's own settings can name programs for git to run, and one cloned in part has git fetch what's missing.
/// GIT_NO_LAZY_FETCH is new in git 2.44; without it, no protocol is allowed either
const QUIET: [(&str, &str); 5] = [("LC_ALL", "C"), ("GIT_ALLOW_PROTOCOL", "none"), ("GIT_NO_LAZY_FETCH", "1"), ("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0")];

pub(super) fn git(at: &Path, args: &[&str]) -> std::result::Result<std::process::Command, String> {
    // a repository that git finds damaged is no reason to ask the one around it. Git compares this as text, so by its real name
    let at = at.canonicalize().map_err(|e| e.to_string())?;
    let at = PathBuf::from(at.to_str().ok_or("Hunt can't read the name of its folder")?.trim_start_matches(r"\\?\").replace(std::path::MAIN_SEPARATOR, "/"));
    let mut git = std::process::Command::new(crate::util::find_bin("git").ok_or(NO_GIT)?);
    // not with the libraries an AppImage brings
    #[cfg(target_os = "linux")]
    crate::desktop::clean(&mut git);
    for (k, _) in std::env::vars_os().filter(|v| v.0.to_string_lossy().to_uppercase().starts_with("GIT_")) { git.env_remove(k); }
    if let Some(up) = at.parent() { git.env("GIT_CEILING_DIRECTORIES", up); }
    git.envs(QUIET).args(["--no-pager", "-c", "core.fsmonitor=false", "-C"]).arg(at).args(args);
    Ok(git)
}

const LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Of a regular file only: a pipe in its place would keep Hunt waiting forever
fn plain_file(p: &Path) -> std::io::Result<Vec<u8>> {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(o.read(true), libc::O_NONBLOCK);
    let mut f = o.read(true).open(p)?;
    if !f.metadata()?.is_file() { return Err(std::io::Error::other("it isn't a file")); }
    let mut b = vec![];
    std::io::Read::read_to_end(&mut f, &mut b)?;
    Ok(b)
}

/// Without its index, or with a damaged one, git can list nothing, or only a part, and say all went well.
/// So the index has to be there and match the checksum at its end.
fn whole(repo: &Path) -> std::result::Result<(), String> {
    let ask = |args: &[&str]| {
        let out = within(git(repo, args)?, LIMIT)?;
        // warnings too: git leaves out what it can't read
        if out.status.success() && out.stderr.is_empty() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
    };
    let said = String::from_utf8(ask(&["rev-parse", "--show-prefix", "--git-path", "index", "--git-path", "logs/HEAD"])?).map_err(|e| e.to_string())?;
    let said: Vec<&str> = said.lines().collect();
    // a prefix is what this folder is called in another repository
    let ["", at, log] = said[..] else { return Err("another repository answered for it".into()) };
    let (at, log) = (repo.join(at), repo.join(log));
    let gone = |p: &Path| std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if gone(&at) {
        // nothing was ever added to a new one
        return if gone(&log) && ask(&["rev-list", "-n", "1", "--all"])?.is_empty() { Ok(()) } else { Err("its index is missing".into()) };
    }
    // a split index keeps most of it in files beside it
    for f in std::fs::read_dir(at.parent().unwrap_or(repo)).map_err(|e| e.to_string())? {
        let f = f.map_err(|e| e.to_string())?;
        if f.path() != at && !f.file_name().to_string_lossy().starts_with("sharedindex.") { continue; }
        let b = plain_file(&f.path()).map_err(|e| format!("its index can't be read: {e}"))?;
        // with index.skipHash there are zeros instead: no telling then
        let ends = |a: &'static ring::digest::Algorithm| b.len().checked_sub(a.output_len()).is_some_and(|n| ring::digest::digest(a, &b[..n]).as_ref() == &b[n..]);
        if !ends(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY) && !ends(&ring::digest::SHA256) { return Err("its index is damaged, or has no checksum".into()); }
    }
    Ok(())
}

/// Some projects keep a build folder in git. Asked right before the move, of every repository it's in; no answer is a no.
pub(super) fn tracked(p: &Path, home: &Path) -> std::result::Result<(), String> {
    let unsure = |e: String| format!("Hunt couldn't ask git whether it's part of the project: {e}");
    let mut asked = false;
    for repo in p.ancestors().skip(1).take_while(|a| a.starts_with(home)).filter(|a| a.join(".git").symlink_metadata().is_ok()) {
        whole(repo).map_err(unsure)?;
        // every name it tracks, compared here: git's own patterns know neither [names] nor Ä and ä. Its settings may put
        // its files elsewhere, so it's told where they are. --sparse: a folder it left out is named as one, `packages/`, also when
        // it's on the disk (the sparse. setting). Else git reads what's in there, and when it can't it may leave those names
        // out and still say all went well
        let out = within(git(repo, &["-c", "sparse.expectFilesOutsideOfPatterns=true", "--work-tree=.", "ls-files", "--sparse", "-z"])?, LIMIT).map_err(unsure)?;
        let wrong = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || wrong.lines().any(|l| l.starts_with("error:")) { return Err(unsure(wrong.trim().into())); }
        let here = p.strip_prefix(repo).map_err(|e| unsure(e.to_string()))?.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/").to_lowercase();
        for name in out.stdout.split(|b| *b == 0).map(|n| std::str::from_utf8(n).map(str::to_lowercase)) {
            let name = name.map_err(|_| unsure("it tracks a file whose name Hunt can't read".into()))?;
            if name.strip_prefix(&here).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) { return Err("Git tracks files in it, so it's part of the project".into()); }
            if name.ends_with('/') && here.starts_with(&name) { return Err(unsure(format!("its sparse checkout leaves {name} out"))); }
        }
        asked = true;
    }
    if asked { Ok(()) } else { Err(unsure("it isn't in a repository any more".into())) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(at: &Path, args: &[&str]) {
        let o = std::process::Command::new("git").arg("-C").arg(at).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }
    /// A repository with a commit, and node_modules/a that it tracks or doesn't
    fn repo(home: &Path, name: &str, tracks: bool) -> PathBuf {
        let p = home.join(name);
        fs::create_dir_all(p.join("node_modules")).unwrap();
        for f in ["package.json", "node_modules/a", "z"] { fs::write(p.join(f), "{}").unwrap(); }
        run(&p, &["init", "-q"]);
        run(&p, &["add", "package.json", "z"]);
        if tracks { run(&p, &["add", "-f", "node_modules/a"]); }
        run(&p, &["commit", "-qm", "test: a file"]);
        p
    }
    fn home() -> (tempfile::TempDir, PathBuf) { let t = tempfile::tempdir().unwrap(); let h = t.path().canonicalize().unwrap(); (t, PathBuf::from(h.to_string_lossy().trim_start_matches(r"\\?\"))) }

    #[test]
    fn a_name_that_is_not_text_is_no_answer() {
        let (_t, h) = home();
        let p = repo(&h, "app", false);
        assert_eq!(tracked(&p.join("node_modules"), &h), Ok(()));
        let mut c = std::process::Command::new("git").arg("-C").arg(&p).args(["update-index", "--index-info"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut c.stdin.take().unwrap(), format!("100644 {} 0\t\"caf\\351\"\n", "1".repeat(40)).as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
        assert!(tracked(&p.join("node_modules"), &h).unwrap_err().contains("name Hunt can't read"));
    }

    #[test]
    fn an_index_that_is_missing_or_damaged_is_no_answer() {
        let (_t, h) = home();
        let p = repo(&h, "app", true);
        let (build, index) = (p.join("node_modules"), p.join(".git/index"));
        let good = fs::read(&index).unwrap();
        let said = || tracked(&build, &h).unwrap_err();
        assert!(said().contains("Git tracks"));
        fs::remove_file(&index).unwrap();
        assert!(said().contains("index is missing"), "{}", said());
        // cut short, and saying it holds nothing: git lists that without a word
        for bad in [good[..100].to_vec(), [b"DIRC\0\0\0\x02\0\0\0\0".as_slice(), &[0; 20]].concat(), vec![]] {
            fs::write(&index, &bad).unwrap();
            assert!(said().contains("index is damaged"), "{}: {}", bad.len(), said());
        }
        fs::write(&index, &good).unwrap();
        assert!(said().contains("Git tracks"));
        // in two files
        run(&p, &["update-index", "--split-index"]);
        assert!(said().contains("Git tracks"));
        let shared = fs::read_dir(p.join(".git")).unwrap().flatten().map(|e| e.path()).find(|f| f.to_string_lossy().contains("sharedindex.")).unwrap();
        let mut b = fs::read(&shared).unwrap();
        b[90] ^= 1;
        fs::remove_file(&shared).unwrap(); // git makes it read-only
        fs::write(&shared, b).unwrap();
        assert!(said().contains("index is damaged"), "{}", said());
        // a new repository has none yet, and a worktree's is somewhere else
        let new = h.join("new");
        fs::create_dir_all(new.join("node_modules")).unwrap();
        run(&new, &["init", "-q"]);
        assert_eq!(tracked(&new.join("node_modules"), &h), Ok(()));
        let p = repo(&h, "main", false);
        run(&p, &["worktree", "add", "-q", "../tree"]);
        fs::create_dir(h.join("tree/node_modules")).unwrap();
        assert_eq!(tracked(&h.join("tree/node_modules"), &h), Ok(()));
        fs::remove_file(p.join(".git/worktrees/tree/index")).unwrap();
        assert!(tracked(&h.join("tree/node_modules"), &h).unwrap_err().contains("index is missing"));
    }

    /// Your dotfiles in a repository of your home folder know nothing of a project's own files
    #[test]
    fn a_damaged_repository_is_not_answered_for_by_the_one_around_it() {
        let (t, h) = home();
        let outer = repo(&h, "home", false);
        let head = repo(&outer, "app", true).join(".git/HEAD");
        // by its real name, as the system wrote it (a short name on CI's Windows), and through a link
        let link = h.join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outer, &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&outer).output().unwrap().status.success());
        let good = fs::read(&head).unwrap();
        for home in [&outer, &t.path().join("home"), &link] {
            let said = || tracked(&home.join("app/node_modules"), home);
            for bad in [Some(vec![]), Some(vec![0; good.len()]), Some(b"something else".to_vec()), None] {
                match &bad { Some(b) => fs::write(&head, b).unwrap(), None => fs::remove_file(&head).unwrap() }
                assert!(said().is_err_and(|e| e.contains("couldn't ask git")), "{} {bad:?}: {:?}", home.display(), said());
            }
            fs::write(&head, &good).unwrap();
            assert!(said().is_err_and(|e| e.contains("Git tracks")), "{}: {:?}", home.display(), said());
        }
    }

    #[test]
    fn a_repository_that_lost_its_branches_and_index_is_no_answer() {
        let (_t, h) = home();
        let p = repo(&h, "app", true);
        fs::remove_file(p.join(".git/index")).unwrap();
        fs::remove_dir_all(p.join(".git/refs/heads")).unwrap();
        fs::create_dir(p.join(".git/refs/heads")).unwrap();
        assert!(tracked(&p.join("node_modules"), &h).unwrap_err().contains("index is missing"));
    }

    /// As when the drive it leads to is away
    #[test]
    fn a_git_that_leads_nowhere_is_no_answer() {
        let (_t, h) = home();
        let outer = repo(&h, "home", false);
        let build = outer.join("app/node_modules");
        fs::create_dir_all(&build).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(h.join("away"), outer.join("app/.git")).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(outer.join("app").join(".git")).arg(h.join("away")).output().unwrap().status.success());
        assert!(tracked(&build, &outer).is_err_and(|e| e.contains("couldn't ask git")), "{:?}", tracked(&build, &outer));
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_in_the_place_of_the_index_keeps_nobody_waiting() {
        let (_t, h) = home();
        let p = repo(&h, "app", true);
        let index = p.join(".git/index");
        fs::remove_file(&index).unwrap();
        let c = std::ffi::CString::new(index.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(tracked(&p.join("node_modules"), &h).unwrap_err().contains("it isn't a file"));
    }
}
