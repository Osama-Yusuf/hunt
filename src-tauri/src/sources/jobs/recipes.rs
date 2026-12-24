//! Recipes: ready-made jobs. The page (js/views/recipes.js) sends an id and its parameters, never a command:
//! `Jobs::recipe` checks each parameter and builds the shell line, so what it shows is what create writes.
//! Tools go in by full path and every parameter through `shq`. A clean uses the tool's own prune or the
//! Trash. What was made is kept in <data>/job-recipes.json, to show, change and remove it later.
use super::*;

pub(super) struct Built {
    pub command: String,
    /// The same thing without changing anything; "" when there is nothing to show first
    pub dry: String,
    /// Tools and folders this Mac lacks, as the page words them
    pub missing: Vec<String>,
    pub note: String,
    /// The PATH it needs
    pub path: String,
}

/// What the demo's made-up Mac has
const DEMO: [&str; 6] = ["pnpm", "npm", "brew", "docker", "git", "xcrun"];

const TRASH: &str = "/usr/bin/trash";
const FIND: &str = "/usr/bin/find";
/// Folders macOS guards: the first run may ask, and cron has nobody to ask
const PRIVATE: [&str; 3] = ["Downloads", "Documents", "Desktop"];
const GUARDED: &str = "macOS guards";

fn one_line(p: &Value, key: &str, what: &str) -> ApiResult<String> {
    let s = p[key].as_str().unwrap_or("").trim();
    if s.is_empty() { return Err(ApiErr::bad(format!("Fill in {what}"))); }
    if s.chars().any(char::is_control) { return Err(ApiErr::bad(format!("Keep {what} on one line"))); }
    Ok(s.to_string())
}

fn num(p: &Value, key: &str, what: &str, max: u64) -> ApiResult<u64> {
    let v = &p[key];
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|n| (1..=max).contains(n))
        .ok_or_else(|| ApiErr::bad(format!("{what}: 1 to {max}")))
}

fn pick<'a>(p: &'a Value, key: &str, of: &[&'a str]) -> ApiResult<&'a str> {
    p[key].as_str().filter(|v| of.contains(v)).ok_or_else(|| ApiErr::bad("Pick one of the choices"))
}

fn path(home: &Path, raw: &str) -> ApiResult<PathBuf> {
    let p = if raw == "~" { home.to_path_buf() } else { expand(home, raw) };
    if !p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir) { return Err(ApiErr::bad("Give a full path, like ~/Projects")); }
    Ok(p)
}

fn text(p: &Path) -> ApiResult<String> {
    p.to_str().filter(|s| !s.chars().any(char::is_control)).map(String::from).ok_or_else(|| ApiErr::bad("That folder's name has characters a job can't carry"))
}

/// A folder of yours to read, resolved: inside home, not home itself, not a dot folder (keys, settings) or ~/Library
fn own_dir(home: &Path, raw: &str) -> ApiResult<PathBuf> {
    let refuse = |why: &str| ApiErr::new(403, format!("Hunt won't schedule that folder: {why}"));
    let real = path(home, raw)?.canonicalize().map_err(|_| refuse("it doesn't exist"))?;
    if !real.is_dir() { return Err(refuse("it isn't a folder")); }
    in_home(home, &real).map_err(refuse)?;
    Ok(real)
}

fn in_home(home: &Path, real: &Path) -> Result<(), &'static str> {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let rel = real.strip_prefix(&home).map_err(|_| "only folders in your home")?;
    let Some(top) = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()) else { return Err("that's your whole home folder") };
    if top.starts_with('.') || top == "Library" { return Err("it holds settings, keys and app data"); }
    Ok(())
}

/// Where a copy goes: it may not exist yet, but the part that does, resolved, is in home or on another volume
fn dest_dir(home: &Path, raw: &str) -> ApiResult<PathBuf> {
    let refuse = |why: &str| ApiErr::new(403, format!("Hunt won't save there: {why}"));
    let p = path(home, raw)?;
    let there = p.ancestors().find(|a| a.exists()).unwrap_or(Path::new("/"));
    let real = there.canonicalize().map_err(io)?;
    let full = match p.strip_prefix(there) { Ok(r) if !r.as_os_str().is_empty() => real.join(r), _ => real.clone() };
    let full: PathBuf = full.components().collect(); // no // or /./ : the job compares it with what pwd says
    if !real.is_dir() { return Err(refuse("it isn't a folder")); }
    if let Ok(r) = full.strip_prefix("/Volumes") {
        // /Volumes/Macintosh HD resolved to / above; a volume that isn't there would become a plain folder
        if real == Path::new("/Volumes") { return Err(refuse(if r.as_os_str().is_empty() { "pick a drive" } else { "that drive isn't connected" })); }
        return Ok(full);
    }
    // iCloud Drive and other synced folders are where backups belong
    let synced = home.canonicalize().is_ok_and(|h| ["Library/Mobile Documents/com~apple~CloudDocs", "Library/CloudStorage"].iter().any(|d| full.starts_with(h.join(d))));
    if !synced { in_home(home, &full).map_err(refuse)?; }
    Ok(full)
}

/// `osascript` with the words as arguments, so nothing in them is ever AppleScript
fn notify(words: &str) -> String {
    format!("/usr/bin/osascript -e 'on run a' -e 'display notification (item 1 of a) with title \"Hunt\"' -e 'end run' -- {words}")
}

/// Things directly in `dir` that match `like` and were left alone for `days`, to the Trash (or only listed). A folder
/// goes whole, and only when nothing inside is newer, it holds no git repository and no disk is mounted in it. `guard`: more shell to pass first
fn trash_old(trash: &str, dir: &str, guard: &str, like: &str, days: u64) -> (String, String) {
    let list = format!(r#"{}{guard}{FIND} "$d" -mindepth 1 -maxdepth 1 {like} -ctime +{days} -exec /bin/sh -c 'x=$({FIND} "$1" \( -ctime -{} ! -name .DS_Store -o -name .git \)) && [ -z "$x" ] && ! /sbin/mount | /usr/bin/grep -qF " on $1"' _ {{}} \; -print"#, same_folder(dir), days + 1);
    (format!("{list}0 | /usr/bin/xargs -0 {trash} -s"), list)
}

/// Shell that sets $d and ends the job when that folder can't be listed, or now leads somewhere else than the folder that was
/// checked. `ls`: when macOS blocks a folder, find would report nothing and the job would look fine
fn same_folder(dir: &str) -> String {
    format!(r#"d={}; /bin/ls "$d" >/dev/null || exit 1; cd "$d" && [ "$(/bin/pwd -P)" = "$d" ] || {{ echo "The folder moved: skipped"; exit 1; }}; "#, shq(dir))
}

/// Shell that ends the job when $d, or a folder above it below home, holds a .git
fn not_a_repo(home: &Path) -> ApiResult<String> {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    Ok(format!(r#"r=$d; while [ "$r" != / ] && [ "$r" != {} ]; do [ ! -e "$r/.git" ] || {{ echo "$r is a git repository: skipped"; exit 1; }}; r=$(/usr/bin/dirname "$r"); done; "#, shq(&text(&home)?)))
}

fn private_note(home: &Path, dirs: &[&Path]) -> String {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    match dirs.iter().find_map(|d| d.strip_prefix(&home).ok()?.components().next().and_then(|c| PRIVATE.iter().find(|p| c.as_os_str() == **p))) {
        Some(p) => format!("{GUARDED} {p} and may ask for access on the first run. If the log says “Operation not permitted”, allow it in System Settings, Privacy & Security, Files and Folders."),
        None => String::new(),
    }
}

/// `find_bin`, then nvm's newest node
pub(super) fn find_tool(tool: &str) -> Option<String> { find_bin(tool).or_else(|| nvm_tool(&home(), tool)) }

pub(super) fn nvm_tool(home: &Path, tool: &str) -> Option<String> {
    let version = |p: &Path| p.file_name()?.to_str()?.strip_prefix('v')?.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>();
    std::fs::read_dir(home.join(".nvm/versions/node")).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.join("bin").join(tool).is_file()).max_by_key(|p| version(p)).map(|p| p.join("bin").join(tool).to_string_lossy().into_owned())
}

/// launchd and cron start with /usr/bin:/bin. The tool's own folder comes first (npm needs the node beside it)
pub(super) fn job_path(tool: &str) -> String {
    let own = Path::new(tool).parent().map(|d| d.to_string_lossy().into_owned()).filter(|d| d.starts_with('/') && !d.contains(':'));
    let mut dirs: Vec<String> = own.into_iter().collect();
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] { if !dirs.iter().any(|x| x == d) { dirs.push(d.into()); } }
    dirs.join(":")
}

impl Jobs {
    fn has(&self, tool: &str, demo: bool) -> bool {
        if demo { return DEMO.contains(&tool); }
        #[cfg(test)]
        if let Some(d) = &self.bins { return d.join(tool).is_file(); }
        find_tool(tool).is_some()
    }

    /// macOS's own trash(1), never one from Homebrew: that one empties the Trash when given -s
    fn trash(&self) -> (String, bool) {
        #[cfg(test)]
        if let Some(d) = &self.bins { let p = d.join("trash"); return (shq(&p.to_string_lossy()), p.is_file()); }
        (TRASH.into(), Path::new(TRASH).is_file())
    }

    /// The commands of recipe `id` with parameters `p`. A bad parameter is refused; a missing tool is listed
    pub(super) fn recipe(&self, id: &str, p: &Value, demo: bool) -> ApiResult<Built> {
        let home = &if demo { PathBuf::from("/Users/demo") } else { self.home.clone() };
        // the demo's folders aren't there to look at
        let own = |raw: &str| if demo { path(home, raw) } else { own_dir(home, raw) };
        let cleanable = |raw: &str| if demo { path(home, raw) } else { clean_dir(home, raw) };
        let dest = |raw: &str| if demo { path(home, raw) } else { dest_dir(home, raw) };
        let mut missing: Vec<String> = vec![];
        let (mut note, mut found) = (String::new(), String::new());
        let mut tool = |t: &'static str| -> String {
            if self.has(t, demo) { found = if demo { format!("/opt/homebrew/bin/{t}") } else { self.tool_path(t) }; return shq(&found); }
            missing.push(t.into());
            t.into()
        };
        let raw_dir = |key: &str| one_line(p, key, "the folder");
        let (command, dry) = match id {
            "folder" | "screenshots" | "xcode" => {
                let days = num(p, "days", "Days", 3650)?;
                let (trash, ok) = self.trash();
                if !ok && !demo { missing.push("macOS 15 or later".into()); }
                let (dir, like) = match id {
                    "folder" => (cleanable(&raw_dir("dir")?)?, "! -name '.*'"),
                    "screenshots" => (own(&raw_dir("dir")?)?, r"-type f \( -name 'Screenshot *' -o -name 'Screen Shot *' -o -name 'Screen Recording *' -o -name 'CleanShot *' \) \( -iname '*.png' -o -iname '*.jp*g' -o -iname '*.heic' -o -iname '*.tiff' -o -iname '*.gif' -o -iname '*.mov' -o -iname '*.mp4' \)"),
                    _ => {
                        let d = home.join("Library/Developer/Xcode/DerivedData");
                        if demo || d.is_dir() { (cleanable(&d.to_string_lossy())?, "! -name '.*'") } else { missing.push("Xcode build data".into()); (d, "! -name '.*'") }
                    }
                };
                note = private_note(home, &[&dir]);
                // clean_dir's rule again at run time: the folder may have become a repository since
                let guard = if id == "screenshots" { String::new() } else { not_a_repo(home)? };
                trash_old(&trash, &text(&dir)?, &guard, like, days)
            }
            "pnpm" => { let t = tool("pnpm"); (format!("{t} store prune"), format!(r#"/usr/bin/du -sh "$({t} store path)""#)) }
            "npm" => {
                let t = tool("npm");
                let how = if pick(p, "what", &["tidy", "all"])? == "all" { "clean --force" } else { "verify" };
                (format!("{t} cache {how}"), format!(r#"/usr/bin/du -sh "$({t} config get cache)""#))
            }
            "uv" => { let t = tool("uv"); (format!("{t} cache prune"), format!(r#"/usr/bin/du -sh "$({t} cache dir)""#)) }
            "go" => {
                let t = tool("go");
                let all = pick(p, "what", &["build", "all"])? == "all";
                (format!("{t} clean -cache{}", if all { " -modcache" } else { "" }),
                    format!(r#"/usr/bin/du -sh "$({t} env GOCACHE)"{}"#, if all { format!(r#" "$({t} env GOMODCACHE)""#) } else { String::new() }))
            }
            "brew-clean" => {
                let (t, days) = (tool("brew"), num(p, "days", "Days", 3650)?);
                (format!("{t} cleanup -s --prune={days}"), format!("{t} cleanup -n -s --prune={days}"))
            }
            "cargo" => {
                let (t, days, d) = (tool("cargo"), num(p, "days", "Days", 3650)?, own(&raw_dir("dir")?)?);
                note = private_note(home, &[&d]);
                let d = text(&d)?;
                // each Cargo.toml with a target folder of its own that no build touched since
                let each = |run: &str| format!(r#"{}{FIND} "$d" -maxdepth 5 \( -name node_modules -o -name .git -o -name target \) -prune -o -type f -name Cargo.toml -print0 | /usr/bin/xargs -0 -n 1 /bin/sh -c 't=$(/usr/bin/dirname "$1")/target; [ -f "$t/CACHEDIR.TAG" ] && [ ! -L "$t" ] || exit 0; x=$({FIND} "$t" -mtime -{days} -print -quit) || exit 1; [ -n "$x" ] || {run}' {t}"#, same_folder(&d));
                (each(r#""$0" clean --manifest-path "$1" --target-dir "$t""#), each(r#"/usr/bin/du -sh "$t""#))
            }
            "docker" => {
                let (t, days) = (tool("docker"), num(p, "days", "Days", 3650)?);
                let all = pick(p, "what", &["build", "all"])? == "all";
                let up = format!(r#"{t} info >/dev/null 2>&1 || {{ echo "Docker isn't running: skipped"; exit 0; }}; "#);
                // Docker's own `until` counts from when a container was made, so one stopped last night could go: ask when each stopped
                let idle = |show: &str| format!(r#"{t} ps -aq --no-trunc --filter status=exited | /usr/bin/xargs {t} inspect --type container -f '{{{{.Id}}}} {{{{.Name}}}} {{{{.State.FinishedAt}}}}' | /usr/bin/awk -v d="$(/bin/date -u -v-{days}d +%Y-%m-%d)" '$3 < d {{{show}}}'"#);
                let prune = |what: &str| format!("{t} {what} prune -f --filter until={}h", days * 24);
                if all {
                    (format!("{up}{} | /usr/bin/xargs {t} container rm && {} && {}", idle("print $1"), prune("image"), prune("builder")),
                        format!(r#"{up}echo "Stopped containers that would go:"; {}; echo; {t} system df"#, idle(r#"print substr($2, 2) "  stopped " substr($3, 1, 10)"#)))
                } else { (format!("{up}{}", prune("builder")), format!("{up}{t} system df")) }
            }
            "simulators" => {
                if !self.has("xcrun", demo) || !(demo || home.join("Library/Developer/CoreSimulator").is_dir()) { missing.push("Xcode simulators".into()); }
                ("/usr/bin/xcrun simctl delete unavailable".into(), "/usr/bin/xcrun simctl list devices unavailable".into())
            }
            "brew-update" => {
                let t = tool("brew");
                let only = if pick(p, "what", &["tools", "all"])? == "all" { note = "An app that needs your password can't update in the background.".into(); "" } else { " --formula" };
                (format!("{t} update && HOMEBREW_NO_ASK=1 {t} upgrade{only} && {t} cleanup"), format!("{t} outdated{only}"))
            }
            "git-fetch" => {
                let (t, d) = (tool("git"), own(&raw_dir("dir")?)?);
                note = private_note(home, &[&d]);
                let d = shq(&text(&d)?);
                // .git is a file in a worktree or a submodule
                let list = format!("/bin/ls {d} >/dev/null || exit 1; {FIND} {d} -maxdepth 5 -name node_modules -prune -o -name .git -prune -print");
                (format!(r#"{list}0 | /usr/bin/xargs -0 -n 1 /bin/sh -c 'cd "$(/usr/bin/dirname "$1")" || exit 1; echo "$PWD"; GIT_TERMINAL_PROMPT=0 "$0" fetch --all --prune --quiet' {t}"#), list)
            }
            "backup" => {
                let (from, to) = (own(&raw_dir("from")?)?, dest(&one_line(p, "to", "where to save")?)?);
                if from.starts_with(&to) || to.starts_with(&from) { return Err(ApiErr::bad("The copy can't be inside the folder it copies, or around it")); }
                note = private_note(home, &[&from, &to]);
                // either one may have become a link to somewhere else since: rsync would follow it, and write over what is there
                let start = format!("{}{}t={}; ", drive(&to)?, same_folder(&text(&from)?), shq(&text(&to)?));
                let still = r#"cd "$t" && [ "$(/bin/pwd -P)" = "$t" ] || { echo "The backup folder moved: skipped"; exit 1; }"#;
                // -E: extended attributes and resource forks. Not in the dry run, where macOS's rsync trips over it
                (format!(r#"{start}/bin/mkdir -p "$t" && {still}; /usr/bin/rsync -aE "$d/" "$t/""#), format!(r#"{start}if [ -e "$t" ]; then {still}; fi; /usr/bin/rsync -anv "$d/" "$t/""#))
            }
            "zip" => {
                let (from, to, keep) = (own(&raw_dir("from")?)?, dest(&one_line(p, "to", "where to save")?)?, num(p, "keep", "Copies to keep", 365)?);
                if to.starts_with(&from) { return Err(ApiErr::bad("Save the archives outside the folder they hold")); }
                let (trash, ok) = self.trash();
                if !ok && !demo { missing.push("macOS 15 or later".into()); }
                note = private_note(home, &[&from, &to]);
                let name = text(Path::new(from.file_name().unwrap_or_default()))?;
                let glob: String = name.chars().flat_map(|c| if r"\*?[]".contains(c) { vec!['\\', c] } else { vec![c] }).collect();
                let (t, up) = (shq(&text(&to)?), shq(&text(from.parent().unwrap_or(Path::new("/")))?));
                // two folders with one name saved to one place keep their own copies
                let (own, own_glob) = { let h = &short_hash(&text(&from)?)[..6]; (format!("{name}-{h}"), format!("{glob}-{h}")) };
                (format!(r#"{}{}/bin/mkdir -p {t} && f={t}/{}-$(/bin/date +%Y-%m-%d).tar.gz && p=$(/usr/bin/mktemp "$f.XXXXXX") && {{ {{ /usr/bin/tar -czf "$p" -C {up} {} && /bin/mv -f "$p" "$f"; }} || {{ /bin/unlink "$p"; exit 1; }}; }} && echo "$f" && {FIND} {t} -maxdepth 1 -type f -name {} | /usr/bin/sort -r | /usr/bin/tail -n +{} | /usr/bin/tr '\n' '\0' | /usr/bin/xargs -0 {trash} -s"#,
                    drive(&to)?, same_folder(&text(&from)?), shq(&own), shq(&format!("./{name}")), shq(&format!("{own_glob}-????-??-??.tar.gz")), keep + 1), format!("/usr/bin/du -sh {up}/{}", shq(&name)))
            }
            "brewfile" => {
                let (t, d) = (tool("brew"), dest(&one_line(p, "to", "where to save")?)?);
                if d.join("Brewfile").exists() { note = "The Brewfile in that folder is replaced on each run.".into(); }
                else { note = private_note(home, &[&d]); }
                let dir = text(&d)?;
                (format!("{}/bin/mkdir -p {} && {t} bundle dump --force --file={}", drive(&d)?, shq(&dir), shq(&format!("{dir}/Brewfile"))), format!("{t} bundle dump --file=-"))
            }
            "site" => {
                let url = one_line(p, "url", "the address")?;
                // notifications name the host alone: the rest of the address can hold a password or a token
                let host = tauri::Url::parse(&url).ok().filter(|u| matches!(u.scheme(), "http" | "https")).and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
                if host.is_empty() && !demo { return Err(ApiErr::bad("Start with https:// or http://")); }
                let curl = format!("/usr/bin/curl -gfsSL --retry 2 -m 20 -o /dev/null --url {}", shq(&url));
                let f = format!(r#""$HOME/Library/Caches/Hunt/site-{}""#, short_hash(&url));
                // one notification when it goes down and one when it is back, none while this Mac is offline
                (format!(r#"/bin/mkdir -p "$HOME/Library/Caches/Hunt"; w=$(/bin/cat {f} 2>/dev/null); if {curl}; then s=up; elif /usr/bin/curl -s -m 10 -o /dev/null http://captive.apple.com; then s=down; else echo "This Mac is offline: skipped"; exit 0; fi; if [ "$s" != "$w" ]; then echo "$(/bin/date) $s"; echo $s > {f}; if [ $s = down ]; then {}; elif [ -n "$w" ]; then {}; fi; fi; [ $s = up ]"#,
                    notify(&shq(&format!("{host} is down"))), notify(&shq(&format!("{host} is back up")))), format!("{curl} -w '%{{http_code}} in %{{time_total}}s\\n'"))
            }
            "cert" => {
                let (raw, days) = (one_line(p, "host", "the site")?, num(p, "days", "Days", 365)?);
                let bare = raw.strip_prefix("https://").unwrap_or(&raw).trim_end_matches('/');
                let (host, port) = bare.split_once(':').unwrap_or((bare, "443"));
                let ok = host.contains('.') && !host.starts_with(['-', '.']) && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) && port.parse::<u16>().is_ok_and(|n| n > 0);
                if !ok && !demo { return Err(ApiErr::bad("Just the site's name, like example.com")); }
                let get = format!(r#"c=$(/usr/bin/perl -e 'alarm 20; exec @ARGV' /usr/bin/openssl s_client -servername {host} -connect {host}:{port} </dev/null 2>/dev/null | /usr/bin/openssl x509 2>/dev/null); [ -n "$c" ] || {{ echo "Couldn't read a certificate from {host}"; exit 1; }}; e=$(echo "$c" | /usr/bin/openssl x509 -noout -enddate); e=${{e#notAfter=}}; echo "{host} is good until $e""#);
                (format!(r#"{get}; echo "$c" | /usr/bin/openssl x509 -noout -checkend {} >/dev/null || {{ {}; exit 1; }}"#, days * 86400, notify(&format!(r#""{host}: the certificate runs out $e""#))), get)
            }
            "awake" => {
                let (hours, what) = (num(p, "hours", "Hours", 24)?, pick(p, "what", &["system", "screen"])?);
                (format!("/usr/bin/caffeinate -i{} -t {}", if what == "screen" { "d" } else { "" }, hours * 3600), String::new())
            }
            // not a job: the test button on the pages that notify
            "notify" => (String::new(), notify("'Notifications from your jobs look like this.'")),
            _ => return Err(ApiErr::bad("Unknown recipe")),
        };
        Ok(Built { command, dry, missing, note, path: job_path(&found) })
    }

    /// The tool's full path. nvm keeps node in a folder no list knows, so its newest is looked for too
    fn tool_path(&self, tool: &str) -> String {
        #[cfg(test)]
        if self.bins.is_some() { return self.bin(tool); }
        find_tool(tool).unwrap_or_else(|| tool.into())
    }

    /// `p` with the recipe's command filled in, and what to remember about it; None when `p` names no recipe.
    /// A new launchd job (`old` is None) gets the PATH and log it needs too
    pub(super) fn with_recipe(&self, p: &Value, old: Option<&Value>) -> ApiResult<Option<(Value, Value)>> {
        if p["recipe"].is_null() { return Ok(None); }
        let (id, params) = (p["recipe"]["id"].as_str().unwrap_or(""), &p["recipe"]["params"]);
        let b = self.recipe(id, params, false)?;
        if !b.missing.is_empty() { return Err(ApiErr::bad(format!("This Mac doesn't have {}", b.missing.join(", ")))); }
        if b.command.is_empty() { return Err(ApiErr::bad("That recipe makes no job")); }
        if old.is_some_and(|j| j["recipe"]["id"] != id) { return Err(ApiErr::bad("That job isn't from this recipe")); }
        let scheduler = old.map_or(&p["scheduler"], |j| &j["kind"]).as_str().unwrap_or("");
        // a cron line has no label of its own: the remembered one names its log
        let label = old.map_or(&p["label"], |j| if j["kind"] == "cron" { &j["recipe"]["label"] } else { &j["label"] }).as_str().unwrap_or("");
        if !valid_label(label) { return Err(ApiErr::bad("A label takes letters, digits, dots, dashes and underscores")); }
        let command = line(&b, scheduler, label)?;
        let mut q = p.clone();
        q["command"] = json!(command);
        if old.is_some() { q["managed"] = json!({ "was": old.map(|j| &j["recipe"]["command"]), "path": b.path }); }
        else if scheduler == "launchd" { q["advanced"] = json!({ "env": { "PATH": b.path }, "log": format!("~/Library/Logs/Hunt/{label}.log") }); }
        Ok(Some((q, json!({ "kind": scheduler, "label": label, "command": command, "id": id, "params": params }))))
    }

    /// The page's live check: the exact command, what is missing, and whether there is a dry run
    pub(super) fn recipe_check(&self, p: &Value, demo: bool) -> ApiResult<Value> {
        let b = self.recipe(p["id"].as_str().unwrap_or(""), &p["params"], demo)?;
        let (scheduler, label) = (p["scheduler"].as_str().unwrap_or("launchd"), p["label"].as_str().filter(|l| valid_label(l)).unwrap_or("dev.hunt.job"));
        let (command, cron) = (line(&b, scheduler, label)?, line(&b, "cron", label).err().map(|e| e.msg));
        let note = if scheduler == "cron" && b.note.starts_with(GUARDED) { "macOS guards this folder: cron can only reach it with Full Disk Access. launchd can ask you.".into() } else { b.note };
        Ok(json!({ "command": command, "path": b.path, "dry": !b.dry.is_empty(), "missing": b.missing, "note": note, "cron": cron }))
    }

    /// Shows what a recipe would do, changing nothing: (script, seconds) for `tryer`, in the job's own environment
    pub(super) fn recipe_dry(&self, p: &Value) -> ApiResult<(String, u64)> {
        let b = self.recipe(p["id"].as_str().unwrap_or(""), &p["params"], false)?;
        if !b.missing.is_empty() { return Err(ApiErr::bad(format!("This Mac doesn't have {}", b.missing.join(", ")))); }
        if b.dry.is_empty() { return Err(ApiErr::bad("There is nothing to show first")); }
        self.try_script(&json!({ "command": b.dry, "advanced": { "env": { "PATH": b.path }, "timeout": 120 } }))
    }

    /// The recipes this Mac can't run, for the front page
    pub(super) fn recipe_missing(&self, demo: bool) -> Vec<&'static str> {
        let mut out: Vec<_> = [("pnpm", "pnpm"), ("npm", "npm"), ("uv", "uv"), ("go", "go"), ("brew-clean", "brew"), ("brew-update", "brew"), ("brewfile", "brew"), ("cargo", "cargo"), ("docker", "docker"), ("git-fetch", "git")]
            .iter().filter(|(_, t)| !self.has(t, demo)).map(|(id, _)| *id).collect();
        if demo { return out; }
        if !self.home.join("Library/Developer/Xcode/DerivedData").is_dir() { out.push("xcode"); }
        if !self.home.join("Library/Developer/CoreSimulator").is_dir() { out.push("simulators"); }
        if !self.trash().1 { out.extend(["folder", "screenshots", "zip"]); if !out.contains(&"xcode") { out.push("xcode"); } }
        out
    }

    fn recipe_file(data: &Path) -> PathBuf { data.join("job-recipes.json") }
    fn read_made(data: &Path) -> std::io::Result<Vec<Value>> {
        match std::fs::read(Self::recipe_file(data)) { Ok(b) => Ok(serde_json::from_slice(&b)?), Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]), Err(e) => Err(e) }
    }
    pub(super) fn recipes_made(data: &Path) -> Vec<Value> { Self::read_made(data).unwrap_or_default() }

    /// Remember a recipe's job (`add`) and forget the one it replaces, or the one now gone. The job itself is already
    /// written, so a failure here only costs the link back to its recipe: `r` then says so
    pub(super) fn remember(&self, data: &Path, r: Value, gone: impl Fn(&Value) -> bool, add: Option<Value>) -> Value {
        let _g = self.recipe_lock.lock().unwrap();
        let write = || -> std::io::Result<()> {
            // one that can't be read is left alone, not replaced
            let old = Self::read_made(data)?;
            let new: Vec<Value> = old.iter().filter(|e| !gone(e)).cloned().chain(add).collect();
            if new == old { return Ok(()); }
            std::fs::create_dir_all(data)?;
            let mut f = tempfile::NamedTempFile::new_in(data)?;
            std::io::Write::write_all(&mut f, &serde_json::to_vec_pretty(&new)?)?;
            f.persist(Self::recipe_file(data)).map(|_| ()).map_err(|e| e.error)
        };
        match write() { Ok(()) => r, Err(e) => json!({ "message": format!("Done, but Hunt couldn't note which recipe this job is from: {e}") }) }
    }

    /// The remembered entry behind a row, if any
    pub(super) fn made_by(e: &Value, j: &Value) -> bool {
        e["kind"] == j["kind"] && if j["kind"] == "cron" { e["command"] == j["program"] } else { j["scope"] == "user" && e["label"] == j["label"] }
    }

    /// Adds `recipe` {id, params, edited} to the rows recipes made; edited: its command was changed since, by hand
    pub(super) fn mark_recipes(data: &Path, jobs: &mut [Value]) {
        let made = Self::recipes_made(data);
        if made.is_empty() { return; }
        for j in jobs {
            let Some(e) = made.iter().rev().find(|e| Self::made_by(e, j)) else { continue };
            let now = if j["kind"] == "cron" { e["command"].as_str().map(String::from) } else { j["args"].as_array().and_then(|a| sh_cmd(a)).map(|c| c.0) };
            j["recipe"] = json!({ "id": e["id"], "params": e["params"], "label": e["label"], "command": e["command"], "edited": j["hasProgram"] == true || now.as_deref() != e["command"].as_str() });
        }
    }
}

/// The demo's answer to a dry run
pub(super) fn demo_dry(p: &Value) -> Value {
    let out = match p["id"].as_str().unwrap_or("") {
        "folder" => "/Users/demo/Downloads/old-installer.dmg\n/Users/demo/Downloads/screen-recording.mov\n/Users/demo/Downloads/invoice-2024.pdf",
        "screenshots" => "/Users/demo/Desktop/Screenshot 2024-05-02 at 10.12.33.png",
        "xcode" => "/Users/demo/Library/Developer/Xcode/DerivedData/Storefront-abcdefgh",
        _ => "Nothing runs in the demo.",
    };
    json!({ "code": 0, "stdout": out, "stderr": "" })
}

/// The line as the scheduler stores it. cron gives no environment and mails what a job prints, so its line sets
/// PATH and writes the log itself. It also reads \\ as \, and cuts a command at 1000 characters: neither may happen
pub(super) fn line(b: &Built, scheduler: &str, label: &str) -> ApiResult<String> {
    if scheduler != "cron" { return Ok(b.command.clone()); }
    let l = format!("export PATH={}; l=\"$HOME/Library/Logs/Hunt/{label}.log\"; /bin/mkdir -p \"${{l%/*}}\"; {{ {} ; }} >>\"$l\" 2>&1", shq(&b.path), b.command);
    if l.contains(r"\\") || l.contains(r"\%") { return Err(ApiErr::bad("cron can't carry a backslash in a name: pick launchd")); }
    if cron_cmd(&l).len() > 990 { return Err(ApiErr::bad("Too long for a cron line: pick launchd")); }
    Ok(l)
}

/// A copy to another drive only runs while that drive is there: mkdir would otherwise make a plain folder
fn drive(to: &Path) -> ApiResult<String> {
    let Ok(r) = to.strip_prefix("/Volumes") else { return Ok(String::new()) };
    let Some(v) = r.components().next() else { return Ok(String::new()) };
    let v = text(&Path::new("/Volumes").join(v))?;
    // a folder can outlive its drive: ask what is mounted
    Ok(format!("/sbin/mount | /usr/bin/grep -qF {} || {{ echo {}; exit 1; }}; ", shq(&format!(" on {v} (")), shq(&format!("{v} isn't connected"))))
}
