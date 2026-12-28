//! Builds and sizes the clean list from scan results and tool reports.
use super::applications::running;
use super::remove::{HISTORY, legacy_staging};
use super::scan::ASKS;
use super::state::Storage;
use super::volumes::full_disk_access;
use crate::state::Ctx;
use crate::util::{ApiResult, Get, find_bin, home, now_ms, run};
use crate::walk::{self, MARKERS, Node, Progress, Tree};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(super) const DAY: i64 = 86_400_000;
/// a project folder untouched this long has build folders worth offering
const STALE: i64 = 30 * DAY;
const MIN_ITEM: u64 = 20 << 20;

/// One thing the Clean list offers
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub group: &'static str,
    pub title: String,
    pub path: Option<String>,
    /// what cleaning it frees
    pub size: u64,
    /// what it holds on top of that: hard links and clones that other folders share, which stay
    /// on disk until those go too. Listed by size + shared, so nothing drops off the list.
    pub shared: u64,
    pub how: How,
    /// what happens afterwards, in plain words
    pub after: String,
    pub pick: bool,
    pub age: Option<i64>,
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum How { Delete, Trash, Command(Vec<String>) }

impl Item {
    pub(super) fn require_rescan(&mut self) {
        (self.size, self.shared) = (0, 0);
        self.blocked = Some("Scan again to measure what remains".into());
    }

    pub(super) fn json(&self) -> Value {
        let (how, cmd) = match &self.how { How::Delete => ("delete", None), How::Trash => ("trash", None), How::Command(c) => ("command", Some(c.join(" "))) };
        json!({ "id": self.id, "group": self.group, "title": self.title, "path": self.path, "size": self.size, "shared": self.shared, "how": how, "cmd": cmd,
                "after": self.after, "pick": self.pick && self.blocked.is_none(), "age": self.age, "blocked": self.blocked })
    }
}

impl Storage {
    pub(super) async fn clean_list(&self, c: &Ctx) -> ApiResult<Value> {
        // apps open and quit after the scan, so "Quit X first" is checked again on every ask
        let running = running(c).await;
        let mut st = self.st.lock().unwrap();
        for i in st.items.iter_mut().filter(|i| i.blocked.as_ref().is_none_or(|b| b.starts_with("Quit "))) { if let Some(f) = cache_folder(&i.id) { i.blocked = open_app(f, &running); } }
        Ok(json!({ "items": st.items.iter().map(Item::json).collect::<Vec<_>>() }))
    }

    /// The Clean list: from the map, plus what Docker and Xcode say
    pub(super) async fn list(&self, c: &Ctx, t: &Tree, now: i64) -> Vec<Item> {
        let h = home().to_string_lossy().into_owned();
        // independent lookups (apps, plutil, simctl, docker): side by side, then in the same order as before
        let (running, derived, sims, dock) = tokio::join!(running(c), derived_data(t, &h), simulators(t, &h, Arc::new(Progress::default())), docker());
        let mut items = findings(t, &h, now, &running, |b| find_bin(b).is_some());
        items.extend(derived);
        items.extend(sims);
        items.extend(dock);
        settle(&mut items);
        items.sort_by(|a, b| b.size.cmp(&a.size));
        items
    }
}

pub(super) fn docker_freed(mut d: Vec<Item>) -> u64 { settle(&mut d); d.iter().map(|i| i.size).sum() }

/// Listed by what an item holds, so shared ones stay; picked only if cleaning it frees enough.
/// One inside another goes with it, so its bytes count once. Not an interrupted clean's leftover:
/// that's to be looked into first, so it keeps its row and what holds it isn't picked
pub(super) fn settle(items: &mut Vec<Item>) {
    let paths: std::collections::HashSet<String> = items.iter().filter_map(|i| i.path.clone()).collect();
    items.retain(|i| i.group == "leftovers" || !i.path.iter().flat_map(|p| Path::new(p).ancestors().skip(1)).any(|up| up.to_str().is_some_and(|up| paths.contains(up))));
    let leftovers: Vec<String> = items.iter().filter(|i| i.group == "leftovers").filter_map(|i| i.path.clone()).collect();
    for i in items.iter_mut().filter(|i| i.group != "leftovers") {
        if i.path.as_ref().is_some_and(|p| leftovers.iter().any(|l| Path::new(l).starts_with(p))) { i.pick = false; }
    }
    items.retain(|i| i.group == "leftovers" || i.size + i.shared >= MIN_ITEM || matches!(i.how, How::Command(_)) && i.size + i.shared > 0);
    for i in items.iter_mut() {
        if i.size < MIN_ITEM && (i.shared > 0 || !matches!(i.how, How::Command(_))) { i.pick = false; }
    }
}

/// The rules that need only the map: build folders, package caches, app caches
pub fn findings(t: &Tree, h: &str, now: i64, running: &[(String, String)], has: impl Fn(&str) -> bool) -> Vec<Item> {
    let mut out = vec![];
    let size = |p: &str| t.find(p).map(|i| t.nodes[i as usize].size).unwrap_or(0);
    let shared = |p: &str| t.find(p).map(|i| t.nodes[i as usize].shared).unwrap_or(0);
    // what a folder holds, freed or not: what decides whether it's listed
    let held = |p: &str| size(p) + shared(p);
    let mtime = |p: &str| t.find(p).map(|i| t.nodes[i as usize].mtime * 1000);
    let del = |group, id: String, title: &str, path: String, after: &str, pick: bool| Item {
        id, group, title: title.into(), size: size(&path), shared: shared(&path), age: mtime(&path).map(|m| now - m), path: Some(path), how: How::Delete,
        after: after.into(), pick, blocked: None,
    };

    // an IDE's Local History stays, so it isn't counted
    let less_history = |it: &mut Item| {
        let mut todo: Vec<u32> = it.path.as_deref().and_then(|p| t.find(p)).into_iter().collect();
        while let Some(i) = todo.pop() {
            let n = &t.nodes[i as usize];
            if &*n.name != HISTORY { todo.extend(&n.kids); continue; }
            (it.size, it.shared) = (it.size.saturating_sub(n.size), it.shared.saturating_sub(n.shared));
            if !it.after.ends_with("stays") { it.after += ". Local History stays"; }
        }
    };

    // project build folders: a marker file in the folder says what it builds into
    for (i, n) in t.nodes.iter().enumerate() {
        if legacy_staging(&n.name) {
            let path = t.path(i as u32);
            if Path::new(&path).starts_with(h) && path != h {
                let mut item = del("leftovers", path.clone(), "Leftover from an interrupted Hunt clean",
                    path, "Inspect the contents before moving this folder to the Trash", false);
                item.how = How::Trash;
                out.push(item);
            }
            continue;
        }
        if n.markers == 0 { continue; }
        let root = t.path(i as u32);
        if !root.starts_with(&format!("{h}/")) || root.starts_with(&format!("{h}/Library/")) { continue; }
        let has_m = |m: &str| n.markers & (1 << MARKERS.iter().position(|x| *x == m).unwrap()) != 0;
        let names: Vec<&str> = BUILDS.iter().filter(|(m, _)| has_m(m)).flat_map(|(_, d)| d.iter().copied()).collect();
        if names.is_empty() { continue; }
        // last touched: any folder anywhere in the project (builds count: building is using it)
        let last = n.newest.max(n.mtime) * 1000;
        // named from the repo it's in: "hunt-desktop/src-tauri", not just "src-tauri"
        let git = MARKERS.iter().position(|m| *m == ".git").unwrap();
        let mut top = i as u32;
        let mut up = i as u32;
        while up != 0 { if t.nodes[up as usize].markers & (1 << git) != 0 { top = up; } up = t.nodes[up as usize].parent; }
        // a package.json in ~/.config or an editor's extensions isn't a project: its node_modules is the tool
        if t.nodes[top as usize].markers & (1 << git) == 0 { continue; }
        let base = t.path(t.nodes[top as usize].parent);
        let project = root.strip_prefix(&base).unwrap_or(&root).trim_start_matches('/').to_string();
        for k in &n.kids {
            let kn = &t.nodes[*k as usize];
            if !names.contains(&&*kn.name) || kn.size + kn.shared < MIN_ITEM { continue; }
            // inside another build folder (vendored projects in node_modules): the outer one covers it
            let mut up = n.parent;
            let mut nested = false;
            while up != 0 { if BUILD_NAMES.contains(&&*t.nodes[up as usize].name) { nested = true; break; } up = t.nodes[up as usize].parent; }
            if nested { continue; }
            let path = format!("{root}/{}", kn.name);
            // a package cache's own copy of a project (a Gradle or Go module) is the cache's to clean
            if CACHES.iter().any(|c| path.starts_with(&format!("{h}/{}/", c.1)) || path.starts_with(&format!("{h}/.gradle/"))) { continue; }
            let after = match &*kn.name {
                "node_modules" => "Comes back with npm install",
                "target" => "Comes back on the next build",
                ".venv" | "venv" => "Comes back with uv sync or pip install",
                "Pods" => "Comes back with pod install",
                "vendor" => "Comes back with composer install",
                _ => "Comes back on the next build",
            };
            out.push(Item {
                id: path.clone(), group: "builds", title: format!("{project}/{}", kn.name), size: kn.size, shared: kn.shared, path: Some(path),
                how: How::Delete, after: after.into(), pick: now - last > STALE, age: Some(now - last), blocked: None,
            });
        }
    }

    // package managers' download caches: their own clean command when it's installed
    for (id, rel, title, cmd, pick, after) in CACHES {
        let path = format!("{h}/{rel}");
        if held(&path) == 0 { continue; }
        let mut it = del("caches", format!("cache:{id}"), title, path, after, pick);
        if let Some(cmd) = cmd {
            // without its tool the folder isn't what the title says it is (pnpm's store, Go's read-only modules)
            if !has(cmd[0]) { continue; }
            it.how = How::Command(cmd.iter().map(|s| s.to_string()).collect());
        }
        if id == "jetbrains" { less_history(&mut it); it.blocked = open_app(id, running); }
        out.push(it);
    }

    // apps' caches, unless the app is open (it may be writing them)
    let caches = format!("{h}/Library/Caches");
    if let Some(ci) = t.find(&caches) {
        let claimed: Vec<&str> = CACHES.iter().filter_map(|c| c.1.strip_prefix("Library/Caches/")).collect();
        for k in &t.nodes[ci as usize].kids {
            let kn = &t.nodes[*k as usize];
            if legacy_staging(&kn.name) || claimed.contains(&&*kn.name) || NOT_CACHES.iter().any(|x| kn.name.eq_ignore_ascii_case(x)) || kn.name.starts_with("com.apple.") { continue; }
            // offered, not picked: an app's cache is usually just a cache, but Hunt can't know for sure
            let mut it = del("apps", format!("appcache:{}", kn.name), &kn.name, format!("{caches}/{}", kn.name), "The app fills it again as it needs to", false);
            less_history(&mut it);
            if it.size + it.shared < 100 << 20 { continue; }
            it.blocked = open_app(&kn.name, running);
            out.push(it);
        }
    }

    // one by one: Playwright's MCP server and agents keep sign-ins in the same folder
    let playwright = format!("{caches}/ms-playwright");
    if let Some(i) = t.find(&playwright) {
        for k in &t.nodes[i as usize].kids {
            let name = &*t.nodes[*k as usize].name;
            let path = format!("{playwright}/{name}");
            if !crate::util::playwright_browser(name) || held(&path) == 0 { continue; }
            out.push(del("caches", format!("cache:playwright/{name}"), &format!("Playwright's {name}"), path, "npx playwright install downloads it again", false));
        }
    }

    // Xcode's own clutter that needs no tool to find
    let dev = format!("{h}/Library/Developer");
    for (id, rel, title, after, pick) in [
        ("simcache", "CoreSimulator/Caches", "Simulator caches", "Simulators rebuild them", true),
        ("xcarchives", "Xcode/Archives", "Xcode archives", "Gone for good once you empty the Trash: you need these to re-upload or symbolicate old builds", false),
        ("xcdoc", "Xcode/DocumentationCache", "Xcode documentation cache", "Xcode downloads it again", true),
    ] {
        let path = format!("{dev}/{rel}");
        if held(&path) == 0 { continue; }
        let mut it = del("xcode", format!("xcode:{id}"), title, path, after, pick);
        if id == "xcarchives" { it.how = How::Trash; }
        out.push(it);
    }
    // device support: one folder per iOS version a phone was plugged in with; the newest two stay
    for plat in ["iOS", "watchOS", "tvOS", "visionOS"] {
        let base = format!("{dev}/Xcode/{plat} DeviceSupport");
        let Some(bi) = t.find(&base) else { continue };
        let mut vs: Vec<&Node> = t.nodes[bi as usize].kids.iter().map(|k| &t.nodes[*k as usize]).collect();
        vs.sort_by(|a, b| b.mtime.cmp(&a.mtime));
        for v in vs.iter().skip(2) {
            out.push(del("xcode", format!("devsupport:{plat}/{}", v.name), &format!("{plat} {} device support", v.name.split(' ').next().unwrap_or(&v.name)),
                format!("{base}/{}", v.name), "Xcode copies it again if you plug in a device on that version", true));
        }
    }
    out
}

/// Folders in ~/Library/Caches that hold things a cache shouldn't: Poetry's environments, Cypress's app
const NOT_CACHES: [&str; 3] = ["pypoetry", "Cypress", "ms-playwright"];

/// Frameworks that show up in other apps' bundle ids
const RUNTIMES: [&str; 3] = ["electron", "tauri", "nwjs"];

/// The cache folder's name, for an item an open app may be writing: all of JetBrains' IDEs share one
pub(super) fn cache_folder(id: &str) -> Option<&str> {
    if id == "cache:jetbrains" { Some("jetbrains") } else { id.strip_prefix("appcache:") }
}

/// The open app that owns a cache folder, as "Quit Slack first"
pub(super) fn open_app(folder: &str, running: &[(String, String)]) -> Option<String> {
    let key = folder.to_lowercase();
    // JetBrains Toolbox sits in the menu bar all day: the IDEs are what writes the caches
    running.iter().filter(|(_, bid)| key != "jetbrains" || bid != "com.jetbrains.toolbox").find(|(name, bid)| {
        let (name, bid) = (name.to_lowercase(), bid.to_lowercase());
        // any part of the bundle id (Android Studio is com.google.…, so it holds Caches/Google too), except the
        // runtime an app is built on: Ollama is com.electron.ollama, and Caches/electron isn't its
        bid == key || (key.len() > 3 && !RUNTIMES.contains(&&*key) && bid.contains(&key)) || (key.len() > 3 && name.starts_with(&key))
    }).map(|(n, _)| format!("Quit {n} first"))
}

/// Marker file → the folders it builds into
const BUILDS: [(&str, &[&str]); 12] = [
    ("package.json", &["node_modules", ".next", ".nuxt", ".turbo", ".parcel-cache", ".svelte-kit", ".angular"]),
    ("Cargo.toml", &["target"]),
    ("pom.xml", &["target"]),
    ("build.gradle", &["build", ".gradle"]),
    ("build.gradle.kts", &["build", ".gradle"]),
    ("Package.swift", &[".build"]),
    ("pubspec.yaml", &[".dart_tool", "build"]),
    ("pyproject.toml", &[".venv", "venv", ".tox", ".mypy_cache", ".pytest_cache", ".ruff_cache"]),
    ("requirements.txt", &[".venv", "venv", ".tox"]),
    ("mix.exs", &["_build", "deps"]),
    ("composer.json", &["vendor"]),
    ("Podfile", &["Pods"]),
];
const BUILD_NAMES: [&str; 6] = ["node_modules", "target", ".venv", "venv", "Pods", "vendor"];

/// id, folder under home, title, clean command, picked, what happens after
type Cache = (&'static str, &'static str, &'static str, Option<&'static [&'static str]>, bool, &'static str);
pub(super) const CACHES: [Cache; 12] = [
    ("npm", ".npm/_cacache", "npm cache", Some(&["npm", "cache", "clean", "--force"]), true, "npm downloads packages again as needed"),
    ("pnpm", "Library/pnpm/store", "pnpm store (unused packages)", Some(&["pnpm", "store", "prune"]), true, "Only packages no project uses are removed"),
    ("yarn", "Library/Caches/Yarn", "Yarn cache", Some(&["yarn", "cache", "clean"]), true, "Yarn downloads packages again as needed"),
    ("bun", ".bun/install/cache", "Bun cache", None, true, "Bun downloads packages again as needed"),
    ("brew", "Library/Caches/Homebrew", "Homebrew downloads", Some(&["brew", "cleanup", "--prune=all", "-s"]), true, "Old versions and downloads go; installed tools stay"),
    ("pip", "Library/Caches/pip", "pip cache", None, true, "pip downloads packages again as needed"),
    ("uv", ".cache/uv", "uv cache", Some(&["uv", "cache", "clean"]), true, "uv downloads packages again as needed"),
    ("cocoapods", "Library/Caches/CocoaPods", "CocoaPods cache", None, true, "pod install downloads them again"),
    ("go", "go/pkg/mod", "Go module cache", Some(&["go", "clean", "-modcache"]), false, "Every Go project downloads its modules again"),
    ("cargo", ".cargo/registry", "Cargo registry", None, false, "Every Rust project downloads its crates again"),
    ("gradle", ".gradle/caches", "Gradle caches", None, false, "The next Gradle build is slow while it downloads again"),
    ("jetbrains", "Library/Caches/JetBrains", "JetBrains caches", None, false, "IDEs re-index projects on next open"),
];

/// The project path an Xcode DerivedData folder's info.plist names
async fn workspace(plist: String) -> String {
    run("/usr/bin/plutil", &["-extract", "WorkspacePath", "raw", "-o", "-", &plist], Duration::from_secs(5)).await.stdout.trim().to_string()
}

/// DerivedData: one folder per Xcode project, named after it; the project's path is in its info.plist
pub(super) async fn derived_data(t: &Tree, h: &str) -> Vec<Item> {
    let base = format!("{h}/Library/Developer/Xcode/DerivedData");
    let Some(bi) = t.find(&base) else { return vec![] };
    let kids: Vec<u32> = t.nodes[bi as usize].kids.iter().copied().filter(|k| t.nodes[*k as usize].size + t.nodes[*k as usize].shared >= MIN_ITEM).collect();
    // each folder's project path from its info.plist, 8 plutil at a time, in folder order
    let plists: Vec<String> = kids.iter().map(|k| format!("{base}/{}/info.plist", t.nodes[*k as usize].name)).collect();
    use futures_util::StreamExt;
    let spaces: Vec<String> = futures_util::stream::iter(plists).map(workspace).buffered(8).collect().await;
    let mut out = vec![];
    for (k, ws) in kids.into_iter().zip(spaces) {
        let n = &t.nodes[k as usize];
        let path = format!("{base}/{}", n.name);
        // only a definite "not there" means gone: a folder macOS won't let Hunt see isn't gone,
        // and looking inside Documents or Desktop without Full Disk Access would ask the user
        let asks = !full_disk_access() && ASKS.iter().any(|a| ws.starts_with(&format!("{h}/{a}/")));
        let gone = !ws.is_empty() && !asks && std::fs::symlink_metadata(&ws).err().is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let name = n.name.rsplit_once('-').map(|x| x.0).unwrap_or(&n.name).to_string();
        out.push(Item {
            id: format!("derived:{}", n.name), group: "xcode", title: format!("{name} build data"), size: n.size, shared: n.shared, path: Some(path), how: How::Delete,
            after: if gone { "Its project is gone, so nothing needs it".into() } else { "Xcode rebuilds it on the next build (slower once)".into() },
            pick: gone || now_ms() - n.mtime * 1000 > 14 * DAY, age: Some(now_ms() - n.mtime * 1000), blocked: None,
        });
    }
    out
}

/// Simulators Xcode no longer has a runtime for
pub(super) async fn simulators(t: &Tree, h: &str, prog: Arc<Progress>) -> Vec<Item> {
    if find_bin("xcrun").is_none() || !Path::new(&format!("{h}/Library/Developer/CoreSimulator/Devices")).exists() { return vec![]; }
    let o = run("/usr/bin/xcrun", &["simctl", "list", "devices", "unavailable", "-j"], Duration::from_secs(20)).await;
    let v: Value = serde_json::from_str(&o.stdout).unwrap_or_default();
    let udids: Vec<String> = v["devices"].as_object().map(|m| m.values().flat_map(|a| a.as_array().cloned().unwrap_or_default()).filter_map(|d| d["udid"].as_str().map(String::from)).collect()).unwrap_or_default();
    if udids.is_empty() { return vec![]; }
    let (size, shared) = sims_free(t, h, &udids, prog).await;
    vec![Item {
        id: "xcode:unavailable".into(), group: "xcode", title: format!("{} simulators with no runtime", udids.len()), path: None, size, shared,
        how: How::Command(vec!["xcrun".into(), "simctl".into(), "delete".into(), "unavailable".into()]),
        after: "Only simulators Xcode can't run any more are removed".into(), pick: true, age: None, blocked: None,
    }]
}

/// What deleting these devices together frees, and what they hold beyond that. One device's
/// `size` misses blocks shared only with another one going too, and adding up their `shared`
/// counts a block once per device: so the devices are walked again as one, the rest left out.
pub(super) async fn sims_free(t: &Tree, h: &str, udids: &[String], prog: Arc<Progress>) -> (u64, u64) {
    let base = format!("{h}/Library/Developer/CoreSimulator/Devices");
    let Some(bi) = t.find(&base) else { return (0, 0) };
    let skip: Vec<String> = t.nodes[bi as usize].kids.iter().map(|k| &*t.nodes[*k as usize].name).filter(|n| !udids.iter().any(|u| u == n)).map(|n| format!("{base}/{n}")).collect();
    let mine: Vec<String> = udids.iter().map(|u| format!("{base}/{u}")).collect();
    let Ok(w) = tokio::task::spawn_blocking(move || walk::walk(&base, &skip, &prog)).await else { return (0, 0) };
    // all they hold: each device's own, plus what's shared between them (counted at the top);
    // of that, hard links with names elsewhere aren't freed (the top's `shared`)
    let held = mine.iter().filter_map(|p| w.find(p)).map(|i| w.nodes[i as usize].size).sum::<u64>() + w.nodes[0].pooled;
    let kept = w.nodes[0].shared.min(held);
    (held - kept, kept)
}

/// What Docker could give back: images no container uses and the build cache
pub(super) async fn docker() -> Vec<Item> {
    let Some(bin) = find_bin("docker") else { return vec![] };
    let o = run(&bin, &["system", "df", "--format", "{{json .}}"], Duration::from_secs(15)).await;
    if o.code != 0 { return vec![]; }
    let mut out = vec![];
    for l in o.stdout.lines() {
        let v: Value = serde_json::from_str(l).unwrap_or_default();
        let size = docker_size(v.str_of("Reclaimable").split(' ').next().unwrap_or(""));
        let (id, title, cmd, after) = match v.str_of("Type") {
            "Images" => ("docker:images", "Docker images no container uses", vec!["docker", "image", "prune", "-a", "-f"], "Docker downloads them again when a container needs one"),
            "Build Cache" => ("docker:build", "Docker build cache", vec!["docker", "builder", "prune", "-a", "-f"], "The next docker build starts from scratch"),
            _ => continue,
        };
        out.push(Item { id: id.into(), group: "docker", title: title.into(), path: None, size, shared: 0, how: How::Command(cmd.into_iter().map(String::from).collect()),
            after: after.into(), pick: false, age: None, blocked: None });
    }
    out
}

/// Docker's sizes: "1.2GB", "512.5MB", "0B" (powers of 1000)
pub fn docker_size(s: &str) -> u64 {
    let i = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let n: f64 = s[..i].parse().unwrap_or(0.0);
    let m = match &s[i..] { "kB" | "KB" => 1e3, "MB" => 1e6, "GB" => 1e9, "TB" => 1e12, _ => 1.0 };
    (n * m).round() as u64
}
