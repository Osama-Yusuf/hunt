//! Browse apps: installs a self-hosted app as an ordinary Compose stack.
//!
//! Each app is a compose file in apps/ plus its row in catalog.json. The compose file is copied as it
//! is; everything you choose or Hunt generates goes into the .env beside it, readable by you only. So
//! no input ever reaches YAML, and the folder works with plain `docker compose` too.
//! An install that fails or is cancelled takes back what it made: containers, volumes that weren't
//! there before, images it pulled, and its folder.
use super::*;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::sync::OnceLock;
use tokio::sync::watch;

#[derive(Deserialize)]
struct Port { key: String, label: String, default: u16 }

#[derive(Deserialize)]
struct Ask { key: String, label: String, #[serde(default)] default: String, #[serde(default)] folder: bool, #[serde(default)] not: String }

#[derive(Deserialize)]
struct App {
    id: String,
    name: String,
    /// compressed download, MB
    size: u64,
    ports: Vec<Port>,
    #[serde(default)] ask: Vec<Ask>,
    #[serde(default)] secrets: Vec<String>,
    /// [user, the secret's key]
    login: Option<(String, String)>,
    /// what Open goes to
    #[serde(default)] path: String,
    /// what answers once it's up, when that isn't `path`
    #[serde(default)] probe: String,
    #[serde(default)] connect: String,
    #[serde(default)] notes: Vec<String>,
    wait: Option<u64>,
}

macro_rules! compose_files { ($($id:literal)*) => { &[$(($id, include_str!(concat!("apps/", $id, ".yaml")))),*] } }
const COMPOSE: &[(&str, &str)] = compose_files!("postgres" "mysql" "redis" "mongodb" "rustfs" "adminer" "rabbitmq" "meilisearch"
    "mailpit" "it-tools" "excalidraw" "n8n" "gitea" "vaultwarden" "stirling-pdf" "actual" "memos" "paperless" "changedetection"
    "searxng" "jellyfin" "navidrome" "audiobookshelf" "immich" "uptime-kuma" "grafana" "prometheus" "dozzle" "open-webui" "qdrant");
const CATALOG: &str = include_str!("apps/catalog.json");
const PULL_STALL: Duration = Duration::from_secs(120);

fn catalog() -> &'static [App] {
    static C: OnceLock<Vec<App>> = OnceLock::new();
    C.get_or_init(|| serde_json::from_str(CATALOG).expect("catalog.json"))
}
fn app(id: &str) -> ApiResult<&'static App> { catalog().iter().find(|a| a.id == id).ok_or_else(|| ApiErr::gone("Hunt doesn't have that app")) }

type Env = Vec<(String, String)>;
fn value<'a>(env: &'a Env, key: &str) -> &'a str { env.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v) }

impl App {
    fn yaml(&self) -> &'static str { COMPOSE.iter().find(|(id, _)| *id == self.id).map_or("", |(_, y)| y) }
    /// Databases answer through their own healthcheck; everything else is a page
    fn page(&self) -> bool { !self.yaml().contains("healthcheck:") }
    fn probe(&self) -> &str { if self.probe.is_empty() { if self.path.is_empty() { "/" } else { &self.path } } else { &self.probe } }
}

/// The image a compose file's line names. One built from a variable is Compose's to work out.
fn image_of(line: &str) -> Option<&str> {
    line.trim().strip_prefix("image:")?.split_whitespace().next().map(|i| i.trim_matches(['"', '\''])).filter(|i| !i.is_empty() && !i.contains('$'))
}
fn images(yaml: &str) -> Vec<&str> { yaml.lines().filter_map(image_of).collect() }

/// ("ghcr.io/a/b", "1.2") or ("a/b", "sha256:...")
fn split_ref(image: &str) -> (&str, &str) {
    if let Some(x) = image.split_once('@') { return x; }
    match image.rsplit_once(':') { Some((r, t)) if !t.contains('/') => (r, t), _ => (image, "latest") }
}

/// The catalog's newer version of an image: same repo, same variant, same major version. A new major
/// can need a migration (databases above all), so that stays your move.
fn newer(image: &str, yaml: &'static str) -> Option<&'static str> {
    fn parts(tag: &str) -> Option<(Vec<u64>, &str)> {
        let t = tag.strip_prefix('v').unwrap_or(tag);
        let (nums, rest) = t.split_at(t.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(t.len()));
        // a build hash says nothing about the variant
        let hash = rest.len() > 7 && rest[1..].bytes().all(|b| b.is_ascii_hexdigit());
        Some((nums.split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?, if hash { "" } else { rest }))
    }
    let (repo, tag) = split_ref(image);
    let have = parts(tag)?;
    images(yaml).into_iter().find(|i| {
        let (r, t) = split_ref(i);
        r == repo && parts(t).is_some_and(|new| new.1 == have.1 && new.0[0] == have.0[0] && new.0 > have.0)
    })
}

/// A compose file with its images moved to the catalog's versions; the rest of your edits stay
fn bump(text: &str, yaml: &'static str) -> Option<String> {
    let out: String = text.split_inclusive('\n').map(|l| match image_of(l).and_then(|i| Some((i, newer(i, yaml)?))) {
        Some((old, new)) => l.replacen(old, new, 1),
        None => l.to_string(),
    }).collect();
    (out != text).then_some(out)
}

/// One value in Compose's .env syntax. Callers reject control characters and backslashes.
fn quote(v: &str) -> String {
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./:@+-".contains(&b)) { v.into() }
    else if !v.contains('\'') { format!("'{v}'") }
    else { format!("\"{}\"", v.replace('"', "\\\"").replace('$', "\\$")) }
}
fn unquote(v: &str) -> String {
    let v = v.trim();
    if let Some(x) = v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) { return x.into(); }
    if let Some(x) = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')) { return x.replace("\\\"", "\"").replace("\\$", "$"); }
    v.into()
}
fn write_env(env: &Env) -> String {
    let mut out = String::from("# Written by Hunt, readable by you only. It holds passwords: don't share it.\n");
    for (k, v) in env { out.push_str(&format!("{k}={}\n", quote(v))); }
    out
}
fn read_env(text: &str) -> Env {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), unquote(v))).collect()
}

/// New values in an old .env: what you added to it stays, comments too
fn merge_env(old: &str, env: &Env) -> String {
    let key = |l: &str| l.split_once('=').map(|(k, _)| k.trim().to_string());
    let mut out: String = old.lines().map(|l| match key(l).and_then(|k| env.iter().find(|(x, _)| *x == k)) {
        Some((k, v)) => format!("{k}={}\n", quote(v)),
        None => format!("{l}\n"),
    }).collect();
    for (k, v) in env.iter().filter(|(k, _)| !old.lines().any(|l| key(l).as_ref() == Some(k))) { out.push_str(&format!("{k}={}\n", quote(v))); }
    out
}
/// Written beside the file and moved over it, so a full disk can't cost you the old one
fn replace_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // a name of its own: a compose.new may be yours
    let new = path.with_file_name(format!(".hunt-{:016x}", rand_id()));
    let r = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)
        .and_then(|mut f| f.write_all(text.as_bytes())).and_then(|_| std::fs::rename(&new, path));
    if r.is_err() { let _ = std::fs::remove_file(&new); }
    r
}

fn rand_id() -> u64 {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 8];
    let _ = ring::rand::SystemRandom::new().fill(&mut b);
    u64::from_ne_bytes(b)
}

/// 24 letters and digits, about 142 bits
fn secret() -> ApiResult<String> {
    use ring::rand::SecureRandom;
    const ABC: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::new();
    while out.len() < 24 {
        let mut b = [0u8; 32];
        ring::rand::SystemRandom::new().fill(&mut b).map_err(|_| err(500, "macOS gave no random bytes for a password"))?;
        out.extend(b.iter().filter(|b| **b < 248).map(|b| ABC[(*b % 62) as usize] as char)); // 248 = 4 * 62, so no letter is likelier
    }
    out.truncate(24);
    Ok(out)
}

/// A Compose project name, which is also a folder name
fn name_ok(n: &str) -> bool {
    n.len() <= 40 && n.as_bytes().first().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// What's wrong with an answer
fn answer_error(a: &Ask, v: &str, demo: bool) -> Option<String> {
    if a.folder {
        if v.is_empty() { return Some("Pick a folder".into()); }
        if v.chars().any(|c| c.is_control() || c == '\\') { return Some("Docker can't use a folder with this name".into()); }
        if !demo && !(v.starts_with('/') && Path::new(v).is_dir()) { return Some("That folder isn't there".into()); }
        return None;
    }
    let ok = v.len() <= 32 && v.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !ok { return Some("Letters, digits and _, starting with a letter".into()); }
    (v == a.not).then(|| format!("{v} is reserved, pick another"))
}

fn timezone() -> String {
    std::fs::read_link("/etc/localtime").ok().and_then(|p| p.to_str()?.split_once("zoneinfo/").map(|x| x.1.to_string())).unwrap_or_else(|| "UTC".into())
}

/// This Mac's name on the network, for apps that build links to themselves: it outlives an address
async fn network_host(demo: bool) -> String {
    if demo { return "my-mac.local".into(); }
    let name = run("/usr/sbin/scutil", &["--get", "LocalHostName"], secs(5)).await.stdout.trim().to_string();
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') { return format!("{name}.local"); }
    crate::phone::lan_ip().unwrap_or_else(|| "localhost".into())
}

/// Can a listener take this port on localhost and on the network? Three addresses, because macOS
/// lets 127.0.0.1 share a port with something that already has the wildcard.
fn bindable(port: u16) -> bool {
    ["127.0.0.1", "0.0.0.0", "::"].iter().all(|a| std::net::TcpListener::bind((*a, port)).is_ok())
}

/// `${KEY}` filled in from the .env
fn fill(text: &str, env: &Env) -> String { env.iter().fold(text.to_string(), |t, (k, v)| t.replace(&format!("${{{k}}}"), v)) }

/// "DB_PASSWORD" reads as "Db password"; the key itself is what .env calls it
fn label(key: &str) -> String {
    let words = key.to_lowercase().replace('_', " ").replace("db ", "").replace("mq ", "").replace("redis ", "");
    let mut c = words.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Download progress over the layers of one image, from the Engine's JSON lines
#[derive(Default)]
struct Pull { layers: HashMap<String, (u64, u64)>, unpacking: bool }
impl Pull {
    fn line(&mut self, v: &Value) -> Result<(), String> {
        if let Some(e) = v["errorDetail"]["message"].as_str().or(v["error"].as_str()) { return Err(e.into()); }
        let id = v.str_of("id");
        match v.str_of("status") {
            "Downloading" => {
                let (cur, total) = (v["progressDetail"]["current"].as_u64().unwrap_or(0), v["progressDetail"]["total"].as_u64().unwrap_or(0));
                self.layers.insert(id.into(), (cur, total.max(cur)));
                self.unpacking = false;
            }
            "Download complete" | "Pull complete" => if let Some(l) = self.layers.get_mut(id) { l.0 = l.1; },
            "Extracting" => self.unpacking = self.layers.values().all(|l| l.0 == l.1),
            _ => {}
        }
        Ok(())
    }
    fn bytes(&self) -> (u64, u64) { self.layers.values().fold((0, 0), |a, l| (a.0 + l.0, a.1 + l.1)) }
}

/// Docker's words for a failed pull, with what to do about it
fn explain(msg: &str) -> String {
    let m = msg.to_lowercase();
    if m.contains("toomanyrequests") || m.contains("rate limit") { "Docker Hub's download limit is reached. Run docker login in a terminal, or try again in a few hours.".into() }
    else if m.contains("no space left") { "Docker is out of disk space. Free some with Clean up in this tab, or give Docker more room in its settings.".into() }
    else if m.contains("no such host") || m.contains("i/o timeout") || m.contains("network is unreachable") || m.contains("connection refused") { format!("Docker can't reach the download server. Check your connection and retry. ({msg})") }
    else { msg.into() }
}

#[derive(Clone)]
struct View { step: &'static str, text: String, fraction: f64, state: &'static str, error: String, result: Value }

struct Job { app: &'static str, name: String, id: String, view: Mutex<View>, cancel: watch::Sender<bool> }
impl Job {
    /// The bar only moves forward
    fn at(&self, step: &'static str, text: impl Into<String>, fraction: f64) {
        let mut v = self.view.lock().unwrap();
        (v.step, v.text, v.fraction) = (step, text.into(), fraction.clamp(v.fraction, 1.0));
    }
    fn end(&self, state: &'static str, error: String, result: Value) {
        let mut v = self.view.lock().unwrap();
        (v.state, v.error, v.result) = (state, error, result);
    }
    fn json(&self) -> Value {
        let v = self.view.lock().unwrap().clone();
        json!({ "app": self.app, "name": self.name, "id": self.id, "step": v.step, "text": v.text, "fraction": v.fraction, "state": v.state, "error": v.error, "result": v.result })
    }
    fn running(&self) -> bool { self.view.lock().unwrap().state == "running" }
}

#[derive(Default)]
pub struct Market {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
    /// checking a plan and writing its folder happen as one, so two installs can't take one port
    planning: tokio::sync::Mutex<()>,
    compose_ok: std::sync::atomic::AtomicBool,
    /// demo installs: stack -> .env
    demo: Mutex<HashMap<String, Env>>,
}

struct Plan { app: &'static App, name: String, dir: PathBuf, reuse: bool, env: Env, problem: Option<String>, view: Value }

/// What an install made, so it can be taken back
struct Made { fresh: bool, engine: String, old_env: String, started: std::sync::atomic::AtomicBool, pulled: Mutex<Vec<String>> }

/// Kills the docker CLI and the compose plugin it started, unless it ended on its own
struct Group(Option<i32>);
impl Drop for Group { fn drop(&mut self) { if let Some(g) = self.0 { unsafe { libc::kill(-g, libc::SIGKILL); } } } }

fn same_engine(env: &Env, engine: &str) -> bool { value(env, "HUNT_ENGINE") == engine }
fn elsewhere(name: &str) -> String { format!("{name} was installed in another Docker app, and its data is there. Switch back to that one first") }
fn root(c: &Ctx) -> PathBuf { c.data.join("apps") }
/// The volumes a compose file declares
fn volume_keys(text: &str) -> Vec<&str> {
    text.lines().skip_while(|l| !l.starts_with("volumes:")).skip(1).take_while(|l| l.is_empty() || l.starts_with([' ', '#']))
        .filter_map(|l| l.strip_prefix("  ")).filter(|l| !l.starts_with([' ', '#'])).filter_map(|l| l.split_once(':').map(|x| x.0)).collect()
}
/// Could this stack have data to keep? Only a file that is still exactly Hunt's, with no volumes, says no
fn has_data(text: &str, app: &App) -> bool { text != app.yaml() || app.yaml().lines().any(|l| l == "volumes:") }

impl Containers {
    /// The .env of an app Hunt installed, and which app it is
    fn installed(&self, c: &Ctx, name: &str) -> Option<(&'static App, Env)> {
        if !name_ok(name) { return None; }
        let env = if c.demo { self.market.demo.lock().unwrap().get(name)?.clone() } else { read_env(&std::fs::read_to_string(root(c).join(name).join(".env")).ok()?) };
        Some((app(value(&env, "HUNT_APP")).ok()?, env))
    }
    fn must_be_installed(&self, c: &Ctx, name: &str) -> ApiResult<(&'static App, Env)> {
        self.installed(c, name).ok_or_else(|| ApiErr::gone("Hunt didn't install that one"))
    }
    /// Names of every app folder, running or not
    fn folders(&self, c: &Ctx) -> Vec<String> {
        if c.demo { return self.market.demo.lock().unwrap().keys().cloned().collect(); }
        let mut v: Vec<String> = std::fs::read_dir(root(c)).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| name_ok(n)).collect();
        v.sort();
        v
    }

    fn compose_text(&self, c: &Ctx, name: &str, app: &App) -> String {
        if c.demo { None } else { std::fs::read_to_string(root(c).join(name).join("compose.yaml")).ok() }.unwrap_or_else(|| app.yaml().into())
    }

    /// What the page needs to show an installed app: no secret is in here
    fn app_info(&self, c: &Ctx, name: &str, app: &App, env: &Env) -> Value {
        let page = |host: &str| format!("http://{host}:{}{}", value(env, "PORT"), app.path);
        let lan = (value(env, "BIND") == "0.0.0.0").then(|| if c.demo { Some("192.168.1.20".into()) } else { crate::phone::lan_ip() }).flatten();
        json!({
            "id": app.id, "app": app.name, "name": name, "port": value(env, "PORT"), "folder": root(c).join(name).to_string_lossy(),
            "url": app.page().then(|| page("localhost")),
            "lan": lan.map(|ip| if app.page() { page(&ip) } else { format!("{ip}:{}", value(env, "PORT")) }),
            "user": app.login.as_ref().map(|l| fill(&l.0, env)).filter(|u| !u.is_empty()),
            "secret": app.login.as_ref().map(|l| label(&l.1)),
            "connect": match &app.connect { x if x.is_empty() => json!(false), x if app.secrets.iter().any(|k| x.contains(k)) => json!(true), x => json!(fill(x, env)) },
            "data": has_data(&self.compose_text(c, name, app), app),
            "notes": app.notes,
        })
    }

    /// Hunt's own stacks get their app; any whose image is behind the catalog says so
    pub(super) fn mark_apps(&self, c: &Ctx, out: &mut Value) {
        for s in out["stacks"].as_array_mut().into_iter().flatten() {
            let name = s.str_of("name").to_string();
            if !c.demo && s["dir"].as_str().map(Path::new) != Some(&root(c).join(&name)) { continue; }
            let Some((app, env)) = self.installed(c, &name) else { continue };
            let mut info = self.app_info(c, &name, app, &env);
            info["update"] = json!(s["services"].as_array().into_iter().flatten().any(|x| newer(x.str_of("image"), app.yaml()).is_some()));
            s["app"] = info;
        }
        let jobs: Vec<Value> = self.market.jobs.lock().unwrap().values().filter(|j| j.running()).map(|j| j.json()).collect();
        if !jobs.is_empty() { out["installs"] = json!(jobs); }
    }

    /// Before Update pulls: move the compose file's images to the catalog's versions
    pub(super) fn update_compose(&self, c: &Ctx, name: &str) -> ApiResult<()> {
        let file = root(c).join(name).join("compose.yaml");
        let Some((app, _)) = self.installed(c, name).filter(|_| !c.demo) else { return Ok(()) };
        let text = std::fs::read_to_string(&file).map_err(|e| err(500, format!("Can't read {}: {e}", file.display())))?;
        if let Some(new) = bump(&text, app.yaml()) { replace_private(&file, &new).map_err(|e| err(500, format!("Can't update {}: {e}", file.display())))?; }
        Ok(())
    }

    /// The variables of an app's .env. Compose lets the shell's win, so a stray PORT must not reach it
    pub(super) fn env_keys(&self, c: &Ctx, name: &str) -> Vec<String> {
        let own = self.installed(c, name).map(|x| x.1).unwrap_or_default().into_iter().map(|x| x.0);
        own.chain(["COMPOSE_FILE", "COMPOSE_PROJECT_NAME", "COMPOSE_PROFILES", "COMPOSE_ENV_FILES", "COMPOSE_DISABLE_ENV_FILE"].map(String::from)).collect()
    }

    /// Can this Mac run apps right now? What's missing, if not
    async fn docker_ready(&self, c: &Ctx) -> Result<(), (&'static str, &'static str)> {
        if c.demo { return Ok(()); }
        let bin = find_bin("docker");
        if self.connect().await.is_none() {
            return Err(if bin.is_some() { ("stopped", "Docker isn't running") } else { ("missing", "Docker isn't installed") });
        }
        let Some(bin) = bin else { return Err(("cli", "The docker command isn't installed")) };
        let ok = &self.market.compose_ok;
        if !ok.load(std::sync::atomic::Ordering::Relaxed) {
            if run(&bin, &["compose", "version"], secs(15)).await.code != 0 { return Err(("compose", "Docker Compose isn't installed")); }
            ok.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }

    /// Who has a port, or None when it's free
    fn port_user(&self, c: &Ctx, port: u16, me: &str) -> Option<String> {
        if let Some(p) = c.ports().iter().find(|p| p["port"] == json!(port)) {
            return Some(p["scriptPath"].as_str().filter(|s| *s != "/").map(|s| crate::util::basename(s).to_string())
                .or_else(|| p["appName"].as_str().map(String::from)).unwrap_or_else(|| p.str_of("procName").to_string()));
        }
        let last = self.last();
        if let Some(x) = last.as_ref().and_then(|l| l["containers"].as_array()?.iter().find(|x| x["ports"].as_array().is_some_and(|a| a.contains(&json!(port))))) { return Some(x.str_of("name").into()); }
        // a stopped app of ours wants its port back when it starts, and one being installed is about to take it
        let here = |n: &str| last.as_ref().and_then(|l| l["stacks"].as_array()).is_some_and(|a| a.iter().any(|s| s.str_of("name") == n))
            || self.market.jobs.lock().unwrap().get(n).is_some_and(|j| j.running());
        for n in self.folders(c).iter().filter(|n| *n != me && here(n)) {
            if let Some((app, env)) = self.installed(c, n) { if app.ports.iter().any(|p| value(&env, &p.key) == port.to_string()) { return Some(n.clone()); } }
        }
        (!c.demo && !bindable(port)).then(|| "another program".into())
    }

    /// Everything an install would do, checked. Writes nothing.
    async fn plan(&self, c: &Ctx, p: &Value) -> ApiResult<Plan> {
        let app = app(p.str_of("app"))?;
        let engine = self.engine(c).await?;
        if self.last().is_none() { let _ = self.scan(c).await; }
        let last = self.last().unwrap_or_default();
        let list = |k: &str| last[k].as_array().cloned().unwrap_or_default();
        let (stacks, volumes, containers, folders) = (list("stacks"), list("volumes"), list("containers"), self.folders(c));
        let live = |n: &str| stacks.iter().any(|s| s.str_of("name") == n);
        let here = |n: &str| folders.iter().any(|f| f == n).then(|| self.installed(c, n)).flatten();
        let mine = |n: &str| !live(n) && here(n).is_some_and(|(a, e)| a.id == app.id && same_engine(&e, &engine));
        let taken = |n: &str| -> Option<String> {
            if self.market.jobs.lock().unwrap().get(n).is_some_and(|j| j.running()) { Some(format!("{n} is being installed right now")) }
            else if live(n) { Some(format!("There is already a stack called {n}")) }
            else if mine(n) { None }
            else if here(n).is_some_and(|(_, e)| !same_engine(&e, &engine)) { Some(elsewhere(n)) }
            else if folders.iter().any(|f| f == n) || (!c.demo && root(c).join(n).symlink_metadata().is_ok()) { Some(format!("Hunt already has a folder called {n}")) }
            else if volumes.iter().any(|v| v.str_of("name").starts_with(&format!("{n}_")) || v.str_of("project") == n) { Some(format!("Volumes from another {n} are still here. Pick another name so they stay untouched")) }
            else { containers.iter().any(|x| x.str_of("name") == n).then(|| format!("There is already a container called {n}")) }
        };
        // data from last time comes first, whatever you called it
        let kept = folders.iter().filter(|n| p["fresh"] != true && mine(n)).min_by_key(|n| **n != app.id).cloned();
        let free = || kept.clone().into_iter().chain([app.id.clone()]).chain((2..).map(|i| format!("{}-{i}", app.id))).find(|n| taken(n).is_none() && (!mine(n) || p["fresh"] != true)).unwrap_or_default();
        let name = match p["name"].as_str().map(str::trim) { Some(n) if !n.is_empty() => n.to_string(), _ => free() };
        let name_error = if name_ok(&name) { taken(&name) } else { Some("Lowercase letters, digits, - and _, up to 40".into()) };
        let reuse = name_error.is_none() && mine(&name);
        let old = if reuse { self.installed(c, &name).map(|x| x.1).unwrap_or_default() } else { vec![] };
        let mut problem = name_error.clone();

        let mut env: Env = vec![("HUNT_APP".into(), app.id.clone()), ("HUNT_ENGINE".into(), engine.clone())];
        let network = p["network"].as_bool().unwrap_or(value(&old, "BIND") == "0.0.0.0");
        env.push(("BIND".into(), if network { "0.0.0.0" } else { "127.0.0.1" }.into()));
        let mut used = BTreeSet::new();
        let mut ports = vec![];
        for port in &app.ports {
            let asked = match &p["ports"][&port.key] { Value::Null => None, v => Some(v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()).and_then(|n| u16::try_from(n).ok()).unwrap_or(0)) };
            let want = asked.unwrap_or_else(|| value(&old, &port.key).parse().unwrap_or(port.default));
            let user = |n: u16| if used.contains(&n) { Some("this app's other port".into()) } else { self.port_user(c, n, &name) };
            let next = |from: u16| (from.max(1024)..=65535).chain(1024..from.max(1024)).find(|n| user(*n).is_none());
            let by = if want < 1024 { None } else { user(want) };
            let error = if want < 1024 { Some("A port from 1024 to 65535".to_string()) } else { by.as_ref().map(|b| format!("Port {want} is used by {b}")) };
            // a default that's taken moves over quietly; one you typed is yours to change
            let moved = if asked.is_none() && by.is_some() { next(want) } else { None };
            let (value, note, error) = match moved { Some(n) => (n, error, None), None => (want, None, error) };
            let suggest = error.as_ref().and_then(|_| next(want));
            if problem.is_none() { problem = error.clone(); }
            used.insert(value);
            env.push((port.key.clone(), value.to_string()));
            ports.push(json!({ "key": port.key, "label": port.label, "value": value, "note": note, "error": error, "suggest": suggest }));
        }
        let mut asks = vec![];
        for a in &app.ask {
            let kept = value(&old, &a.key);
            // a user or database name is baked into the kept data; a folder can move
            let locked = reuse && !a.folder && !kept.is_empty();
            let v = if locked { kept } else { p["answers"][&a.key].as_str().map(str::trim).unwrap_or(if kept.is_empty() { &a.default } else { kept }) };
            let error = answer_error(a, v, c.demo);
            if problem.is_none() { problem = error.as_ref().map(|e| format!("{}: {e}", a.label)); }
            env.push((a.key.clone(), v.to_string()));
            asks.push(json!({ "key": a.key, "value": v, "locked": locked, "error": error }));
        }
        if app.yaml().contains("${APP_HOST}") { env.push(("APP_HOST".into(), if network { network_host(c.demo).await } else { "localhost".into() })); }
        if app.yaml().contains("${TZ}") { env.push(("TZ".into(), timezone())); }
        for k in &app.secrets {
            let kept = value(&old, k);
            env.push((k.clone(), if kept.is_empty() { secret()? } else { kept.into() }));
        }
        let dir = root(c).join(&name);
        let mut lost = vec![];
        let compose = if reuse && !c.demo {
            let text = std::fs::read_to_string(dir.join("compose.yaml")).unwrap_or_else(|e| { problem.get_or_insert(format!("Can't read {}/compose.yaml: {e}", dir.display())); String::new() });
            lost = volume_keys(&text).into_iter().filter(|k| !volumes.iter().any(|v| v.str_of("name") == format!("{name}_{k}"))).map(String::from).collect();
            text
        } else { app.yaml().into() };
        let shown: Vec<String> = env.iter().map(|(k, v)| format!("{k}={}", if app.secrets.contains(k) { if reuse { "(kept from before)".into() } else { "(generated when you install)".into() } } else { quote(v) })).collect();
        let view = json!({
            "app": app.id, "name": name, "nameError": name_error, "reuse": reuse, "lost": lost, "ports": ports, "asks": asks, "network": network,
            "compose": compose, "env": shown.join("\n"), "folder": dir.to_string_lossy(), "images": images(&compose), "size": app.size, "problem": problem,
        });
        Ok(Plan { app, name, dir, reuse, env, problem, view })
    }

    /// One attempt at an install: a retry under the same name is another one
    fn job(&self, p: &Value) -> ApiResult<Arc<Job>> {
        self.market.jobs.lock().unwrap().get(p.str_of("name")).filter(|j| j.id == p.str_of("id")).cloned().ok_or_else(|| ApiErr::gone("That install is gone"))
    }

    pub(super) async fn market_action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        let stack = p.str_of("name");
        source_action! { name;
            "apps" => {
                let docker = self.docker_ready(c).await;
                let stacks = self.scan(c).await.map(|l| l["stacks"].clone()).unwrap_or_default();
                let engine = self.engine(c).await.unwrap_or_default();
                let installed: Vec<Value> = self.folders(c).iter().filter_map(|n| {
                    let (app, env) = self.installed(c, n)?;
                    if !engine.is_empty() && !same_engine(&env, &engine) { return None; } // its data is in another Docker
                    let mut i = self.app_info(c, n, app, &env);
                    let s = stacks.as_array().into_iter().flatten().find(|s| s.str_of("name") == n && (c.demo || Path::new(s.str_of("dir")) == root(c).join(n)));
                    i["state"] = json!(match s {
                        _ if docker.is_err() => "unknown",
                        None => "kept",
                        Some(s) if s["running"].as_u64() == Some(0) => "stopped",
                        Some(s) if s["running"] == s["total"] => "running",
                        _ => "partial",
                    });
                    Some(i)
                }).collect();
                Ok(json!({ "apps": serde_json::from_str::<Value>(CATALOG).unwrap_or_default(), "installed": installed,
                    "docker": docker.err().map(|(kind, reason)| json!({ "kind": kind, "reason": reason })) }))
            }
            "appPlan" => Ok(self.plan(c, p).await?.view),
            "appFolder" => {
                if c.demo { return Ok(json!({ "path": format!("{}/Movies", home().display()) })); }
                Ok(match crate::util::choose_folder("Pick a folder for the app to read").await { Some(f) => json!({ "path": f.trim_end_matches('/') }), None => json!({ "cancelled": true }) })
            }
            "appInstall" => self.install(c, p).await,
            "appProgress" => Ok(self.job(p)?.json()),
            "appCancel" => {
                self.job(p)?.cancel.send_replace(true);
                Ok(json!({}))
            }
            // asked for one stack at a time, only when you press Show or Copy
            "appSecrets" => {
                let (app, env) = self.must_be_installed(c, stack)?;
                Ok(json!({
                    "secrets": app.secrets.iter().map(|k| json!({ "key": k, "label": label(k), "value": value(&env, k) })).collect::<Vec<_>>(),
                    "secret": app.login.as_ref().map(|l| value(&env, &l.1)),
                    "connect": (!app.connect.is_empty()).then(|| fill(&app.connect, &env)),
                }))
            }
            "appUninstall" => self.uninstall(c, stack, p["data"] == true, p["kept"] == true).await,
        }
    }

    async fn install(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        self.docker_ready(c).await.map_err(|(_, m)| err(400, m))?;
        let _one = self.market.planning.lock().await;
        *self.df.lock().unwrap() = None; // names, volumes and ports as they are now
        let _ = self.scan(c).await;
        let plan = self.plan(c, p).await?;
        if let Some(e) = plan.problem { return Err(err(400, e)); }
        // what you saw is what gets installed: old data never comes back unannounced, or the other way round
        if p["reuse"].as_bool().is_some_and(|r| r != plan.reuse) { return Err(err(409, "Things changed since this page opened. Check it and install again")); }
        if !c.demo { self.unclaimed(&plan.name, plan.reuse).await?; }
        let text = plan.view.str_of("compose").to_string();
        let mut old_env = String::new();
        if !c.demo {
            let fail = |e: std::io::Error| err(500, format!("Can't write {}: {e}", plan.dir.display()));
            let mut folder = std::fs::DirBuilder::new();
            folder.mode(0o700);
            // a new app's folder must not exist yet: it is deleted again if the install doesn't work out
            if !plan.reuse { folder.recursive(true).create(root(c)).and_then(|_| folder.recursive(false).create(&plan.dir)).map_err(fail)?; }
            let env_file = plan.dir.join(".env");
            if plan.reuse {
                old_env = std::fs::read_to_string(&env_file).map_err(fail)?;
                replace_private(&env_file, &merge_env(&old_env, &plan.env)).map_err(fail)?;
            } else if let Err(e) = replace_private(&env_file, &write_env(&plan.env)).and_then(|_| replace_private(&plan.dir.join("compose.yaml"), &text)) {
                let _ = std::fs::remove_dir_all(&plan.dir);
                return Err(fail(e));
            }
        }
        let job = Arc::new(Job {
            app: &plan.app.id, name: plan.name.clone(), id: format!("{:016x}", rand_id()), cancel: watch::Sender::new(false),
            view: Mutex::new(View { step: "pull", text: "Getting ready".into(), fraction: 0.0, state: "running", error: String::new(), result: Value::Null }),
        });
        let id = job.id.clone();
        {
            let mut jobs = self.market.jobs.lock().unwrap();
            if jobs.len() > 50 { jobs.retain(|_, j| j.running()); }
            jobs.insert(plan.name.clone(), job.clone());
        }
        let c = crate::state::ctx();
        tokio::spawn(async move {
            let me = &c.sources.containers;
            let made = Made { fresh: !plan.reuse, engine: value(&plan.env, "HUNT_ENGINE").into(), old_env, started: Default::default(), pulled: Mutex::default() };
            let mut cancel = job.cancel.subscribe();
            let r = tokio::select! {
                r = async { if c.demo { me.pretend(c, &job, plan.app, &plan.env).await } else { me.work(c, &job, plan.app, &plan.env, &text, &made).await } } => Some(r),
                _ = cancel.wait_for(|x| *x) => None,
            };
            match r {
                Some(Ok(ready)) => {
                    let mut info = me.app_info(c, &job.name, plan.app, &plan.env);
                    info["ready"] = json!(ready);
                    job.end("done", String::new(), info);
                }
                failed => {
                    job.at("clean", if failed.is_none() { "Cancelling and cleaning up" } else { "Cleaning up" }, 1.0);
                    let left = if c.demo { None } else { me.undo(c, &job.name, &plan.dir, &made).await.err() };
                    let left = left.map(|e| format!("\nSome of it is still there: {}", e.msg)).unwrap_or_default();
                    match failed {
                        Some(Err(e)) => job.end("failed", format!("{}{left}", redact(&e.msg, plan.app, &plan.env)), Value::Null),
                        _ => job.end("cancelled", left, Value::Null),
                    }
                }
            }
            *me.df.lock().unwrap() = None;
            c.sources.poke("containers");
        });
        Ok(json!({ "name": plan.name, "id": id }))
    }

    /// Pull, start, wait for an answer. Ok(false): it runs, but hasn't answered in time.
    async fn work(&self, c: &Ctx, job: &Job, app: &App, env: &Env, compose: &str, made: &Made) -> ApiResult<bool> {
        let conn = self.connect().await.ok_or_else(|| err(500, "Docker isn't running"))?;
        let list = images(compose);
        let mut before = 0;
        for (i, image) in list.iter().enumerate() {
            match api(&conn, "GET", &format!("/images/{}/json", encode(image)), 30).await {
                (200, _) => continue,
                (404, _) => {}
                (_, e) => return Err(err(500, format!("Docker stopped answering: {}", e.str_of("message")))), // not proof that it's missing
            }
            let mut tries = 0;
            before += loop {
                match self.pull(&conn, job, app, image, (i + 1, list.len()), before, made).await {
                    // ghcr.io turns away big images for a moment; the layers already here are kept
                    Err(e) if e.msg.contains("retry-after") && tries < 5 => { tries += 1; tokio::time::sleep(secs(2 * tries)).await; }
                    r => break r?,
                }
            };
        }
        job.at("start", format!("Starting {}", app.name), 0.85);
        if self.engine(c).await? != made.engine { return Err(err(409, "Docker was switched to another app midway. Try again")); }
        self.unclaimed(&job.name, !made.fresh).await?; // a download is long enough for someone else to take the name
        made.started.store(true, std::sync::atomic::Ordering::Relaxed);
        self.compose_app(c, &job.name, &["up", "-d"], app.wait.unwrap_or(120) + 60).await?;
        job.at("wait", format!("Waiting for {} to answer", app.name), 0.92);
        self.wait(c, &conn, job, app, env).await
    }

    /// One image, with its real download progress. Gives its size.
    async fn pull(&self, conn: &Conn, job: &Job, app: &App, image: &str, (n, of): (usize, usize), before: u64, made: &Made) -> ApiResult<u64> {
        { let mut p = made.pulled.lock().unwrap(); if !p.iter().any(|i| i == image) { p.push(image.into()); } }
        let (repo, tag) = split_ref(image);
        let url = format!("http://docker{}/images/create?fromImage={}&tag={}", conn.prefix, encode(repo), encode(tag));
        let which = if of > 1 { format!(" · image {n} of {of}") } else { String::new() };
        job.at("pull", format!("Downloading {}{which}", app.name), 0.0);
        let net = |e: reqwest::Error| err(500, format!("The download stopped: {e}"));
        let stalled = |_| err(500, "The download stalled. Check your connection and retry.");
        let mut res = tokio::time::timeout(PULL_STALL, conn.http.post(url).send()).await.map_err(stalled)?.map_err(net)?;
        let (ok, mut buf, mut pull, mut fail) = (res.status().is_success(), Vec::new(), Pull::default(), None);
        loop {
            let chunk = tokio::time::timeout(PULL_STALL, res.chunk()).await.map_err(stalled)?.map_err(net)?;
            let Some(chunk) = chunk else { break };
            buf.extend_from_slice(&chunk);
            if !ok { continue; }
            while let Some(at) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=at).collect();
                let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
                if let Err(e) = pull.line(&v) { fail = Some(e); }
            }
            let (cur, total) = pull.bytes();
            // layers report their size only once they start, so the catalog's figure is the floor
            let all = (app.size * 1_000_000).max(before + total);
            let mb = |b: u64| b.div_ceil(1_000_000);
            let text = if pull.unpacking { format!("Unpacking {}{which}", app.name) } else { format!("Downloading {} · {} of {} MB", app.name, mb(before + cur), mb(all)) };
            if total > 0 { job.at("pull", text, (before + cur) as f64 / all as f64 * 0.8); }
        }
        if !ok { fail = Some(serde_json::from_slice::<Value>(&buf).ok().and_then(|v| v["message"].as_str().map(String::from)).unwrap_or_else(|| format!("Docker answered {}", res.status()))); }
        let Some(e) = fail else { return Ok(pull.bytes().1) };
        // the Engine pulls without an account; the CLI knows yours, and signed in the limit is higher
        if e.to_lowercase().contains("toomanyrequests") || e.to_lowercase().contains("rate limit") {
            if run(&docker()?, &["-H", &format!("unix://{}", conn.socket), "pull", "-q", image], secs(1800)).await.code == 0 { return Ok(0); }
        }
        Err(err(500, explain(&e)))
    }

    /// `docker compose` on an app's own folder. Dropped midway, it takes the whole process group down.
    async fn compose_app(&self, c: &Ctx, name: &str, args: &[&str], timeout: u64) -> ApiResult<()> {
        let dir = root(c).join(name);
        let mut cmd = std::process::Command::new(docker()?); // on Linux, before this runs there: desktop::clean(&mut cmd)
        cmd.args(["-H", &format!("unix://{}", self.socket()), "compose", "-p", name, "--project-directory"]).arg(&dir).arg("-f").arg(dir.join("compose.yaml"));
        cmd.args(args).current_dir(&dir).env("PATH", crate::util::search_path()).stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).process_group(0);
        for k in self.env_keys(c, name) { cmd.env_remove(k); }
        let child = tokio::process::Command::from(cmd).spawn().map_err(|e| err(500, format!("docker compose: {e}")))?;
        let mut group = Group(child.id().map(|p| p as i32));
        let out = tokio::time::timeout(secs(timeout), child.wait_with_output()).await.map_err(|_| err(500, format!("docker compose {} took too long", args[0])))?.map_err(|e| err(500, e.to_string()))?;
        group.0 = None;
        if out.status.success() { return Ok(()); }
        let text = String::from_utf8_lossy(&out.stderr);
        let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        Err(err(500, if line.is_empty() { format!("docker compose {} failed", args[0]) } else { explain(line) }))
    }

    async fn of_project(&self, conn: &Conn, name: &str) -> ApiResult<Vec<Value>> {
        let q = filters(json!({ "label": [format!("com.docker.compose.project={name}")] }));
        match api(conn, "GET", &format!("/containers/json?all=1&{q}"), 30).await {
            (200, Value::Array(a)) => Ok(a),
            (_, e) => Err(err(500, format!("Docker stopped answering: {}", e.str_of("message")))),
        }
    }

    /// How many containers a stack of ours has. The name may have gone to someone else's stack since:
    /// Compose goes by name alone and would take that one down.
    async fn ours(&self, c: &Ctx, conn: &Conn, name: &str) -> ApiResult<usize> {
        let list = self.of_project(conn, name).await?;
        let dir = root(c).join(name);
        if list.iter().all(|x| Path::new(x["Labels"].str_of("com.docker.compose.project.working_dir")) == dir) { return Ok(list.len()); }
        Err(err(409, format!("The {name} running now isn't the one Hunt installed, so Hunt won't touch it")))
    }

    /// Which Docker this is: OrbStack, Docker Desktop and Colima each have volumes of their own
    async fn engine(&self, c: &Ctx) -> ApiResult<String> {
        if c.demo { return Ok("demo".into()); }
        let conn = self.connect().await.ok_or_else(|| err(500, "Docker isn't running"))?;
        match api(&conn, "GET", "/info", 30).await {
            (200, v) if !v.str_of("ID").is_empty() => Ok(v.str_of("ID").into()),
            (_, e) => Err(err(500, format!("Docker stopped answering: {}", e.str_of("message")))),
        }
    }

    /// Asked of Docker itself right before a name is taken: undoing an install deletes that name's
    /// containers and volumes, so there must be none that aren't ours
    async fn unclaimed(&self, name: &str, reuse: bool) -> ApiResult<()> {
        let conn = self.connect().await.ok_or_else(|| err(500, "Docker isn't running"))?;
        if !self.of_project(&conn, name).await?.is_empty() { return Err(err(409, format!("There is already a stack called {name}"))); }
        if reuse { return Ok(()); }
        let (status, v) = api(&conn, "GET", "/volumes", 30).await;
        if status != 200 { return Err(err(500, format!("Docker stopped answering: {}", v.str_of("message")))); }
        let theirs = v["Volumes"].as_array().into_iter().flatten().any(|v| v.str_of("Name").starts_with(&format!("{name}_")) || v["Labels"]["com.docker.compose.project"] == name);
        if theirs { return Err(err(409, format!("Volumes from another {name} are still here. Pick another name"))); }
        Ok(())
    }

    async fn wait(&self, c: &Ctx, conn: &Conn, job: &Job, app: &App, env: &Env) -> ApiResult<bool> {
        let until = tokio::time::Instant::now() + secs(app.wait.unwrap_or(120));
        let url = format!("http://127.0.0.1:{}{}", value(env, "PORT"), app.probe());
        let (mut crashes, mut silent) = (0, 0);
        while tokio::time::Instant::now() < until {
            let list = match self.of_project(conn, &job.name).await {
                Ok(l) => { silent = 0; l }
                Err(e) => { silent += 1; if silent >= 5 { return Err(e); } vec![] }
            };
            let down = list.iter().find(|x| ["exited", "dead", "restarting"].contains(&x.str_of("State")));
            if let Some(d) = down {
                crashes += 1;
                if crashes >= 5 {
                    let o = run(&docker()?, &["-H", &format!("unix://{}", conn.socket), "logs", "--tail", "6", d.str_of("Id")], secs(10)).await;
                    return Err(err(500, format!("{} stopped right after it started.\n{}", app.name, (o.stdout + &o.stderr).trim())));
                }
            } else if !list.is_empty() {
                let up = if app.page() {
                    c.local_http.get(&url).timeout(secs(5)).send().await.is_ok_and(|r| r.status().as_u16() < 400)
                } else { list.iter().all(|x| x.str_of("Status").contains("(healthy)")) };
                if up { return Ok(true); }
            }
            tokio::time::sleep(secs(1)).await;
        }
        // only Docker saying so means they're gone: a missed answer doesn't
        if self.of_project(conn, &job.name).await.is_ok_and(|l| l.is_empty()) { return Err(err(500, format!("{}'s containers are gone. Something else removed them", app.name))); }
        Ok(false)
    }

    /// Take back a half-finished install. Data that was there before it stays.
    async fn undo(&self, c: &Ctx, name: &str, dir: &Path, made: &Made) -> ApiResult<()> {
        let args: &[&str] = if made.fresh { &["down", "-v", "--remove-orphans"] } else { &["down", "--remove-orphans"] };
        // the settings go back first: that needs no Docker
        if !made.fresh { replace_private(&dir.join(".env"), &made.old_env).map_err(|e| err(500, format!("Can't restore {}/.env: {e}", dir.display())))?; }
        if self.engine(c).await? != made.engine { return Err(err(409, elsewhere(name))); }
        let conn = self.connect().await.ok_or_else(|| err(500, "Docker isn't running"))?;
        if made.started.load(std::sync::atomic::Ordering::Relaxed) {
            self.ours(c, &conn, name).await?;
            self.compose_app(c, name, args, 180).await?;
            // the daemon may finish creating a container after its client is gone
            for _ in 0..3 {
                tokio::time::sleep(secs(1)).await;
                if self.ours(c, &conn, name).await? == 0 { break; }
                self.compose_app(c, name, args, 180).await?;
            }
        }
        let pulled = made.pulled.lock().unwrap().clone();
        for i in pulled { let _ = api(&conn, "DELETE", &format!("/images/{}", encode(&i)), 60).await; } // one in use elsewhere is refused, and stays
        if made.fresh { std::fs::remove_dir_all(dir).map_err(|e| err(500, format!("Can't remove {}: {e}", dir.display())))?; }
        Ok(())
    }

    /// `kept`: only what an earlier uninstall left, so never one that has been installed again since.
    /// Without `data`, the volumes stay and so does the folder: its .env has the password they need
    async fn uninstall(&self, c: &Ctx, name: &str, data: bool, kept: bool) -> ApiResult<Value> {
        let _one = self.market.planning.lock().await; // no install may take this name until it's done
        let (_, env) = self.must_be_installed(c, name)?;
        if self.market.jobs.lock().unwrap().get(name).is_some_and(|j| j.running()) { return Err(err(409, format!("{name} is still being installed. Cancel that first"))); }
        if c.demo {
            let _ = c.demo_data.action("containers", "stack", &json!({ "stack": name, "op": "down" }));
            if data { self.market.demo.lock().unwrap().remove(name); }
            return Ok(json!({}));
        }
        let conn = self.connect().await.ok_or_else(|| err(500, "Docker isn't running"))?;
        if self.ours(c, &conn, name).await? > 0 && kept { return Err(err(409, format!("{name} has been installed again since. Uninstall it instead"))); }
        if !same_engine(&env, &self.engine(c).await?) { return Err(err(409, elsewhere(name))); }
        self.compose_app(c, name, if data { &["down", "-v", "--remove-orphans"] } else { &["down", "--remove-orphans"] }, 180).await
            .map_err(|e| err(500, format!("Compose couldn't take it down: {}. If you edited {}, check that first", e.msg.trim_end_matches('.'), root(c).join(name).join("compose.yaml").display())))?;
        if data { std::fs::remove_dir_all(root(c).join(name)).map_err(|e| err(500, format!("Its containers and data are gone, but the folder isn't: {e}")))?; }
        Ok(json!({}))
    }

    /// Demo mode: the same steps with nothing behind them
    async fn pretend(&self, c: &Ctx, job: &Job, app: &App, env: &Env) -> ApiResult<bool> {
        for i in 0..=30 {
            job.at("pull", format!("Downloading {} · {} of {} MB", app.name, app.size * i / 30, app.size), i as f64 / 30.0 * 0.8);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        job.at("start", format!("Starting {}", app.name), 0.85);
        tokio::time::sleep(secs(1)).await;
        job.at("wait", format!("Waiting for {} to answer", app.name), 0.92);
        tokio::time::sleep(secs(1)).await;
        let ports: Vec<u64> = app.ports.iter().filter_map(|p| value(env, &p.key).parse().ok()).collect();
        let dir = root(c).join(&job.name);
        c.demo_data.add_container(json!({
            "id": format!("{:0<64}", job.name.bytes().map(|b| format!("{b:02x}")).collect::<String>()), "name": format!("{}-{}-1", job.name, app.id), "image": images(app.yaml())[0], "imageId": "",
            "state": "running", "status": "Up just now", "createdAt": 4e12 as i64, "lastUsed": 4e12 as i64, "size": 0, "project": job.name, "service": app.id, "k8s": null,
            "ports": ports, "volumes": [], "composeDir": dir.to_string_lossy(), "composeFiles": [dir.join("compose.yaml").to_string_lossy()],
        }));
        self.market.demo.lock().unwrap().insert(job.name.clone(), env.clone());
        Ok(true)
    }
}

/// An app's log can echo its settings; its passwords don't belong on screen or in a report
fn redact(text: &str, app: &App, env: &Env) -> String {
    app.secrets.iter().map(|k| value(env, k)).filter(|v| !v.is_empty()).fold(text.to_string(), |t, v| t.replace(v, "••••"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_app_is_complete_and_pinned() {
        let mut ports = BTreeSet::new();
        assert_eq!(catalog().len(), COMPOSE.len());
        for a in catalog() {
            let y = a.yaml();
            assert!(name_ok(&a.id) && !y.is_empty(), "{}", a.id);
            for i in images(y) { assert!(split_ref(i).1 != "latest", "{i} is not pinned"); }
            // each variable the compose file uses is one Hunt writes, and none is left unused
            let mut env: BTreeSet<&str> = ["BIND"].into();
            env.extend(a.ports.iter().map(|p| p.key.as_str()).chain(a.ask.iter().map(|p| p.key.as_str())).chain(a.secrets.iter().map(String::as_str)));
            for k in ["TZ", "APP_HOST"] { if y.contains(&format!("${{{k}}}")) { env.insert(k); } }
            let used: BTreeSet<&str> = y.split("${").skip(1).filter_map(|s| s.split('}').next()).collect();
            assert_eq!(used, env, "{}", a.id);
            assert_eq!(a.ports[0].key, "PORT", "{}", a.id);
            // nothing listens anywhere but where you said
            let published = y.lines().filter(|l| l.contains("${BIND}:")).count();
            assert_eq!(published, a.ports.len(), "{}", a.id);
            for p in &a.ports { assert!(p.default >= 1024 && ports.insert(p.default), "{} shares port {}", a.id, p.default); }
            if let Some((_, k)) = &a.login { assert!(a.secrets.contains(k), "{}", a.id); }
            // only one app gets the Docker socket, and it says so; none is privileged
            let raw: Value = serde_json::from_str::<Vec<Value>>(CATALOG).unwrap().into_iter().find(|x| x.str_of("id") == a.id).unwrap();
            assert_eq!(y.contains("docker.sock"), raw["risk"].is_string(), "{}", a.id);
            assert!(!["privileged", "network_mode", "cap_add", "pid:"].iter().any(|w| y.contains(w)), "{}", a.id);
        }
    }

    #[test]
    fn env_files_survive_a_round_trip() {
        let env: Env = [("A", "plain-1.2"), ("B", "/Users/me/My Films"), ("C", "/x/Sam's $HOME \"mix\" #1"), ("D", "")].map(|(k, v)| (k.into(), v.into())).to_vec();
        let text = write_env(&env);
        assert!(text.contains("B='/Users/me/My Films'\n") && text.contains("C=\"/x/Sam's \\$HOME \\\"mix\\\" #1\"\n"));
        assert_eq!(read_env(&text), env);
        let merged = merge_env("# mine\nPORT=1\nEXTRA='a b'\n", &vec![("PORT".into(), "2".into()), ("NEW".into(), "x".into())]);
        assert_eq!(merged, "# mine\nPORT=2\nEXTRA='a b'\nNEW=x\n");
    }

    #[test]
    fn answers_cannot_carry_anything_else() {
        let text = Ask { key: "U".into(), label: String::new(), default: String::new(), folder: false, not: "root".into() };
        for bad in ["", "1a", "a b", "a\nB=1", "a$b", "a'b", "root", &"a".repeat(33)] { assert!(answer_error(&text, bad, false).is_some(), "{bad:?}"); }
        assert!(answer_error(&text, "app_1", false).is_none());
        let folder = Ask { folder: true, ..text };
        for bad in ["", "relative", "/tmp\nPORT=1", "/no/such/folder", "/tmp\\"] { assert!(answer_error(&folder, bad, false).is_some(), "{bad:?}"); }
        assert!(answer_error(&folder, "/usr/bin", false).is_none());
        for bad in ["", "-a", "../x", "A", "a/b", "a b", &"a".repeat(41)] { assert!(!name_ok(bad), "{bad:?}"); }
        assert!(name_ok("uptime-kuma-2"));
    }

    #[test]
    fn passwords_are_random_and_never_shown_in_errors() {
        let (a, b) = (secret().unwrap(), secret().unwrap());
        assert!(a.len() == 24 && a != b && a.bytes().all(|c| c.is_ascii_alphanumeric()));
        let pg = app("postgres").unwrap();
        assert_eq!(redact(&format!("bad password {a}!"), pg, &vec![("DB_PASSWORD".into(), a.clone())]), "bad password ••••!");
    }

    #[test]
    fn updates_stay_within_a_major_version() {
        const Y: &str = "services:\n  db:\n    image: postgres:18.7\n  c:\n    image: ghcr.io/x/redis:v8.12.2-alpine\n  s:\n    image: s/s:2026.12.23-83df62b08\n";
        assert_eq!(newer("postgres:18.4", Y), Some("postgres:18.7"));
        for same in ["postgres:18.7", "postgres:18.10", "postgres:17.2", "postgres:18.1-alpine", "postgres", "mysql:18.1", "postgres@sha256:abc"] { assert_eq!(newer(same, Y), None, "{same}"); }
        assert_eq!(newer("ghcr.io/x/redis:v8.9.0-alpine", Y), Some("ghcr.io/x/redis:v8.12.2-alpine"));
        assert_eq!(newer("s/s:2026.9.1-0123456789", Y), Some("s/s:2026.12.23-83df62b08"));
        assert_eq!(bump("a: 1 # mine\n    image: postgres:18.4\n", Y).as_deref(), Some("a: 1 # mine\n    image: postgres:18.7\n"));
        assert_eq!(bump("image: 'postgres:18.4'\nimage: postgres:18.40\n", Y).as_deref(), Some("image: 'postgres:18.7'\nimage: postgres:18.40\n"));
        assert_eq!(images("image: ${MINE}\n  image: \"a:1\" # why\n#image: b:1\n"), ["a:1"]);
        assert_eq!(bump("    image: postgres:18.7\n", Y), None);
        let (redis, dozzle) = (app("redis").unwrap(), app("dozzle").unwrap());
        assert!(has_data(redis.yaml(), redis) && !has_data(dozzle.yaml(), dozzle));
        assert_eq!(volume_keys("a:\n  x: 1\nvolumes: # mine\n  data:\n  # no\n  db: {}\n    name: y\nnetworks:\n  z:\n"), ["data", "db"]);
        assert!(has_data(&format!("{}volumes: # mine\n  x:\n", dozzle.yaml()), dozzle));
        assert_eq!(split_ref("localhost:5000/a"), ("localhost:5000/a", "latest"));
    }

    #[test]
    fn pull_progress_adds_up_its_layers() {
        let mut p = Pull::default();
        for l in [json!({ "status": "Pulling fs layer", "id": "a" }), json!({ "status": "Downloading", "id": "a", "progressDetail": { "current": 50, "total": 100 } }),
            json!({ "status": "Downloading", "id": "b", "progressDetail": { "current": 10, "total": 300 } })] { p.line(&l).unwrap(); }
        assert_eq!(p.bytes(), (60, 400));
        p.line(&json!({ "status": "Download complete", "id": "a" })).unwrap();
        assert_eq!(p.bytes(), (110, 400));
        assert_eq!(p.line(&json!({ "errorDetail": { "message": "toomanyrequests: slow down" } })), Err("toomanyrequests: slow down".into()));
        assert!(explain("toomanyrequests: slow down").contains("docker login"));
    }

    #[test]
    fn a_port_in_use_is_seen_whichever_address_has_it() {
        for a in ["127.0.0.1:0", "0.0.0.0:0", "[::]:0"] {
            let l = std::net::TcpListener::bind(a).unwrap();
            assert!(!bindable(l.local_addr().unwrap().port()), "{a}");
        }
    }
}
