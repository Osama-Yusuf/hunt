//! What the whole app shares: settings, the process table, the latest ports, the sources,
//! and the hub that pushes changes to every open page. One instance, made at startup.
#[cfg(not(target_os = "macos"))]
use crate::other::libc;
use crate::ports::{Scanner, Snapshot};
use crate::settings::Settings;
use crate::table::{Sampler, Table};
use crate::util::{now_ms, Get};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::{broadcast, Notify};

/// Pushes messages to every connected page; knows whether anyone is looking
pub struct Hub {
    tx: broadcast::Sender<Arc<str>>,
    clients: AtomicUsize,
    /// the ones in view: not covered, minimised or on another space
    seen: AtomicUsize,
    /// a page connected while there was none: refresh everything now
    pub joined: Notify,
    /// a page is in view again: refresh what was slowed down meanwhile
    pub shown: Notify,
}

impl Hub {
    fn new() -> Self { Hub { tx: broadcast::channel(256).0, clients: AtomicUsize::new(0), seen: AtomicUsize::new(0), joined: Notify::new(), shown: Notify::new() } }
    pub fn send(&self, msg: impl Into<Arc<str>>) { let _ = self.tx.send(msg.into()); }
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> { self.tx.subscribe() }
    pub fn clients(&self) -> usize { self.clients.load(Ordering::SeqCst) }
    /// Someone can see a page: what only fills the screen is worth reading
    pub fn watched(&self) -> bool { self.seen.load(Ordering::SeqCst) > 0 }
    pub fn connect(&self) -> Page<'_> {
        let watched = self.seen.fetch_add(1, Ordering::SeqCst) > 0;
        if self.clients.fetch_add(1, Ordering::SeqCst) == 0 { self.joined.notify_waiters(); }
        if !watched { self.shown.notify_waiters(); }
        Page { hub: self, hidden: false }
    }
}

/// One connected page, until it's dropped
pub struct Page<'a> { hub: &'a Hub, hidden: bool }

impl Page<'_> {
    /// The page's word that its window was covered or came back; the same word twice counts once
    pub fn hidden(&mut self, hidden: Option<bool>) {
        let Some(hidden) = hidden.filter(|h| *h != self.hidden) else { return };
        self.hidden = hidden;
        if hidden { self.hub.seen.fetch_sub(1, Ordering::SeqCst); return; }
        self.hub.seen.fetch_add(1, Ordering::SeqCst);
        self.hub.shown.notify_waiters();
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        if !self.hidden { self.hub.seen.fetch_sub(1, Ordering::SeqCst); }
        self.hub.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
#[tokio::test]
async fn a_covered_page_is_connected_but_not_watched() {
    use futures_util::FutureExt;
    let h = Hub::new();
    // (everything was asked for, what was slowed was asked for) while `act` ran
    macro_rules! woken { ($act:expr) => {{
        let (mut j, mut s) = (Box::pin(h.joined.notified()), Box::pin(h.shown.notified()));
        j.as_mut().enable(); s.as_mut().enable();
        let r = $act;
        (r, (j.now_or_never().is_some(), s.now_or_never().is_some()))
    }} }
    let (mut a, w) = woken!(h.connect());
    assert_eq!((w, h.watched()), ((true, true), true));
    let ((), w) = woken!({ a.hidden(Some(true)); a.hidden(Some(true)); a.hidden(None) });
    assert_eq!((w, h.clients(), h.watched()), ((false, false), 1, false));
    let (b, w) = woken!(h.connect());
    assert_eq!((w, h.watched()), ((false, true), true), "a second page, in view");
    drop(b);
    assert!(!h.watched());
    let ((), w) = woken!(a.hidden(Some(false)));
    assert_eq!((w, h.watched()), ((false, true), true), "back in view: plan limits aren't asked for again");
    a.hidden(Some(true));
    drop(a); // closed while covered: the next page starts clean
    assert_eq!((h.clients(), h.seen.load(Ordering::SeqCst)), (0, 0));
    let _c = h.connect();
    assert!(h.watched());
}

#[cfg(test)]
#[test]
fn a_page_in_view_stays_watched_while_a_covered_one_closes() {
    let h = Hub::new();
    let _view = h.connect();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|t| {
        t.spawn(|| { for _ in 0..200_000 { h.connect().hidden(Some(true)); } done.store(true, Ordering::SeqCst); });
        while !done.load(Ordering::SeqCst) { assert!(h.watched()); }
    });
}

pub struct Ctx {
    pub demo: bool,
    pub demo_data: crate::demo::DemoData,
    /// public/, views/, native/, agent/: next to the binary when bundled, the repo in development
    pub res: PathBuf,
    /// ~/Library/Application Support/Hunt: settings, machines, keys; outside the bundle so updates keep it
    pub data: PathBuf,
    pub version: String,
    pub build: String,
    pub settings: Settings,
    pub table: RwLock<Arc<Table>>,
    sampler: Mutex<Sampler>,
    pub scanner: Scanner,
    snapshot: RwLock<Option<Arc<Snapshot>>>,
    scanning: tokio::sync::Mutex<()>,
    /// history's folders that are gone, and whether a look at them is still under way
    missing: Mutex<HashSet<String>>,
    looking: AtomicBool,
    last_ports: Mutex<String>,
    ports_poke: Notify,
    pub claude: crate::detect::ClaudeStates,
    pub hub: Hub,
    /// plain HTTP to this Mac's own servers, and alerts to the channels you add: no proxy, no redirects
    pub local_http: reqwest::Client,
    /// HTTPS to GitHub and the plan-usage services
    pub http: reqwest::Client,
    pub sources: crate::sources::Sources,
    /// what used the Mac each minute, for averages over an hour or a day
    pub usage: crate::usage::Usage,
    #[cfg(target_os = "macos")]
    pub alerts: crate::alerts::Alerts,
}

static CTX: OnceLock<Ctx> = OnceLock::new();

type Notifier = Box<dyn Fn(&str, &str) + Send + Sync>;
static NOTIFY: OnceLock<Notifier> = OnceLock::new();

/// How the app shows a notification; `serve` has none (a browser page notifies itself)
pub fn set_notifier(f: impl Fn(&str, &str) + Send + Sync + 'static) { let _ = NOTIFY.set(Box::new(f)); }

pub(crate) fn notify(title: &str, body: &str) { if let Some(f) = NOTIFY.get() { f(title, body); } }
#[cfg(target_os = "macos")]
pub(crate) fn can_notify() -> bool { NOTIFY.get().is_some() }

/// Ports that came up or went down since the last scan, as notifications. The scan only lists a
/// port after it survived 2 scans and drops it after 2 misses, so these are real changes.
pub fn port_changes(before: &[Value], after: &[Value], hidden: &crate::ports::Hidden) -> Vec<(String, String)> {
    let port = |p: &Value| p["port"].as_u64();
    let real = |p: &&Value| !crate::ports::is_hidden(p, hidden);
    let mut out = vec![];
    for p in after.iter().filter(real).filter(|p| !before.iter().any(|b| port(b) == port(p))) {
        out.push((format!("Port {} is up", p["port"]), format!("{} process started ({})", p.str_of("runtimeName"), p.str_of("command"))));
    }
    for p in before.iter().filter(real).filter(|b| !after.iter().any(|p| port(p) == port(b))) {
        out.push((format!("Port {} is down", p["port"]), format!("{} process stopped", p.str_of("runtimeName"))));
    }
    out
}

pub fn ctx() -> &'static Ctx { CTX.get().expect("state::init runs first") }

pub fn init(res: PathBuf, data: PathBuf, settings_file: PathBuf, demo: bool) -> &'static Ctx {
    CTX.get_or_init(|| build_ctx(res, data, settings_file, demo))
}

#[cfg(test)]
pub(crate) fn test_ctx(dir: &std::path::Path) -> Ctx {
    build_ctx(dir.into(), dir.into(), dir.join("settings.json"), false)
}

fn build_ctx(res: PathBuf, data: PathBuf, settings_file: PathBuf, demo: bool) -> Ctx {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (version, build) = build_info(&res);
    Ctx {
        demo, demo_data: Default::default(), res, data, version, build,
        settings: Settings::load(settings_file),
        table: RwLock::new(Arc::new(Table::new())),
        sampler: Mutex::new(Sampler::default()),
        scanner: Scanner::default(),
        snapshot: RwLock::new(None),
        scanning: tokio::sync::Mutex::new(()),
        last_ports: Mutex::new(String::new()),
        missing: Default::default(),
        looking: Default::default(),
        ports_poke: Notify::new(),
        claude: Default::default(),
        hub: Hub::new(),
        // its own limit on connecting tells an alert that never left from one that may have arrived
        #[cfg(not(target_os = "linux"))]
        local_http: reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(5)).redirect(reqwest::redirect::Policy::none()).build().expect("http client"),
        #[cfg(target_os = "linux")]
        local_http: crate::desktop::web(|| reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(5)).redirect(reqwest::redirect::Policy::none())),
        #[cfg(not(target_os = "linux"))]
        http: reqwest::Client::builder().user_agent("Hunt").timeout(Duration::from_secs(10)).build().expect("https client"),
        #[cfg(target_os = "linux")]
        http: crate::desktop::web(|| reqwest::Client::builder().user_agent("Hunt").timeout(Duration::from_secs(10))),
        sources: crate::sources::Sources::default(),
        usage: Default::default(),
        #[cfg(target_os = "macos")]
        alerts: Default::default(),
    }
}

/// Version from the bundle, build from build.json (written at build time) or "dev"
fn build_info(res: &std::path::Path) -> (String, String) {
    let v: Value = std::fs::read_to_string(res.join("build.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    (v["version"].as_str().unwrap_or(env!("CARGO_PKG_VERSION")).to_string(), v["build"].as_str().unwrap_or("dev").to_string())
}

impl Ctx {
    pub fn table(&self) -> Arc<Table> { self.table.read().unwrap().clone() }

    /// Confirmed ports from the latest scan
    pub fn ports(&self) -> Vec<Value> { self.snapshot.read().unwrap().as_ref().map(|s| s.ports.clone()).unwrap_or_default() }

    /// None until the first scan has finished
    pub fn ports_read(&self) -> Option<Vec<Value>> { self.snapshot.read().unwrap().as_ref().map(|s| s.ports.clone()) }

    pub fn poke_ports(&self) { self.ports_poke.notify_one(); }

    /// A fresh process table and port scan; scans never overlap
    pub async fn scan(&self) {
        let _g = self.scanning.lock().await;
        let table = if self.demo { crate::demo::table() } else { tokio::task::block_in_place(|| self.sampler.lock().unwrap().sample()) };
        *self.table.write().unwrap() = table.clone();
        let (runs, crashed) = self.sources.servers.refresh(self);
        let snap = if self.demo {
            let (snap, health) = crate::demo::ports(self.demo_data.get("ports"));
            self.scanner.seed(health, crate::demo::get("transient").as_array().cloned().unwrap_or_default());
            snap
        } else { self.scanner.scan(&table, &self.settings, &runs, self.hub.watched()).await };
        self.sources.servers.note_ports(self, &snap.ports);
        let before = self.snapshot.read().unwrap().as_ref().map(|s| s.ports.clone());
        if let Some(before) = before {
            if !self.demo && self.settings.get()["notifications"] == json!(true) {
                for (title, body) in port_changes(&before, &snap.ports, &snap.hidden).into_iter().chain(crashed) { notify(&title, &body); }
            }
        }
        *self.snapshot.write().unwrap() = Some(Arc::new(snap));
        self.broadcast_ports(false);
    }

    pub fn payload(&self) -> Value {
        let s = self.settings.get();
        let snap = self.snapshot.read().unwrap().clone();
        let ports = snap.as_ref().map(|s| s.ports.clone()).unwrap_or_default();
        let hidden = snap.as_ref().map(|s| s.hidden.clone()).unwrap_or_default();
        let favorites = s["favorites"].as_array().cloned().unwrap_or_default();
        let missing = self.missing.lock().unwrap().clone();
        let key = |port: &Value, path: &Value| format!("{port}:{path}");
        let running: std::collections::HashSet<String> = ports.iter().map(|p| key(&p["port"], &p["scriptPath"])).collect();
        let history: Vec<Value> = if s["showHistory"] != json!(false) {
            s["history"].as_array().cloned().unwrap_or_default().into_iter()
                .filter(|h| !running.contains(&key(&h["port"], &h["scriptPath"])) && !crate::ports::is_hidden(h, &hidden))
                .map(|mut h| {
                    h["stopped"] = json!(true);
                    h["pathExists"] = json!(h["scriptPath"].as_str().is_some_and(|p| !missing.contains(p)));
                    h["favorite"] = json!(favorites.contains(&h["port"]));
                    h
                }).collect()
        } else { vec![] };
        let mut out = json!({
            "timestamp": snap.as_ref().map(|s| s.timestamp.clone()).unwrap_or_else(|| crate::ports::iso(now_ms())),
            "count": ports.len(),
            "ports": ports,
            "history": history,
            "hidden": hidden.iter().map(|(port, rt)| json!({ "port": port, "runtime": rt })).collect::<Vec<_>>(),
            "transient": self.scanner.transient(now_ms() - 10 * 60 * 1000),
        });
        if let Some(runs) = self.sources.servers.list(self) { out["runs"] = runs; }
        out
    }

    /// Push the ports when something visible changed (cpu and memory included, the timestamp not)
    pub fn broadcast_ports(&self, force: bool) {
        if self.hub.clients() == 0 { self.last_ports.lock().unwrap().clear(); return; }
        let mut body = self.payload();
        let sig = json!([body["ports"], body["runs"], body["history"].as_array().map(|a| a.iter().map(|h| h["pathExists"].clone()).collect::<Vec<_>>()), body["transient"].as_array().map_or(0, |a| a.len())]).to_string();
        {
            let mut last = self.last_ports.lock().unwrap();
            if sig == *last && !force { return; }
            *last = sig;
        }
        body["type"] = json!("ports");
        self.hub.send(body.to_string());
    }

    /// Which of history's folders are gone, on a thread of its own and one look at a time: a disk that
    /// doesn't answer holds up neither the scan nor a page
    fn look_at_folders(&'static self) {
        let s = self.settings.get();
        if s["showHistory"] == json!(false) || self.looking.swap(true, Relaxed) { return; }
        tokio::task::spawn_blocking(move || {
            let gone = s["history"].as_array().into_iter().flatten().filter_map(|h| h["scriptPath"].as_str())
                .filter(|p| !std::path::Path::new(p).exists()).map(String::from).collect();
            let changed = std::mem::replace(&mut *self.missing.lock().unwrap(), gone);
            self.looking.store(false, Relaxed);
            if changed != *self.missing.lock().unwrap() { self.broadcast_ports(false); }
        });
    }

    /// The main loop: every second while a page is open, every 5 seconds otherwise (the menu bar
    /// count, history and the idle reaper still need it)
    pub async fn ports_loop(&'static self) {
        loop {
            self.scan().await;
            self.look_at_folders();
            let wait = if self.hub.clients() > 0 { 1 } else { 5 };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                _ = self.ports_poke.notified() => {}
                _ = self.hub.joined.notified() => {}
            }
        }
    }

    /// Health of every live port again every 10s while the page is open; the opt-in idle reaper every minute
    pub async fn housekeeping(&'static self) {
        let mut tick = 0u64;
        let mut machine_minutes: Option<tokio::task::JoinHandle<()>> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            tick += 1;
            self.scanner.reprobe(&self.live(), self.hub.clients() > 0); // a probe GETs the dev server's page
            if tick % 6 == 0 {
                self.claude.prune(&self.table()); self.reap_idle();
                if machine_minutes.as_ref().is_none_or(|t| t.is_finished()) { machine_minutes = Some(tokio::spawn(async move {
                    self.sources.machines.record_minutes(self).await;
                    #[cfg(target_os = "macos")]
                    self.alerts.tick(self).await;
                })); }
                self.usage.record(self).await;
                tokio::spawn(self.sources.storage.auto(self, notify));
            }
        }
    }

    pub fn live(&self) -> Vec<u16> { self.ports().iter().filter_map(|p| p["port"].as_u64().map(|x| x as u16)).collect() }

    /// Opt-in idle reaper. Never touches favorites, apps, or processes without a project dir.
    fn reap_idle(&self) {
        let s = self.settings.get();
        if s["autoKillIdle"] != json!(true) || s["idleAfterHours"].as_f64().unwrap_or(0.0) <= 0.0 || self.demo { return; }
        let reaped: Vec<Value> = self.ports().into_iter().filter(|p| p["idle"] == json!(true) && p["favorite"] != json!(true)).filter_map(|p| {
            let pid: i32 = p["pid"].as_str()?.parse().ok()?;
            let started = p["startedAt"].as_i64();
            self.sources.servers.stop_owner(self, pid, started).unwrap_or_else(|| crate::procs::signal_selected(pid, started, libc::SIGTERM)).is_ok().then(|| json!({ "port": p["port"], "pid": p["pid"], "path": p["scriptPath"] }))
        }).collect();
        if reaped.is_empty() { return; }
        let ports: Vec<String> = reaped.iter().map(|r| format!(":{}", r["port"])).collect();
        notify("Idle servers stopped", &format!("Auto-killed {}: {}", reaped.len(), ports.join(", ")));
        self.hub.send(json!({ "type": "reaped", "reaped": reaped }).to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn announces_ports_that_came_and_went() {
        let p = |port: u64| json!({ "port": port, "runtimeName": "Node.js", "command": "node" });
        let c = port_changes(&[p(3000), p(4000)], &[p(4000), p(5173)], &Default::default());
        assert_eq!(c, [("Port 5173 is up".into(), "Node.js process started (node)".into()), ("Port 3000 is down".into(), "Node.js process stopped".into())]);
        assert!(port_changes(&[p(1)], &[p(1)], &Default::default()).is_empty());
    }
}
