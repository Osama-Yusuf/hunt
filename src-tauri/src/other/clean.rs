//! What cleaning means the same on Windows and Linux: what may be listed, when it's picked, and what git is
//! asked before a build folder moves. The caches, the checks of the disk and the move are each system's own.
use super::{APART, CACHES, LINKED, LINKS, PLAYWRIGHT, within};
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

pub(super) const OWN_GIT: &str = "It has a git repository of its own in it, which may hold work of yours";
pub(super) const NO_GIT: &str = "Hunt asks git whether it's part of the project, and git isn't installed";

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
    let mut git = std::process::Command::new(crate::util::find_bin("git").ok_or(NO_GIT)?);
    for (k, _) in std::env::vars_os().filter(|v| v.0.to_string_lossy().to_uppercase().starts_with("GIT_")) { git.env_remove(k); }
    git.envs(QUIET).args(["--no-pager", "-c", "core.fsmonitor=false", "-C"]).arg(at).args(args);
    Ok(git)
}

/// Some projects keep a build folder in git. Asked right before the move, of every repository it's in; no answer is a no.
pub(super) fn tracked(p: &Path, home: &Path) -> std::result::Result<(), String> {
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
        let here = p.strip_prefix(repo).map_err(|e| unsure(e.to_string()))?.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/").to_lowercase();
        for name in out.stdout.split(|b| *b == 0).map(|n| String::from_utf8_lossy(n).to_lowercase()) {
            if name.strip_prefix(&here).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) { return Err("Git tracks files in it, so it's part of the project".into()); }
            if name.ends_with('/') && here.starts_with(&name) { return Err(unsure(format!("its sparse checkout leaves {name} out"))); }
        }
        asked = true;
    }
    if asked { Ok(()) } else { Err(unsure("it isn't in a repository any more".into())) }
}
