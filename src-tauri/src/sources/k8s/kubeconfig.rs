//! Changes to the user's kubeconfig, as small as they can be: one cluster's three entries are added
//! or taken out as text, so every other byte (order, comments, credentials) stays where it was.
//! kubectl reads the file before and after, and nothing is saved unless the two readings differ by
//! exactly that. A backup goes to <data>/kube-backup/ first, and the save is one rename.
use crate::util::{run_env, secs, ApiErr, ApiResult, Get};
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const LISTS: [&str; 3] = ["clusters", "contexts", "users"];

/// One context with the cluster and user it names, each as its `{name, …}` list item
#[derive(Clone, Debug, PartialEq)]
pub struct Entry { pub cluster: Value, pub context: Value, pub user: Value }

fn named<'a>(v: &'a Value, list: &str, name: &Value) -> Option<&'a Value> { v[list].as_array()?.iter().find(|x| x["name"] == *name) }

impl Entry {
    /// `ctx` in a parsed kubeconfig
    pub fn of(v: &Value, ctx: &str) -> Option<Entry> {
        let context = named(v, "contexts", &json!(ctx))?.clone();
        Some(Entry { cluster: named(v, "clusters", &context["context"]["cluster"])?.clone(), user: named(v, "users", &context["context"]["user"])?.clone(), context })
    }
    fn items(&self) -> Vec<Item> { vec![("clusters", self.cluster.clone()), ("contexts", self.context.clone()), ("users", self.user.clone())] }
}

/// A list, and one of its items
type Item = (&'static str, Value);

pub enum Change<'a> {
    /// add these items, or replace the ones with their names
    Put(&'a [Item]),
    /// take out these names; true: and the default context, which was one of them
    Drop(&'a [(&'static str, String)], bool),
    Current(&'a str),
}

/// A cluster on this Mac: the only kind Hunt ever replaces or removes
pub fn local(cluster: &Value) -> bool {
    let s = cluster["cluster"].str_of("server");
    let host = s.split_once("://").map_or(s, |x| x.1);
    let host = host.split('/').next().unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |x| x.0);
    matches!(host, "127.0.0.1" | "localhost" | "0.0.0.0" | "[::1]")
}

/// The same cluster, by its certificate authority: a loopback address and a name can be another engine's.
/// minikube writes the authority as a path or inline, and has one profile per name.
pub fn same_cluster(a: &Value, b: &Value) -> bool {
    let ca = |v: &Value| ["certificate-authority-data", "certificate-authority"].iter().find_map(|k| v["cluster"][*k].as_str().map(String::from));
    let mini = |v: &Value| v["cluster"]["extensions"].as_array().is_some_and(|x| x.iter().any(|x| x["extension"]["provider"] == "minikube.sigs.k8s.io"));
    local(a) && local(b) && (ca(a).is_some() && ca(a) == ca(b) || mini(a) && mini(b) && a["name"] == b["name"])
}

/// Why putting `e` would touch something that isn't this cluster's own, if it would
pub fn clash(v: &Value, e: &Entry) -> Option<String> {
    let others = |field: &str, name: &Value| v["contexts"].as_array().into_iter().flatten().any(|c| c["name"] != e.context["name"] && c["context"][field] == *name);
    let taken = |what: &str, name: &Value| Some(format!("Your kubeconfig already has a {what} named {} for another cluster", name.as_str().unwrap_or("")));
    if let Some(c) = named(v, "clusters", &e.cluster["name"]) { if !same_cluster(c, &e.cluster) || others("cluster", &e.cluster["name"]) { return taken("cluster", &e.cluster["name"]); } }
    // a user no context names may still be someone's
    if named(v, "users", &e.user["name"]).is_some_and(|u| *u != e.user && (others("user", &e.user["name"]) || named(v, "contexts", &e.context["name"]).is_none())) { return taken("user", &e.user["name"]); }
    if let Some(old) = named(v, "contexts", &e.context["name"]) {
        if named(v, "clusters", &old["context"]["cluster"]).is_some_and(|c| !same_cluster(c, &e.cluster)) { return taken("context", &e.context["name"]); }
    }
    None
}

// ── the text ─────────────────────────────────────────────────────────

fn lines(t: &str) -> Vec<String> { t.split_inclusive('\n').map(String::from).collect() }
fn bare(l: &str) -> &str { l.trim_end_matches(['\n', '\r']) }

/// The lines of a top-level list: its key's line, and the line after its last item
fn section(ls: &[String], key: &str) -> Option<(usize, usize)> {
    let head = ls.iter().position(|l| l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let outside = |l: &str| !(l.is_empty() || l.starts_with([' ', '\t', '#']) || l == "-" || l.starts_with("- "));
    let stop = ls[head + 1..].iter().position(|l| outside(bare(l))).map_or(ls.len(), |i| head + 1 + i);
    let last = (head..stop).rev().find(|i| { let l = ls[*i].trim(); !l.is_empty() && !l.starts_with('#') }).unwrap_or(head);
    Some((head, last + 1))
}

fn scalar(s: &str) -> String {
    let s = s.trim();
    for q in ['"', '\''] { if let Some(r) = s.strip_prefix(q) { return r.split(q).next().unwrap_or("").to_string(); } }
    s.split(" #").next().unwrap_or("").trim().to_string()
}

/// Each item of a list: where it starts and ends, and its name. The indent is the first item's.
fn items(ls: &[String], (head, end): (usize, usize)) -> (usize, Vec<(usize, usize, String)>) {
    let dash = |l: &str| { let t = l.trim_start_matches(' '); (t == "-" || t.starts_with("- ")).then(|| l.len() - t.len()) };
    let Some(ind) = (head + 1..end).find_map(|i| dash(bare(&ls[i]))) else { return (0, vec![]) };
    let starts: Vec<usize> = (head + 1..end).filter(|i| dash(bare(&ls[*i])) == Some(ind)).collect();
    let list = starts.iter().enumerate().map(|(n, &s)| {
        let stop = starts.get(n + 1).copied().unwrap_or(end);
        let first = &bare(&ls[s])[ind + 1..];
        let col = ind + 1 + (first.len() - first.trim_start().len());
        let name = (s..stop).find_map(|i| {
            let l = bare(&ls[i]);
            if i != s && l.len() - l.trim_start_matches(' ').len() != col { return None; }
            l.get(col..)?.strip_prefix("name:").map(scalar)
        }).unwrap_or_default();
        // comments and blank lines after an item belong to whatever comes next
        let last = (s..stop).rev().find(|i| { let l = ls[*i].trim(); !l.is_empty() && !l.starts_with('#') }).unwrap_or(s);
        (s, last + 1, name)
    }).collect();
    (ind, list)
}

fn insert(text: &str, key: &str, item: &Value) -> Result<String, String> {
    let mut ls = lines(text);
    if let Some(l) = ls.last_mut() { if !l.ends_with('\n') { l.push('\n'); } }
    let (at, ind) = match section(&ls, key) {
        None => { ls.push(format!("{key}:\n")); (ls.len(), 0) }
        Some((head, end)) => {
            let value = bare(&ls[head])[key.len() + 1..].split('#').next().unwrap_or("").trim().to_string();
            match value.as_str() {
                "" => {}
                "[]" | "null" | "~" => ls[head] = format!("{key}:\n"),
                _ => return Err(format!("its {key} list is written on one line")),
            }
            (end, items(&ls, (head, end)).0)
        }
    };
    let pad = " ".repeat(ind);
    let block: String = super::to_yaml(&json!([item])).lines().map(|l| format!("{pad}{l}\n")).collect();
    ls.insert(at, block);
    Ok(ls.concat())
}

fn cut(text: &str, key: &str, name: &str) -> String {
    let mut ls = lines(text);
    let Some(s) = section(&ls, key) else { return text.into() };
    let (_, all) = items(&ls, s);
    let mine: Vec<_> = all.iter().filter(|i| i.2 == name).collect();
    for (from, to, _) in mine.iter().rev() { ls.drain(from..to); }
    if !all.is_empty() && mine.len() == all.len() { ls[s.0] = format!("{key}: []\n"); }
    ls.concat()
}

fn set_current(text: &str, name: &str) -> String {
    let mut ls = lines(text);
    let line = format!("current-context: {}", super::to_yaml(&json!(name)));
    match ls.iter().position(|l| l.starts_with("current-context:")) {
        Some(i) => ls[i] = line,
        None if name.is_empty() => {}
        None => { if let Some(l) = ls.last_mut() { if !l.ends_with('\n') { l.push('\n'); } } ls.push(line); }
    }
    ls.concat()
}

/// The new text, and what kubectl should read from it
fn change(text: &str, before: &Value, c: &Change) -> Result<(String, Value), String> {
    let mut want = json!({ "current-context": before.str_of("current-context") });
    for l in LISTS { want[l] = json!(before[l].as_array().cloned().unwrap_or_default()); }
    let mut t = text.to_string();
    let drop = |want: &mut Value, t: &mut String, l: &str, name: &str| {
        *t = cut(t, l, name);
        want[l].as_array_mut().unwrap().retain(|x| x["name"] != name);
    };
    match c {
        Change::Put(items) => {
            if text.trim_start().starts_with('{') { return Err("it is written as JSON".into()); }
            if text.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')) {
                if !t.is_empty() && !t.ends_with('\n') { t.push('\n'); }
                t += "apiVersion: v1\nkind: Config\nclusters: []\ncontexts: []\ncurrent-context: \"\"\nusers: []\n";
            }
            for (l, item) in *items {
                drop(&mut want, &mut t, l, item.str_of("name"));
                t = insert(&t, l, item)?;
                want[*l].as_array_mut().unwrap().push(item.clone());
            }
        }
        Change::Drop(names, default) => {
            for (l, name) in *names {
                if *l == "clusters" && named(before, l, &json!(name)).is_some_and(|c| !local(c)) { return Err(format!("its cluster {name} isn't on this Mac")); }
                drop(&mut want, &mut t, l, name);
            }
            if *default { t = set_current(&t, ""); want["current-context"] = json!(""); }
        }
        Change::Current(name) => { t = set_current(&t, name); want["current-context"] = json!(name); }
    }
    Ok((t, want))
}

/// The same entries whatever order kubectl prints them in
fn same(a: &Value, b: &Value) -> bool {
    let list = |v: &Value, l: &str| { let mut x = v[l].as_array().cloned().unwrap_or_default(); x.sort_by_key(|i| i.str_of("name").to_string()); x };
    a.str_of("current-context") == b.str_of("current-context") && LISTS.iter().all(|l| list(a, l) == list(b, l))
}

// ── the file ─────────────────────────────────────────────────────────

/// A kubeconfig as kubectl reads it, credentials included: never sent to a page
pub async fn read(kc: &str, path: &Path) -> ApiResult<Value> {
    let o = run_env(kc, &["config", "view", "--raw", "-o", "json"], secs(20), &[("KUBECONFIG", &path.to_string_lossy())]).await;
    if o.code != 0 { return Err(ApiErr::new(500, format!("kubectl couldn't read {}: {}", path.display(), o.stderr.trim()))); }
    serde_json::from_str(&o.stdout).map_err(|_| ApiErr::new(500, "kubectl gave an unreadable kubeconfig"))
}

/// Every file as one, the way kubectl merges KUBECONFIG
pub async fn merged(kc: &str, files: &[PathBuf]) -> ApiResult<Value> {
    let all = files.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(":");
    read(kc, Path::new(&all)).await
}

/// kubectl's own lock file, so the two never write at once
struct Lock(PathBuf);
impl Drop for Lock { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
async fn lock(path: &Path) -> ApiResult<Lock> {
    let p = PathBuf::from(format!("{}.lock", path.display()));
    for _ in 0..50 {
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p) {
            Ok(_) => return Ok(Lock(p)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            Err(e) => return Err(ApiErr::new(500, format!("Couldn't lock {}: {e}", path.display()))),
        }
    }
    Err(ApiErr::new(409, format!("Another program is changing your kubeconfig. If none is, delete {} and try again.", p.display())))
}

/// A file's new text beside it, checked with kubectl and not yet in place
struct Staged { path: PathBuf, real: PathBuf, was: Option<Vec<u8>>, new: tempfile::NamedTempFile, _lock: Lock }

fn unsaved(path: &Path) -> impl Fn(std::io::Error) -> ApiErr + '_ { move |e| ApiErr::new(500, format!("Couldn't save {}: {e}", path.display())) }

async fn stage(kc: &str, path: &Path, c: &Change<'_>) -> ApiResult<Option<Staged>> {
    let io = unsaved(path);
    if let Some(d) = path.parent().filter(|d| !d.exists()) { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d).map_err(&io)?; }
    let lock = lock(path).await?;
    let exists = path.exists();
    if !writable(path) { return Err(ApiErr::new(409, format!("{} is read-only.", path.display()))); }
    let real = if exists { path.canonicalize().map_err(&io)? } else { path.to_path_buf() }; // a symlinked dotfile stays a symlink
    let bytes = if exists { std::fs::read(&real).map_err(&io)? } else { vec![] };
    let text = std::str::from_utf8(&bytes).map_err(|_| ApiErr::new(500, format!("{} isn't plain text", path.display())))?;
    let before = if text.trim().is_empty() { json!({}) } else { read(kc, &real).await? };
    let (new, want) = change(text, &before, c).map_err(|why| ApiErr::new(409, format!("Left {} alone: {why}.", path.display())))?;
    if new == text && same(&before, &want) { return Ok(None); }
    let dir = real.parent().ok_or_else(|| ApiErr::new(500, "Unexpected kubeconfig path"))?;
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(&io)?; // 0600
    staged.write_all(new.as_bytes()).map_err(&io)?;
    if exists {
        // the file keeps its mode, but one that now holds a cluster's private key is only its owner's
        let mode = std::fs::metadata(&real).map_err(&io)?.permissions().mode() & if matches!(c, Change::Put(_)) { 0o700 } else { 0o777 };
        std::fs::set_permissions(staged.path(), std::fs::Permissions::from_mode(mode)).map_err(&io)?;
    }
    staged.as_file().sync_all().map_err(&io)?;
    if !same(&read(kc, staged.path()).await?, &want) {
        return Err(ApiErr::new(500, format!("Left {} alone: its layout is one Hunt can't edit safely.", path.display())));
    }
    Ok(Some(Staged { path: path.into(), real, was: exists.then_some(bytes), new: staged, _lock: lock }))
}

/// One change per file, each locked, checked with kubectl and backed up, then all swapped in whole.
/// A file that can't take its change leaves the others as they were
async fn edit_all(kc: &str, data: &Path, edits: &[(PathBuf, Change<'_>)]) -> ApiResult<()> {
    let mut ready = vec![];
    for (p, c) in edits { ready.extend(stage(kc, p, c).await?); }
    for s in &ready {
        let (Some(was), io) = (&s.was, unsaved(&s.path)) else { continue };
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(data.join("kube-backup")).map_err(&io)?;
        let key: String = s.real.to_string_lossy().trim_start_matches('/').chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        crate::sources::jobs::backup_in(&data.join("kube-backup"), &key, was)?;
        if std::fs::read(&s.real).map_err(&io)? != *was { return Err(ApiErr::new(409, "Your kubeconfig changed while Hunt was reading it. Try again.")); }
    }
    for s in ready { s.new.persist(&s.real).map_err(|e| unsaved(&s.path)(e.error))?; }
    Ok(())
}

async fn edit(kc: &str, path: &Path, data: &Path, c: Change<'_>) -> ApiResult<()> { edit_all(kc, data, &[(path.into(), c)]).await }

/// The file and its folder take a write: the save is a rename, which a read-only file alone wouldn't stop
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let real = path.canonicalize().unwrap_or_else(|_| path.into());
    // SAFETY: access only reads the NUL-terminated path
    let ok = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 });
    !real.exists() || ok(&real) && real.parent().is_some_and(ok)
}

/// Where kubectl itself adds an entry: the first KUBECONFIG file that exists, or the last one named
pub fn target(files: &[PathBuf]) -> Option<&PathBuf> { files.iter().find(|p| p.exists()).or(files.last()) }

/// Can an entry be added at all? Asked before a cluster is made, not after
pub async fn editable(kc: &str, files: &[PathBuf]) -> ApiResult<()> {
    let Some(p) = target(files).filter(|p| p.exists()) else { return Ok(()) };
    let no = |why: &str| ApiErr::new(409, format!("Hunt can't add to {}: {why}", p.display()));
    if !writable(p) { return Err(no("it is read-only")); }
    let text = std::fs::read_to_string(p).map_err(|e| no(&e.to_string()))?;
    let v = if text.trim().is_empty() { json!({}) } else { read(kc, p).await? };
    let item = json!({ "name": "hunt-check" });
    change(&text, &v, &Change::Put(&LISTS.map(|l| (l, item.clone())))).map(|_| ()).map_err(|why| no(&why))
}

type Named = (&'static str, String, Value);
/// The file each name is read from: the first that defines it, as kubectl merges them, or `target` for a new one
async fn homes(kc: &str, files: &[PathBuf], names: Vec<Named>) -> ApiResult<Vec<(PathBuf, Vec<Named>)>> {
    let first = target(files).ok_or_else(|| ApiErr::new(500, "No kubeconfig to write to"))?;
    let mut defs = vec![];
    for p in files.iter().filter(|p| p.exists()) { defs.push((p, read(kc, p).await?)); }
    let mut out: Vec<(PathBuf, Vec<Named>)> = vec![];
    for n in names {
        let home = defs.iter().find(|(_, v)| named(v, n.0, &json!(n.1)).is_some()).map_or(first, |d| d.0);
        match out.iter_mut().find(|h| h.0 == *home) { Some(h) => h.1.push(n), None => out.push((home.clone(), vec![n])) }
    }
    Ok(out)
}

/// Put `e` in the kubeconfig: each part in the file that already defines it, or all in `target`.
/// `current`: also make it the terminals' default. A new entry that can't be made so is taken out again.
pub async fn put(kc: &str, files: &[PathBuf], data: &Path, e: &Entry, current: bool) -> ApiResult<()> {
    let all = merged(kc, files).await?;
    if let Some(why) = clash(&all, e) { return Err(ApiErr::new(409, format!("{why}."))); }
    let (name, mut e) = (e.context.str_of("name").to_string(), e.clone());
    let old = named(&all, "contexts", &e.context["name"]);
    // what the user set on the context (a namespace) stays; only what the tool owns is refreshed
    for (k, v) in old.and_then(|o| o["context"].as_object()).into_iter().flatten() {
        if !["cluster", "user", "extensions"].contains(&k.as_str()) { e.context["context"][k] = v.clone(); }
    }
    let homes = homes(kc, files, e.items().into_iter().map(|(l, item)| (l, item.str_of("name").to_string(), item)).collect()).await?;
    let items: Vec<(PathBuf, Vec<Item>)> = homes.into_iter().map(|(p, all)| (p, all.into_iter().map(|(l, _, v)| (l, v)).collect())).collect();
    edit_all(kc, data, &items.iter().map(|(p, i)| (p.clone(), Change::Put(i))).collect::<Vec<_>>()).await?;
    if current {
        if let Err(why) = set_default(kc, files, data, &name).await {
            if old.is_none() { remove(kc, files, data, &name).await?; }
            return Err(why);
        }
    }
    Ok(())
}

/// The file that already names a current context decides, so that one changes
pub async fn set_default(kc: &str, files: &[PathBuf], data: &Path, ctx: &str) -> ApiResult<()> {
    let mut at = target(files).ok_or_else(|| ApiErr::new(500, "No kubeconfig to write to"))?;
    for p in files.iter().filter(|p| p.exists()) { if !read(kc, p).await?.str_of("current-context").is_empty() { at = p; break; } }
    edit(kc, at, data, Change::Current(ctx)).await
}

/// Take out a context, and its cluster and user when no other context needs them, not even one an earlier file hides
pub async fn remove(kc: &str, files: &[PathBuf], data: &Path, ctx: &str) -> ApiResult<()> {
    let all = merged(kc, files).await?;
    let Some(it) = named(&all, "contexts", &json!(ctx)) else { return Ok(()) };
    if named(&all, "clusters", &it["context"]["cluster"]).is_some_and(|c| !local(c)) { return Err(ApiErr::new(409, format!("Left your kubeconfig alone: {ctx} points at a cluster that isn't on this Mac."))); }
    let mut defs = vec![];
    for p in files.iter().filter(|p| p.exists()) { defs.push((p, read(kc, p).await?)); }
    if all["current-context"] == ctx && defs.iter().filter(|(_, v)| named(v, "contexts", &json!(ctx)).is_some()).count() > 1 {
        return Err(ApiErr::new(409, format!("Left your kubeconfig alone: {ctx} is your default context and two files define it, so removing one would point kubectl at the other.")));
    }
    let mut names = vec![("contexts", ctx.to_string(), Value::Null)];
    for (l, field) in [("clusters", "cluster"), ("users", "user")] {
        let id = &it["context"][field];
        let uses = |v: &Value, but: bool| v["contexts"].as_array().into_iter().flatten().any(|o| !(but && o["name"] == ctx) && o["context"][field] == *id);
        // the file that holds it may have contexts of its own that the merged list doesn't show
        let first = |l: &str, n: &Value| defs.iter().position(|(_, v)| named(v, l, n).is_some());
        let at = first(l, id);
        if uses(&all, true) || at.is_some_and(|i| uses(&defs[i].1, at == first("contexts", &json!(ctx)))) { continue; }
        if let Some(id) = id.as_str().filter(|_| at.is_some()) { names.push((l, id.into(), Value::Null)); }
    }
    // a name an earlier file defines can be someone else's in a later one: only the one in use goes
    let mut drops: Vec<(PathBuf, Vec<(&'static str, String)>, bool)> = homes(kc, files, names).await?.into_iter().map(|(p, n)| (p, n.into_iter().map(|(l, n, _)| (l, n)).collect(), false)).collect();
    // Clear a default that named it, unless that would let a later file's own default take over unasked
    let on: Vec<_> = defs.iter().filter(|(_, v)| !v.str_of("current-context").is_empty()).collect();
    if on.iter().all(|(_, v)| v["current-context"] == ctx) {
        for (p, _) in on {
            // KUBECONFIG can name one file twice, by a link
            match drops.iter_mut().find(|d| d.0.canonicalize().ok() == p.canonicalize().ok()) { Some(d) => d.2 = true, None => drops.push((p.to_path_buf(), vec![], true)) }
        }
    }
    edit_all(kc, data, &drops.iter().map(|(p, n, default)| (p.clone(), Change::Drop(n, *default))).collect::<Vec<_>>()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = "# mine, by hand\napiVersion: v1\nclusters:\n- cluster:\n    server: https://prod.example.com # keep\n  name: prod\n- name: \"zed\"\n  cluster: {server: https://z.example.com}\n\n# people\ncontexts:\n- context:\n    cluster: prod\n    user: me\n    namespace: web\n  name: prod\n- context: {cluster: zed, user: me}\n  name: a-first\ncurrent-context: prod\nkind: Config\npreferences: {}\nusers:\n- name: me\n  user:\n    token: abc+/=\n";
    /// This Mac's kubectl. Without one there is nothing to test against, but CI has to have it
    fn kubectl() -> Option<String> {
        let kc = crate::util::find_bin("kubectl");
        assert!(kc.is_some() || std::env::var_os("CI").is_none(), "CI needs kubectl: these tests check nothing without it");
        kc
    }
    fn entry(name: &str) -> Entry {
        Entry { cluster: json!({ "name": name, "cluster": { "server": "https://127.0.0.1:6443", "certificate-authority-data": "QUJDREU+Lz8=" } }),
            context: json!({ "name": name, "context": { "cluster": name, "user": name } }), user: json!({ "name": name, "user": { "client-key-data": "S0VZ" } }) }
    }
    fn all(n: &str) -> Vec<(&'static str, String)> { LISTS.map(|l| (l, n.to_string())).to_vec() }
    fn prod() -> Value {
        json!({ "current-context": "prod", "clusters": [{ "name": "prod", "cluster": { "server": "https://prod.example.com" } }, { "name": "zed", "cluster": { "server": "https://z.example.com" } }],
            "contexts": [{ "name": "prod", "context": { "cluster": "prod", "user": "me", "namespace": "web" } }, { "name": "a-first", "context": { "cluster": "zed", "user": "me" } }], "users": [{ "name": "me", "user": { "token": "abc+/=" } }] })
    }

    #[test]
    fn adding_keeps_every_line_and_removing_restores_the_file() {
        for text in [REAL.to_string(), REAL.replace("\n- ", "\n  - ").replace("\n  ", "\n    ").replace("\n      - ", "\n  - ")] {
            let e = entry("kind-dev");
            let (t, want) = change(&text, &prod(), &Change::Put(&e.items())).unwrap();
            let mut rest = t.lines();
            assert!(text.lines().all(|l| rest.any(|x| x == l)), "every old line, in its old order:\n{t}");
            assert_eq!(want["current-context"], "prod");
            let mut both = prod();
            for (l, i) in e.items() { both[l].as_array_mut().unwrap().push(i.clone()); }
            assert_eq!(change(&t, &both, &Change::Drop(&all("kind-dev"), false)).unwrap().0, text, "byte for byte");
        }
    }

    #[test]
    fn empty_files_and_lists_become_valid_ones() {
        let e = entry("k3d-dev");
        let (t, _) = change("", &json!({}), &Change::Put(&e.items())).unwrap();
        let t = set_current(&t, "k3d-dev");
        assert!(t.contains("contexts:\n- name: k3d-dev\n") && t.contains("current-context: k3d-dev\n"), "{t}");
        let (gone, _) = change(&t, &json!({ "current-context": "k3d-dev", "clusters": [e.cluster], "contexts": [e.context], "users": [e.user] }), &Change::Drop(&all("k3d-dev"), false)).unwrap();
        assert!(gone.contains("contexts: []\n") && gone.contains("clusters: []\n"), "{gone}");
        assert!(insert("clusters: [{name: a}]\n", "clusters", &e.cluster).is_err(), "one-line lists are left alone");
        assert_eq!(insert("users: null", "users", &json!({ "name": "x" })).unwrap(), "users:\n- name: x\n");
    }

    #[test]
    fn nothing_that_belongs_to_another_cluster_is_touched() {
        assert!(clash(&prod(), &entry("prod")).is_some(), "a remote cluster of that name");
        assert!(change(REAL, &prod(), &Change::Drop(&all("prod"), false)).is_err(), "a remote context is never removed");
        let mut shared = entry("minikube");
        shared.user["name"] = json!("me");
        shared.context["context"]["user"] = json!("me");
        assert!(clash(&prod(), &shared).unwrap().contains("user named me"));
        for (s, yes) in [("https://127.0.0.1:1", true), ("https://localhost", true), ("https://0.0.0.0:6550", true), ("https://127.0.0.1.evil.io:1", false), ("https://10.0.0.1", false), ("", false)] {
            assert_eq!(local(&json!({ "cluster": { "server": s } })), yes, "{s}");
        }
    }

    // the whole path, with the real kubectl when this Mac has one
    #[tokio::test]
    async fn several_files_symlinks_and_backups() {
        let Some(kc) = kubectl() else { return };
        let d = tempfile::tempdir().unwrap();
        let (a, b, link, data) = (d.path().join("a"), d.path().join("b"), d.path().join("link"), d.path().join("data"));
        std::fs::write(&a, REAL).unwrap();
        std::fs::write(&b, "apiVersion: v1\nkind: Config\n").unwrap();
        std::os::unix::fs::symlink(&b, &link).unwrap();
        let files = vec![link.clone(), a.clone(), d.path().join("missing")];
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = entry("kind-dev");
        put(&kc, &files, &data, &e, false).await.unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), REAL, "new entries go in the first file, like kubectl's");
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(b.metadata().unwrap().permissions().mode() & 0o777, 0o600, "a key is only for its owner");
        let m = merged(&kc, &files).await.unwrap();
        assert_eq!((m["current-context"].as_str(), Entry::of(&m, "kind-dev")), (Some("prod"), Some(e.clone())));
        assert_eq!(std::fs::read_dir(data.join("kube-backup")).unwrap().count(), 1);
        put(&kc, &files, &data, &e, true).await.unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), REAL.replace("current-context: prod", "current-context: kind-dev"), "the file that sets the default is the one that changes");
        remove(&kc, &files, &data, "kind-dev").await.unwrap();
        assert!(!std::fs::read_to_string(&b).unwrap().contains("kind-dev"));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), REAL.replace("current-context: prod", "current-context: \"\""), "no default is left pointing at it");
        assert!(remove(&kc, &files, &data, "prod").await.is_err());
        std::fs::write(&b, r#"{"clusters":[],"contexts":[],"users":[]}"#).unwrap();
        let held = std::fs::read(&b).unwrap();
        assert!(put(&kc, &files, &data, &e, false).await.is_err(), "a JSON kubeconfig is refused, not mangled");
        assert_eq!(std::fs::read(&b).unwrap(), held);
        std::fs::write(&b, "clusters: []\ncontexts: [{name: k, context: {cluster: k, user: k}}]\nusers: []\n").unwrap();
        assert!(remove(&kc, &files, &data, "k").await.is_err(), "an entry it can't cut is said, not skipped");
        let l = lock(&a).await.unwrap();
        assert!(edit(&kc, &a, &data, Change::Current("a-first")).await.is_err_and(|e| e.status == 409), "kubectl's lock is honoured");
        drop(l);
    }

    // one entry split over two files, with a second context sharing its user from the other one
    #[tokio::test]
    async fn an_entry_split_over_files_stays_split() {
        let Some(kc) = kubectl() else { return };
        let d = tempfile::tempdir().unwrap();
        let (a, b, data) = (d.path().join("a"), d.path().join("b"), d.path().join("data"));
        std::fs::write(&a, "clusters:\n- name: dev\n  cluster:\n    server: https://127.0.0.1:1\n    certificate-authority-data: QUJDREU+Lz8=\n").unwrap();
        std::fs::write(&b, "contexts:\n- name: dev\n  context:\n    cluster: dev\n    user: dev\n    namespace: web\nusers:\n- name: dev\n  user:\n    token: old\n").unwrap();
        let files = vec![a.clone(), b.clone()];
        let mut e = entry("dev");
        e.context["context"]["namespace"] = json!("default");
        put(&kc, &files, &data, &e, false).await.unwrap();
        let m = merged(&kc, &files).await.unwrap();
        let now = Entry::of(&m, "dev").unwrap();
        assert_eq!((now.cluster, now.user, now.context["context"]["namespace"].as_str()), (e.cluster, e.user, Some("web")), "new port and key, your namespace");
        assert!(!std::fs::read_to_string(&b).unwrap().contains("server:"), "the cluster stays in the first file");
        std::fs::write(&a, std::fs::read_to_string(&a).unwrap() + "contexts:\n- name: mine\n  context:\n    cluster: dev\n    user: dev\n").unwrap();
        remove(&kc, &files, &data, "dev").await.unwrap();
        assert!(Entry::of(&merged(&kc, &files).await.unwrap(), "mine").is_some(), "another context still uses its user and cluster");
    }

    // two engines can each have a kind cluster of one name, and a later file can reuse a name
    #[tokio::test]
    async fn all_files_change_or_none() {
        let Some(kc) = kubectl() else { return };
        let d = tempfile::tempdir().unwrap();
        let (a, b, data, e) = (d.path().join("a"), d.path().join("b"), d.path().join("data"), entry("kind-dev"));
        edit(&kc, &a, &data, Change::Put(&e.items()[..2])).await.unwrap();
        std::fs::write(&b, json!({ "apiVersion": "v1", "kind": "Config", "users": [e.user] }).to_string()).unwrap();
        let (files, was) = ([a.clone(), b.clone()], std::fs::read(&a).unwrap());
        let mut new = e.clone();
        new.cluster["cluster"]["server"] = json!("https://127.0.0.1:7000");
        new.user["user"]["client-key-data"] = json!("TkVX");
        assert!(put(&kc, &files, &data, &new, false).await.is_err() && remove(&kc, &files, &data, "kind-dev").await.is_err());
        assert_eq!(std::fs::read(&a).unwrap(), was, "the JSON file refused, so the other stays");
    }

    #[tokio::test]
    async fn a_hidden_context_keeps_its_user() {
        let Some(kc) = kubectl() else { return };
        let d = tempfile::tempdir().unwrap();
        let (a, b, data) = (d.path().join("a"), d.path().join("b"), d.path().join("data"));
        std::fs::write(&a, "contexts:\n- name: other\n  context: {cluster: gone, user: gone}\n").unwrap();
        std::fs::write(&b, "contexts:\n- name: other\n  context: {cluster: prod, user: kind-dev}\n").unwrap();
        edit(&kc, &b, &data, Change::Put(&entry("kind-dev").items())).await.unwrap();
        remove(&kc, &[a, b.clone()], &data, "kind-dev").await.unwrap();
        let v = read(&kc, &b).await.unwrap();
        assert_eq!((v["users"][0]["name"].as_str(), v["users"].as_array().unwrap().len(), v["contexts"].as_array().unwrap().len()), (Some("kind-dev"), 1, 1));
        assert!(named(&v, "clusters", &json!("kind-dev")).is_none(), "nothing else uses the cluster");
    }

    // KUBECONFIG names one file twice: the entries and the default both go
    #[tokio::test]
    async fn one_file_by_two_names() {
        let Some(kc) = kubectl() else { return };
        let d = tempfile::tempdir().unwrap();
        let (a, link, data) = (d.path().join("a"), d.path().join("link"), d.path().join("data"));
        edit(&kc, &a, &data, Change::Put(&entry("kind-dev").items())).await.unwrap();
        edit(&kc, &a, &data, Change::Current("kind-dev")).await.unwrap();
        std::os::unix::fs::symlink(&a, &link).unwrap();
        // two definitions of the default are refused; one of something else goes whole
        assert!(remove(&kc, &[link.clone(), a.clone()], &data, "kind-dev").await.is_err());
        edit(&kc, &a, &data, Change::Current("")).await.unwrap();
        remove(&kc, &[link, a.clone()], &data, "kind-dev").await.unwrap();
        assert!(!std::fs::read_to_string(&a).unwrap().contains("6443"));
    }

    #[tokio::test]
    async fn names_alone_never_decide() {
        let mut other = entry("dev");
        other.cluster["cluster"]["certificate-authority-data"] = json!("T1RIRVI=");
        let v = |e: &Entry| json!({ "clusters": [e.cluster], "contexts": [e.context], "users": [e.user] });
        assert!(clash(&v(&other), &entry("dev")).is_some(), "same name, another authority");
        assert!(clash(&v(&entry("dev")), &entry("dev")).is_none());
        assert!(clash(&json!({ "users": [{ "name": "dev", "user": { "token": "mine" } }] }), &entry("dev")).is_some(), "a user kept without a context");
        let Some(kc) = kubectl() else { return };
        let d = tempfile::tempdir().unwrap();
        let (a, b, data) = (d.path().join("a"), d.path().join("b"), d.path().join("data"));
        let later = "clusters:\n- name: prod\n  cluster:\n    server: https://prod.example.com\ncontexts:\n- name: dev\n  context:\n    cluster: prod\n    user: \"\"\n";
        std::fs::write(&b, later).unwrap();
        std::fs::write(&a, "").unwrap();
        edit(&kc, &a, &data, Change::Put(&entry("dev").items())).await.unwrap();
        edit(&kc, &a, &data, Change::Current("dev")).await.unwrap();
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o400)).unwrap();
        let files = [a.clone(), b.clone()];
        assert!(remove(&kc, &files, &data, "dev").await.is_err(), "the default would silently become prod");
        edit(&kc, &a, &data, Change::Current("")).await.unwrap();
        remove(&kc, &files, &data, "dev").await.unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), later, "the later file's dev is someone else's, and read-only is fine");
        assert!(!std::fs::read_to_string(&a).unwrap().contains("6443"));
    }
}
