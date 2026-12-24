//! Agents tab → Worktrees: the git worktrees agents (and you) made, found from the folders
//! agents ran in, each with what removing it would lose. Removing is `git worktree remove`
//! without --force, and only when nothing would be lost: git refuses changes itself, but it
//! deletes ignored files (.env, a local database) and, with showUntrackedFiles=no, untracked
//! ones, so Hunt checks those first. The branch stays.
use crate::util::{find_bin, home, run, secs};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// a worktree untouched this long, with nothing new in it, is worth a look
const STALE_DAYS: i64 = 14;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry { pub path: String, pub head: String, pub branch: Option<String>, pub locked: bool }

/// `git worktree list --porcelain`: blank-line separated blocks, the main worktree first
pub fn parse(s: &str) -> Vec<Entry> {
    s.split("\n\n").filter_map(|b| {
        let mut e = Entry { path: String::new(), head: String::new(), branch: None, locked: false };
        for l in b.lines() {
            if let Some(p) = l.strip_prefix("worktree ") { e.path = p.into(); }
            else if let Some(h) = l.strip_prefix("HEAD ") { e.head = h.into(); }
            else if let Some(r) = l.strip_prefix("branch ") { e.branch = Some(r.trim_start_matches("refs/heads/").into()); }
            else if l == "locked" || l.starts_with("locked ") { e.locked = true; }
        }
        (!e.path.is_empty()).then_some(e)
    }).collect()
}

/// What state a worktree is in, most urgent first. `ahead` is None when it can't be compared
pub fn state(running: bool, changes: usize, ahead: Option<usize>, pr_merged: bool, idle_days: i64) -> &'static str {
    if running { "running" } else if changes > 0 { "changes" } else if ahead == Some(0) || pr_merged { "merged" } else if idle_days >= STALE_DAYS { "stale" } else { "active" }
}

/// Ignored folders that a build or install makes again
const REBUILDS: [&str; 27] = ["gen", "test-results", "playwright-report", "node_modules", "target", ".next", "dist", "build", "out", ".venv", "venv", "__pycache__", ".turbo", ".cache", "coverage",
    ".pytest_cache", ".mypy_cache", ".ruff_cache", ".gradle", ".DS_Store", ".parcel-cache", ".svelte-kit", ".nuxt", ".expo", "Pods", ".build", "DerivedData"];

/// What removing it would take with it, from `git status --porcelain -unormal --ignored`:
/// changes (modified or untracked) and ignored files that aren't rebuilt (a .env, a local db).
/// git names the topmost ignored thing, so only its own name tells: build/.env in a tracked build/ isn't rebuilt.
/// `inside` finds what a rebuilt folder holds that a build doesn't make
pub fn at_risk(porcelain: &str, inside: impl Fn(&str) -> Option<String>) -> (usize, Vec<String>) {
    let mut changes = 0;
    let mut keep = vec![];
    for l in porcelain.lines().filter(|l| l.len() > 3) {
        let p = l[3..].trim_matches('"').trim_end_matches('/');
        if l.starts_with("!! ") {
            if p.rsplit('/').next().is_some_and(|c| REBUILDS.contains(&c)) { keep.extend(inside(p)); } else { keep.push(p.to_string()); }
        } else { changes += 1; }
    }
    (changes, keep)
}

async fn status(path: &str) -> Option<(usize, Vec<String>)> {
    let s = git(path, &["-c", "core.quotePath=false", "status", "--porcelain", "-unormal", "--ignored"]).await?;
    let root = std::path::PathBuf::from(path);
    tokio::task::spawn_blocking(move || at_risk(&s, |p| env_in(&root, p))).await.ok()
}

/// The first .env file in an ignored build folder, nearest the top. Not where packages and frameworks keep
/// their own copies. A folder that can't be read is named itself: nobody knows what is in it
fn env_in(root: &Path, dir: &str) -> Option<String> {
    const COPIES: [&str; 4] = ["node_modules", ".venv", "venv", ".next"];
    if root.join(dir).symlink_metadata().is_ok_and(|m| m.is_symlink()) { return None; } // only the link would go
    // ponytail: 20,000 entries a folder, so a huge target/ can't stall the list; an .env past that is missed
    let (mut todo, mut left) = (std::collections::VecDeque::from([dir.to_string()]), 20_000);
    while let Some(d) = todo.pop_front() {
        if d.rsplit('/').next().is_some_and(|n| COPIES.contains(&n)) { continue; }
        let entries = match std::fs::read_dir(root.join(&d)) { Ok(e) => e, Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => continue, Err(_) => return Some(d) };
        for e in entries.flatten() {
            if left == 0 { return None; }
            left -= 1;
            let p = format!("{d}/{}", e.file_name().to_string_lossy());
            if e.file_type().is_ok_and(|t| t.is_dir()) { todo.push_back(p); }
            else if e.file_name().to_string_lossy().starts_with(".env") { return Some(p); }
        }
    }
    None
}

/// Folders Claude Code sessions ran in: the `cwd` near the top of each project's newest transcript
pub fn transcript_dirs() -> Vec<String> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(home().join(".claude/projects")) else { return out };
    for d in rd.flatten() {
        let Ok(files) = std::fs::read_dir(d.path()) else { continue };
        let newest = files.flatten().filter(|f| f.path().extension().is_some_and(|e| e == "jsonl"))
            .max_by_key(|f| f.metadata().and_then(|m| m.modified()).ok());
        let Some(f) = newest else { continue };
        let Ok(mut fh) = std::fs::File::open(f.path()) else { continue };
        let mut buf = vec![0u8; 64 << 10];
        let n = std::io::Read::read(&mut fh, &mut buf).unwrap_or(0);
        let head = String::from_utf8_lossy(&buf[..n]);
        if let Some(i) = head.find("\"cwd\":\"") {
            let rest = &head[i + 7..];
            if let Some(j) = rest.find('"') { out.push(rest[..j].replace("\\\\", "\\")); }
        }
    }
    out
}

async fn git(dir: &str, args: &[&str]) -> Option<String> {
    let g = find_bin("git")?;
    let mut a = vec!["-C", dir];
    a.extend_from_slice(args);
    let o = run(&g, &a, secs(20)).await;
    (o.code == 0).then(|| o.stdout.trim_end().to_string())
}

/// The main repo each folder belongs to (its common .git dir's parent), once each
pub async fn repos(dirs: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for d in dirs {
        if !Path::new(d).is_dir() || seen.contains(d) { continue; }
        seen.insert(d.clone());
        let Some(common) = git(d, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await else { continue };
        // a bare repo's common dir is the repo itself; a normal one's is <repo>/.git
        let Some(repo) = common.strip_suffix("/.git").map(String::from) else { continue };
        if seen.insert(format!("repo:{repo}")) { out.push(repo); }
    }
    out
}

/// Branch names of merged GitHub PRs and the commit each was merged at (squash merges leave the
/// branch out of main's history, so this is how "merged" is known for them)
async fn merged_prs(repo: &str, base: &str) -> HashMap<String, String> {
    let Some(gh) = find_bin("gh") else { return HashMap::new() };
    let Some(url) = git(repo, &["remote", "get-url", "origin"]).await.filter(|u| u.contains("github.com")) else { return HashMap::new() };
    let o = run(&gh, &["pr", "list", "-R", &url, "--state", "merged", "--limit", "200", "--base", base, "--json", "headRefName,headRefOid"], secs(20)).await;
    if o.code != 0 { return HashMap::new(); }
    serde_json::from_str::<Vec<Value>>(&o.stdout).unwrap_or_default().into_iter()
        .filter_map(|p| Some((p["headRefName"].as_str()?.to_string(), p["headRefOid"].as_str()?.to_string()))).collect()
}

/// Every worktree but the main one, of every repo, with what it holds
pub async fn list(repos: &[String], busy: &[String], prs: &mut HashMap<String, (i64, HashMap<String, String>)>, now: i64) -> Vec<Value> {
    let mut out = vec![];
    for repo in repos {
        let Some(porc) = git(repo, &["worktree", "list", "--porcelain"]).await else { continue };
        let wts = parse(&porc);
        if wts.len() < 2 { continue; }
        let base = match git(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).await {
            Some(b) => b,
            None => if git(repo, &["rev-parse", "--verify", "-q", "main"]).await.is_some() { "main".into() } else { "master".into() },
        };
        // gh asks GitHub: at most every 5 minutes per repo
        if prs.get(repo).is_none_or(|(t, _)| now - t > 300_000) { let m = merged_prs(repo, base.trim_start_matches("origin/")).await; prs.insert(repo.clone(), (now, m)); }
        let merged = &prs[repo].1;
        for w in &wts[1..] {
            if !Path::new(&w.path).is_dir() { continue; }
            // unreadable counts as changed: nothing is offered that can't be checked
            let (changes, keep) = status(&w.path).await.unwrap_or((1, vec![]));
            let changes = changes + keep.len();
            let ahead: Option<usize> = git(&w.path, &["rev-list", "--count", &format!("{base}..HEAD")]).await.and_then(|s| s.parse().ok());
            let commit = git(&w.path, &["log", "-1", "--format=%ct"]).await.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            // the index changes on every add, checkout and status: the last time anyone worked here
            let index = git(&w.path, &["rev-parse", "--path-format=absolute", "--git-dir"]).await
                .and_then(|g| std::fs::metadata(format!("{g}/index")).ok()?.modified().ok())
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            let last = commit.max(index) * 1000;
            let running = busy.iter().any(|b| b == &w.path || b.starts_with(&format!("{}/", w.path)));
            let pr = w.branch.as_ref().is_some_and(|b| merged.get(b) == Some(&w.head));
            let loose = w.branch.is_none() && loose(&w.path).await;
            let st = state(running, changes, ahead, pr, (now - last) / 86_400_000);
            out.push(json!({
                "path": w.path, "repo": repo, "branch": w.branch, "head": &w.head[..w.head.len().min(7)], "base": base,
                "changes": changes, "ahead": ahead, "last": last, "locked": w.locked, "state": st, "pr": pr, "loose": loose, "keep": keep,
            }));
        }
    }
    out
}

/// Its commit is on no branch or tag: a detached worktree's own commits, lost once it's gone
async fn loose(path: &str) -> bool {
    git(path, &["for-each-ref", "--contains", "HEAD", "--count=1", "--format=x", "refs/heads", "refs/remotes", "refs/tags"]).await.is_some_and(|s| s.is_empty())
}

/// `git worktree remove <path>`, nothing forced: only a listed, idle worktree with no changes
pub async fn remove(w: &Value, busy: &[String]) -> Result<(), String> {
    let (path, repo) = (w["path"].as_str().unwrap_or(""), w["repo"].as_str().unwrap_or(""));
    if busy.iter().any(|b| b == path || b.starts_with(&format!("{path}/"))) { return Err("An agent is working in it".into()); }
    if w["locked"] == true { return Err("It's locked (git worktree unlock it first)".into()); }
    match status(path).await {
        Some((0, k)) if k.is_empty() => {}
        Some((0, k)) => return Err(format!("git would delete files it ignores: {}. Move them out first", k.join(", "))),
        Some(_) => return Err("It has changes that aren't committed".into()),
        None => return Err("git can't read it".into()),
    }
    super::storage::mounted_inside(Path::new(path))?;
    if loose(path).await { return Err("Its commits aren't on any branch: removing it would lose them. Make a branch in it first".into()); }
    let g = find_bin("git").ok_or("git isn't installed")?;
    let o = run(&g, &["-C", repo, "worktree", "remove", path], secs(60)).await;
    if o.code != 0 { return Err(o.stderr.lines().last().unwrap_or("git refused").trim().to_string()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_porcelain_main_first_with_locked_and_detached() {
        let s = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\nworktree /r/.claude/worktrees/agent-1\nHEAD bbb\nbranch refs/heads/feat/x\nlocked claude\n\nworktree /r2\nHEAD ccc\ndetached\n";
        let w = parse(s);
        assert_eq!(w.len(), 3);
        assert_eq!(w[1], Entry { path: "/r/.claude/worktrees/agent-1".into(), head: "bbb".into(), branch: Some("feat/x".into()), locked: true });
        assert_eq!(w[2].branch, None);
    }

    #[test]
    fn running_beats_changes_beats_merged_beats_stale() {
        assert_eq!(state(true, 3, Some(0), false, 99), "running");
        assert_eq!(state(false, 3, Some(0), true, 99), "changes");
        assert_eq!(state(false, 0, Some(0), false, 0), "merged", "nothing beyond main");
        assert_eq!(state(false, 0, Some(4), true, 0), "merged", "squash-merged PR");
        assert_eq!(state(false, 0, None, false, 0), "active", "no base to compare with is not merged");
        assert_eq!(state(false, 0, Some(4), false, 20), "stale");
        assert_eq!(state(false, 0, Some(4), false, 2), "active");
    }

    #[test]
    fn ignored_files_that_dont_rebuild_count_as_at_risk() {
        let (c, keep) = at_risk("!! node_modules/\n!! web/.next/\n!! .env\n!! data/app.db\n?? new.txt\n M src/a.rs\n", |_| None);
        assert_eq!(c, 2);
        assert_eq!(keep, [".env", "data/app.db"]);
    }

    #[tokio::test]
    async fn lists_and_removes_only_a_clean_worktree() {
        let dir = std::env::temp_dir().join(format!("hunt-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let r = dir.join("repo");
        std::fs::create_dir_all(&r).unwrap();
        let sh = |d: &Path, a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(d).args(a).output().unwrap().status.success(), "{a:?}");
        sh(&r, &["init", "-q", "-b", "main"]);
        sh(&r, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "commit", "-q", "--allow-empty", "-m", "a"]);
        let (clean, dirty) = (dir.join("clean").to_string_lossy().into_owned(), dir.join("dirty").to_string_lossy().into_owned());
        sh(&r, &["worktree", "add", "-q", "-b", "c", &clean]);
        sh(&r, &["worktree", "add", "-q", "-b", "d", &dirty]);
        std::fs::write(format!("{dirty}/new.txt"), "x").unwrap();
        // ignored: git would delete these without a word
        let env = dir.join("env").to_string_lossy().into_owned();
        sh(&r, &["worktree", "add", "-q", "-b", "e", &env]);
        sh(Path::new(&env), &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(format!("{env}/.env"), "SECRET=1").unwrap();
        let excl = git(&env, &["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]).await.unwrap();
        std::fs::write(&excl, ".env\nnode_modules/\n").unwrap();
        // detached, with a commit only it has
        let det = dir.join("det").to_string_lossy().into_owned();
        sh(&r, &["worktree", "add", "-q", "--detach", &det]);
        sh(Path::new(&det), &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "commit", "-q", "--allow-empty", "-m", "b"]);
        let repo = repos(&[clean.clone()]).await;
        let rp = std::fs::canonicalize(&r).unwrap().to_string_lossy().into_owned();
        assert_eq!(repo, [rp.clone()]);
        let l = list(&repo, &[], &mut HashMap::new(), crate::util::now_ms()).await;
        let get = |p: &str| l.iter().find(|w| w["path"].as_str().unwrap().ends_with(p)).unwrap().clone();
        assert_eq!(get("/clean")["state"], "merged");
        assert_eq!(get("/dirty")["state"], "changes");
        assert!(remove(&get("/dirty"), &[]).await.is_err());
        assert_eq!(get("/env")["state"], "changes");
        assert!(remove(&get("/env"), &[]).await.unwrap_err().contains(".env"));
        assert!(Path::new(&format!("{env}/.env")).exists());
        assert_eq!(get("/det")["loose"], true);
        assert_eq!(get("/clean")["loose"], false);
        assert!(remove(&get("/det"), &[]).await.unwrap_err().contains("aren't on any branch"));
        assert!(Path::new(&det).exists());
        assert!(remove(&get("/clean"), &[get("/clean")["path"].as_str().unwrap().to_string()]).await.is_err(), "an agent is in it");
        remove(&get("/clean"), &[]).await.unwrap();
        assert!(!Path::new(&clean).exists());
        assert!(Path::new(&dirty).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn an_env_in_a_tracked_build_folder_or_a_mounted_disk_keeps_the_worktree() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().canonicalize().unwrap();
        let r = dir.join("repo");
        std::fs::create_dir_all(r.join("build")).unwrap();
        let sh = |d: &Path, a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(d).args(a).output().unwrap().status.success(), "{a:?}");
        sh(&r, &["init", "-q", "-b", "main"]);
        std::fs::write(r.join("build/Dockerfile"), "FROM x").unwrap();
        std::fs::write(r.join(".gitignore"), ".env\ntarget/\n").unwrap();
        sh(&r, &["add", "."]);
        sh(&r, &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "commit", "-q", "-m", "a"]);
        let w = dir.join("w");
        let ws = w.to_string_lossy().into_owned();
        sh(&r, &["worktree", "add", "-q", "-b", "c", &ws]);
        std::fs::write(w.join("build/.env"), "SECRET=1").unwrap();
        // an ignored build folder: git names only the folder
        std::fs::create_dir_all(w.join("target/café/node_modules/dep")).unwrap();
        std::fs::write(w.join("target/café/node_modules/dep/.env"), "a package's own").unwrap();
        std::fs::create_dir_all(w.join("target/mnt")).unwrap();
        std::fs::write(w.join("target/mnt/precious"), "x").unwrap();
        let repo = r.to_string_lossy().into_owned();
        let l = list(&[repo], &[], &mut HashMap::new(), crate::util::now_ms()).await;
        assert_eq!((l[0]["state"].as_str(), l[0]["keep"][0].as_str()), (Some("changes"), Some("build/.env")));
        assert!(remove(&l[0], &[]).await.unwrap_err().contains("build/.env"));
        assert!(w.join("build/.env").exists());
        std::fs::remove_file(w.join("build/.env")).unwrap();
        for env in ["target/.env", "target/café/.env.local"] {
            std::fs::write(w.join(env), "SECRET=1").unwrap();
            assert!(remove(&l[0], &[]).await.unwrap_err().contains(env), "{env}");
            std::fs::remove_file(w.join(env)).unwrap();
        }
        crate::sources::storage::MOUNTED.lock().unwrap().push(w.join("target/mnt"));
        assert!(remove(&l[0], &[]).await.unwrap_err().contains("mounted"));
        assert!(w.join("target/mnt/precious").exists());
        crate::sources::storage::MOUNTED.lock().unwrap().retain(|m| !m.starts_with(&w));
        remove(&l[0], &[]).await.unwrap();
        assert!(!w.exists());
    }

    #[test]
    fn a_linked_build_folder_and_a_venv_keep_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (out, w) = (tmp.path().join("elsewhere"), tmp.path().join("w"));
        std::fs::create_dir_all(w.join("build/venv/lib")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(".env"), "x").unwrap();
        std::fs::write(w.join("build/venv/lib/.env"), "x").unwrap();
        std::os::unix::fs::symlink(&out, w.join("target")).unwrap();
        std::os::unix::fs::symlink("/nowhere", w.join("dist")).unwrap();
        for d in ["target", "dist", "build"] { assert_eq!(env_in(&w, d), None, "{d}"); }
    }
}
