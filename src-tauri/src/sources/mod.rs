//! Sources: each extra view's data. A source scans on its own interval while a page is open,
//! and pushes { type: 'source', id, data } only when the data changed.
//! Actions (POST /api/sources/:id/:action) validate every id against the source's own last scan.
use crate::state::Ctx;
use crate::util::{ApiErr, ApiResult};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

// All sources return the same error for an unrecognized action.
macro_rules! source_action {
    ($name:expr; $($arms:tt)*) => {
        match $name {
            $($arms)*
            _ => return Err($crate::sources::unknown()),
        }
    };
}

mod action_body;
#[cfg(target_os = "macos")]
pub mod agents;
#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(windows, path = "../windows/apps.rs")]
pub mod apps;
#[cfg(target_os = "macos")]
pub mod coding;
#[cfg(target_os = "macos")]
mod focus;
#[cfg(target_os = "macos")]
pub mod containers;
pub mod home;
#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(windows, path = "../windows/jobs.rs")]
pub mod jobs;
#[cfg(target_os = "macos")]
pub mod k8s;
#[cfg(target_os = "macos")]
pub mod limits;
#[cfg(target_os = "macos")]
pub mod machines;
#[cfg(target_os = "macos")]
pub mod servers;
#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(windows, path = "../windows/sessions.rs")]
pub mod sessions;
#[cfg(any(target_os = "macos", windows))]
#[cfg_attr(windows, path = "../windows/storage.rs")]
pub mod storage;
#[cfg(target_os = "macos")]
pub mod dupes;
#[cfg(target_os = "macos")]
pub mod uninstall;
#[cfg(target_os = "macos")]
pub mod worktrees;
#[cfg(not(target_os = "macos"))]
#[path = "../other/sources.rs"]
mod not_yet;
#[cfg(not(target_os = "macos"))]
pub use not_yet::*;

pub const IDS: [&str; 11] = ["sessions", "containers", "apps", "coding", "agents", "limits", "home", "machines", "storage", "jobs", "k8s"];

/// Sources only their own tab reads: they sleep while that tab is turned off
pub const TAB_GATED: [&str; 2] = ["machines", "jobs"];

/// A command to run in Hunt's terminal (or Terminal.app)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TermSpec {
    pub file: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    /// typed in once the far side prints `input_when` (or at once), so it never shows in a command line
    pub input: Option<String>,
    pub input_when: Option<String>,
    /// a one-shot command: its output stays on screen when it ends
    pub keep: bool,
}

#[derive(Default)]
pub struct Sources {
    pub sessions: sessions::Sessions,
    pub containers: containers::Containers,
    pub apps: apps::Apps,
    pub coding: coding::Coding,
    pub agents: agents::Agents,
    pub limits: limits::Limits,
    pub home: home::Home,
    pub machines: machines::Machines,
    pub storage: storage::Storage,
    pub jobs: jobs::Jobs,
    pub k8s: k8s::K8s,
    /// not in IDS: the port scan carries its news, so there is no loop for it
    pub servers: servers::Servers,
    latest: Mutex<HashMap<&'static str, Arc<str>>>,
    pokes: [Notify; 11],
}

fn idx(id: &str) -> Option<usize> { IDS.iter().position(|x| *x == id) }

impl Sources {
    async fn scan(&self, c: &Ctx, id: &str) -> ApiResult<Value> {
        match id {
            "sessions" => self.sessions.scan(c).await,
            "containers" => self.containers.scan(c).await,
            "apps" => self.apps.scan(c).await,
            "coding" => self.coding.scan(c).await,
            "agents" => self.agents.scan(c).await,
            "limits" => self.limits.scan(c).await,
            "home" => self.home.scan(c).await,
            "machines" => self.machines.scan(c).await,
            "storage" => self.storage.scan(c).await,
            "jobs" => self.jobs.scan(c).await,
            "k8s" => self.k8s.scan(c).await,
            _ => Err(ApiErr::gone("Unknown source")),
        }
    }

    pub async fn action(&self, c: &Ctx, id: &str, name: &str, p: &Value) -> ApiResult<Value> {
        let p = p.is_object().then_some(p).ok_or_else(|| ApiErr::bad("Invalid action body"));
        // Only explicitly supported reads may reach a source handler in demo mode.
        if c.demo && !crate::demo::read_action(id, name) {
            let result = c.demo_data.action(id, name, p?);
            if result.is_ok() {
                self.poke(id);
                self.poke("home");
                if matches!(id, "home" | "servers") { c.poke_ports(); }
            }
            return result;
        }
        let r = match id {
            "sessions" => self.sessions.action(c, name, p?).await,
            "containers" => self.containers.action(c, name, p?).await,
            "apps" => self.apps.action(c, name, p?).await,
            "coding" => self.coding.action(c, name, p?).await,
            "agents" => self.agents.action(c, name, p?).await,
            "home" => self.home.action(c, name, p.map_err(|e| home::Home::body_error(name, e))?).await,
            "machines" => self.machines.action(c, name, p?).await,
            "storage" => self.storage.action(c, name, p?).await,
            "jobs" => self.jobs.action(c, name, p?).await,
            "k8s" => self.k8s.action(c, name, p?).await,
            "servers" => self.servers.action(c, name, p?).await,
            _ => p.and_then(|_| Err(unknown())),
        };
        self.refresh_after_action(id, name);
        r
    }

    fn refresh_after_action(&self, id: &str, name: &str) {
        let quiet = match id {
            "home" => home::Home::quiet(name),
            "containers" => containers::Containers::quiet(name),
            "machines" => machines::Machines::quiet(name),
            "storage" => storage::Storage::quiet(name),
            "agents" => agents::Agents::quiet(name),
            "coding" => coding::Coding::quiet(name),
            "jobs" => jobs::Jobs::quiet(name),
            "k8s" => k8s::K8s::quiet(name),
            _ => false,
        };
        if !quiet { self.poke(id); }
    }

    pub async fn terminal(&self, c: &Ctx, id: &str, p: &Value) -> ApiResult<Option<TermSpec>> {
        match id {
            "sessions" => self.sessions.terminal(c, p).await,
            "containers" => self.containers.terminal(c, p).await,
            "agents" => Ok(self.agents.terminal(c, p)),
            "orb" => Ok(crate::orb::terminal(p)),
            "machines" => self.machines.terminal(c, p),
            "k8s" => self.k8s.terminal(c, p),
            _ => Ok(None),
        }
    }

    fn interval(&self, id: &str, watched: bool) -> Duration {
        Duration::from_millis(match id {
            "sessions" | "coding" if !watched => 5000, // Home's alerts read both, every 5 s
            "sessions" | "coding" => 2000,
            "apps" | "machines" => 3000,
            "home" => if self.home.warming() { 1000 } else { 5000 },
            "containers" => 5000,
            "agents" => if self.agents.any_running() { 1000 } else { 5000 },
            "limits" => 5 * 60_000,
            "jobs" => 60_000, // the server can't tell which tab a page shows
            "storage" => if self.storage.running() { 500 } else { 10_000 },
            _ => 5000,
        })
    }

    pub fn poke(&self, id: &str) { if let Some(i) = idx(id) { self.pokes[i].notify_one(); } }

    /// What a source last found; null before its first scan
    pub fn latest_data(&self, id: &str) -> Value {
        let msg = self.latest.lock().unwrap().get(id).cloned();
        msg.and_then(|m| serde_json::from_str::<Value>(&m).ok()).map(|mut m| m["data"].take()).unwrap_or(Value::Null)
    }

    /// The latest message of every source, for a page that just connected
    pub fn latest(&self) -> Vec<Arc<str>> { self.latest.lock().unwrap().values().cloned().collect() }

    fn changed(&self, id: &'static str, data: Value) -> Option<Arc<str>> {
        let mut msg = json!({ "type": "source", "id": id });
        msg["data"] = data;
        let msg = msg.to_string();
        let mut l = self.latest.lock().unwrap();
        if l.get(id).is_some_and(|m| **m == msg) { return None; }
        let msg: Arc<str> = msg.into();
        l.insert(id, msg.clone());
        Some(msg)
    }

    pub(crate) async fn poll(&self, c: &Ctx, id: &'static str) {
        match self.scan(c, id).await {
            Ok(data) => { if let Some(msg) = self.changed(id, data) { c.hub.send(msg); } }
            Err(e) => eprintln!("Source {id}: {e}"),
        }
    }

    /// One loop per source: scans while someone is looking, sleeps otherwise
    pub async fn run(&'static self, c: &'static Ctx, id: &'static str) {
        let i = idx(id).unwrap();
        loop {
            // taken before anything is decided: a page that comes back meanwhile still counts
            let (joined, shown) = (c.hub.joined.notified(), c.hub.shown.notified());
            // k8s publishes only kubectl and the contexts, when a probe asks: rows go back in each fetch's own answer
            if id == "k8s" { self.pokes[i].notified().await; }
            else if asleep(id, c.hub.clients(), c.hub.watched()) || TAB_GATED.contains(&id) && c.settings.tab_hidden(id) {
                tokio::select! { _ = joined => {}, _ = shown => {}, _ = self.pokes[i].notified() => {} }
                continue;
            }
            self.poll(c, id).await;
            if id == "k8s" { continue; }
            tokio::select! {
                _ = tokio::time::sleep(self.interval(id, c.hub.watched())) => {}
                _ = self.pokes[i].notified() => {}
                _ = joined => {}
                _ = shown, if slowed(id) => {}
            }
        }
    }
}

/// Nobody needs this source now. A covered page still tells of finished agents and plan limits, and
/// Home's alerts and the charts need their readings; the app list only fills the screen.
pub(crate) fn asleep(id: &str, clients: usize, watched: bool) -> bool { clients == 0 || !watched && id == "apps" }

/// Read less often, or not at all, while the page is covered: read again as it returns
fn slowed(id: &str) -> bool { matches!(id, "sessions" | "apps" | "coding") }

/// The error sources return for an id that isn't in their last scan
pub fn gone(msg: &str) -> ApiErr { ApiErr::gone(msg) }

pub fn unknown() -> ApiErr { ApiErr::gone("Unknown action") }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_covered_page_pauses_only_the_app_list() {
        let s = Sources::default();
        for id in IDS {
            assert!(asleep(id, 0, false), "{id} with no page");
            assert!(!asleep(id, 1, true), "{id} in view");
            assert_eq!(asleep(id, 1, false), id == "apps", "{id} covered");
            assert!(s.interval(id, false) <= s.interval(id, true).max(Duration::from_secs(5)), "{id}: Home reads every 5 s");
            assert!(slowed(id) || s.interval(id, false) == s.interval(id, true), "{id} is read again on return");
        }
    }

    #[test]
    fn only_changed_messages_are_sent_and_the_latest_is_kept() {
        let s = Sources::default();
        assert!(s.changed("apps", json!([1])).is_some());
        assert!(s.changed("apps", json!([1])).is_none());
        let msg = s.changed("apps", json!([2])).unwrap();
        assert_eq!(&*msg, r#"{"type":"source","id":"apps","data":[2]}"#);
        assert!(s.changed("apps", json!([2])).is_none());
        assert_eq!(s.latest(), [msg]);
    }
}

#[cfg(target_os = "macos")]
#[cfg(test)]
#[test]
fn refresh_notifications_for_each_source_action() {
    use futures_util::FutureExt;

    // The two lists on each row give actions that wake the poller and actions that leave it asleep.
    let cases = [
        ("sessions", "kill rename show unknown", ""),
        ("containers", "stack locateCompose canShell stopK8s start stop restart removeContainer removeImage removeVolume prune appInstall appCancel appUninstall unknown", "apps appPlan appFolder appProgress appSecrets"),
        ("apps", "quit forceQuit kill show reveal restart unknown", ""),
        ("coding", "focus worktreeRemove stop unknown", "worktrees"),
        ("agents", "start reply stop dismiss unknown", "models"),
        ("limits", "unknown", ""),
        ("home", "kill reveal usageClear usageReveal unknown", "top usage usageInfo netKeep"),
        ("machines", "sshTarget pinPort nearby add act sessions sshCheck customize picture repair confirm remove unknown", "usage portHealth portPhone"),
        ("storage", "scan stop thinSnapshots run stopClean trash uninstall dupes dupesTrash fda unknown", "tree clean reveal freed volumes chooseFolder trashCheck dupesLook dupesReveal fdaNow appOpen apps"),
        ("jobs", "name tryStop create save toggle delete run bulk unknown", "detail reveal probe which complete dryrun pick try log"),
        ("k8s", "probe unknown", "object fetch namespaces clusters clusterCreate"),
    ];
    assert_eq!(cases.map(|(id, _, _)| id), IDS);
    let sources = Sources::default();
    for (id, yes, no) in cases {
        for (expected, actions) in [(true, yes), (false, no)] {
            for action in actions.split_whitespace() {
                sources.refresh_after_action(id, action);
                let notified = sources.pokes[idx(id).unwrap()].notified().now_or_never();
                assert_eq!(notified.is_some(), expected, "{id}/{action}");
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[cfg(test)]
#[tokio::test]
async fn failed_dispatch_uses_the_same_refresh_policy() {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let c = crate::state::test_ctx(dir.path());
    for (name, refresh) in [("stopClean", true), ("trashCheck", false), ("unknown", true)] {
        assert!(c.sources.action(&c, "storage", name, &json!({"step":42, "path":42})).await.is_err());
        assert_eq!(c.sources.pokes[idx("storage").unwrap()].notified().now_or_never().is_some(), refresh);
    }
}
