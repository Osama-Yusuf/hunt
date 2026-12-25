//! Alerts: tells you when something needs you, with the window closed too, as a macOS notification
//! and through the channels you add. All of it is off until you turn it on, and then it costs one
//! pass a minute over what Hunt reads anyway (engine.rs decides, send.rs sends).
//!
//!   ~/Library/Application Support/Hunt/alerts.json        (0600) channels, with their addresses and tokens
//!   ~/Library/Application Support/Hunt/alerts-told.json   (0600) problems told and not cleared yet, and which channels know
use crate::sources::machines::{mkdir, random_hex, write_private, Answer};
use crate::state::Ctx;
use crate::util::{basename, now_ms, ApiErr, ApiResult, Get};
use engine::{Engine, Event, Key, Kind, Now, Problem, CHANGED};
use send::{plain, Service};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

mod engine;
mod send;

const FILE: &str = "alerts.json";
const TOLD: &str = "alerts-told.json";
const MAC: &str = "mac";
const MOST: usize = 10; // channels
const HOUR: i64 = 3_600_000;
const NAME: usize = 60;
const UNREAD: &str = "Hunt couldn't read your alerts, and nothing is sent until it can. It tries again every minute";

/// No Debug here: the address and the token are secrets
#[derive(Clone, Serialize, Deserialize)]
struct Channel { id: String, service: Service, name: String, url: String, #[serde(default)] token: String, events: BTreeSet<Kind> }

#[derive(Clone, Default)]
struct Config {
    mac: BTreeSet<Kind>,
    channels: Vec<Channel>,
    /// what this version doesn't know in the file: does nothing, and is saved as it was
    other: File,
    /// why the page doesn't show everything
    unread: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct File { mac: Vec<Value>, channels: Vec<Value> }

impl Config {
    fn file(&self) -> File {
        let all = |a: Value, b: &[Value]| a.as_array().into_iter().flatten().chain(b).cloned().collect();
        File { mac: all(json!(self.mac), &self.other.mac), channels: all(json!(self.channels), &self.other.channels) }
    }
    fn wanted(&self) -> BTreeSet<Kind> { self.channels.iter().flat_map(|c| &c.events).chain(&self.mac).copied().collect() }
    fn off(&self) -> bool { self.wanted().is_empty() && !self.channels.iter().any(|c| c.service == Service::Kuma) }
}

type Told = BTreeMap<Key, Problem>;

/// One problem a channel knows of
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Heard {
    /// when it was told: the same thing going wrong again is another problem
    at: i64,
    cleared: String,
    /// when it ended: the all-clear is due
    over: Option<i64>,
    /// times the last word on it may or may not have arrived; 0 is certain
    maybe: u32,
}
/// A message that may have arrived is sent this many times and then counts as told
const MAYBE: u32 = 3;

/// Each minute what a channel has heard is held against what's true, and the difference is its next
/// message. `heard` changes only once a message has an outcome, so no failure or restart loses news.
#[derive(Default)]
struct Outbox { heard: BTreeMap<Key, Heard>, flying: BTreeMap<Key, Heard>, tries: u32, tried: i64, wait: i64, busy: bool, error: Option<String>, sent: Option<i64> }

impl Outbox {
    /// The minute's news: what's over, and what this channel no longer asks for
    fn note(&mut self, events: &[Event], told: &Told, kinds: &BTreeSet<Kind>) {
        for heard in [&mut self.heard, &mut self.flying] {
            heard.retain(|k, h| {
                let on = told.get(k).is_some_and(|p| p.at == h.at);
                if !on && h.over.is_none() { (h.over, h.maybe) = (events.iter().find(|e| e.cleared && e.key == *k).map(|e| e.at), 0); }
                // over without an all-clear: unpinned or unpaired
                kinds.contains(&k.0) && (on || h.over.is_some())
            });
        }
    }

    /// The next message's events, unless one is on its way or it isn't time to try again
    fn take(&mut self, told: &Told, kinds: &BTreeSet<Kind>, now: i64) -> Vec<Event> {
        if self.busy { return vec![]; }
        let mut batch: Vec<Event> = self.heard.iter().filter_map(|(k, h)| Some(Event { key: k.clone(), cleared: true, title: h.cleared.clone(), body: String::new(), at: h.over? })).collect();
        let mut flying = BTreeMap::new();
        for (k, p) in told.iter().filter(|(k, _)| kinds.contains(&k.0)) {
            let maybe = self.heard.get(k).filter(|h| h.at == p.at).map(|h| h.maybe);
            if maybe.is_some_and(|n| n == 0 || n >= MAYBE) { continue; }
            batch.push(Event { key: k.clone(), cleared: false, title: p.title.clone(), body: p.body.clone(), at: p.at });
            flying.insert(k.clone(), Heard { at: p.at, cleared: p.cleared.clone(), over: None, maybe: maybe.unwrap_or(0) });
        }
        if batch.is_empty() { (self.tries, self.wait) = (0, 0); return batch; }
        // a clock set back is outside the wait too
        if (0..self.wait).contains(&(now - self.tried)) { return vec![]; }
        (self.busy, self.tried, self.flying) = (true, now, flying);
        batch
    }

    fn done(&mut self, events: Vec<Event>, r: Result<(), send::Fail>, now: i64) {
        self.busy = false;
        let flying = std::mem::take(&mut self.flying);
        let maybe = r.as_ref().is_err_and(|f| f.maybe);
        let arrived = r.is_ok() || maybe;
        match r {
            Ok(()) => (self.tries, self.wait, self.error, self.sent) = (0, 0, None, Some(now)),
            Err(f) => {
                self.error = Some(f.msg);
                // again in 1, 2, 4 minutes and so on up to half an hour; hourly when it was turned down
                self.wait = if f.again { (30_000 << self.tries.min(6)).max(50_000) } else { HOUR };
                self.tries += 1;
            }
        }
        if !arrived { return; }
        for e in events.iter().filter(|e| e.cleared) {
            let Some(h) = self.heard.get_mut(&e.key) else { continue };
            h.maybe += 1;
            if !maybe || h.maybe >= MAYBE { self.heard.remove(&e.key); }
        }
        self.heard.extend(flying.into_iter().map(|(k, h)| (k, Heard { maybe: if maybe { h.maybe + 1 } else { 0 }, ..h })));
    }
}

/// What a restart must not forget
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved { told: Vec<(Key, Problem)>, heard: BTreeMap<String, Vec<(Key, Heard)>> }

#[derive(Default)]
struct Live { engine: Option<Engine>, told: Told, out: HashMap<String, Outbox>, saved: Saved, forgotten: bool }

impl Live {
    fn load(&mut self, saved: Saved) -> Engine {
        for (id, heard) in saved.heard.clone() { self.out.entry(id).or_default().heard = heard.into_iter().collect(); }
        let engine = Engine::new(saved.told.iter().cloned().collect());
        (self.saved, self.forgotten) = (saved, false);
        engine
    }

    /// A pid means nothing after a restart, so what is still wrong with one isn't kept
    fn state(&self) -> Saved {
        let kept = |k: &Key| k.0 != Kind::Cpu;
        Saved {
            told: self.told.iter().filter(|(k, _)| kept(k)).map(|(k, p)| (k.clone(), p.clone())).collect(),
            heard: self.out.iter().map(|(id, o)| (id.clone(), o.heard.iter().filter(|(k, h)| kept(k) || h.over.is_some()).map(|(k, h)| (k.clone(), h.clone())).collect::<Vec<_>>())).filter(|(_, h)| !h.is_empty()).collect(),
        }
    }

    /// Written only when something changed
    fn save(&mut self, dir: &Path) {
        let now = self.state();
        if now == self.saved { return; }
        match save(dir, TOLD, &now) { Ok(()) => self.saved = now, Err(e) => eprintln!("Alerts: {e}") }
    }

    /// Turned off: what was told is forgotten, so turning alerts on later starts fresh. The file goes
    /// even when nothing was read from it yet, and once is enough
    fn forget(&mut self, dir: &Path) {
        if self.forgotten && self.engine.is_none() && self.told.is_empty() { return; }
        (self.engine, self.saved) = (None, Saved::default());
        self.told.clear();
        for o in self.out.values_mut() { o.heard.clear(); o.flying.clear(); }
        self.forgotten = match std::fs::remove_file(dir.join(TOLD)) { Err(e) => e.kind() == std::io::ErrorKind::NotFound, Ok(()) => true };
    }
}

fn wanted_by(ch: &Channel, told: &Told) -> Vec<String> { told.iter().filter(|(k, _)| ch.events.contains(&k.0)).map(|(_, p)| p.title.clone()).collect() }

#[derive(Default)]
pub struct Alerts { cfg: Mutex<Option<Config>>, live: Mutex<Live> }

fn read<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Option<T> { serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok() }

fn known<T: serde::de::DeserializeOwned, C: FromIterator<T>>(all: Vec<Value>, other: &mut Vec<Value>) -> C {
    all.into_iter().filter_map(|v| serde_json::from_value(v.clone()).map_err(|_| other.push(v)).ok()).collect()
}

/// The channels. An error is a read that may work the next time; a file that makes no sense is set
/// aside, so the next change doesn't write over it.
fn stored(dir: &Path) -> std::io::Result<Config> {
    let (f, bad) = (dir.join(FILE), dir.join(format!("{FILE}.bad")));
    let aside = || Some(format!("{FILE} couldn't be understood. It was kept as {FILE}.bad, next to Hunt's settings, and alerts start empty"));
    let bytes = match std::fs::read(&f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config { unread: bad.exists().then(aside).flatten(), ..Default::default() }),
        r => r?,
    };
    let Ok(file) = serde_json::from_slice::<File>(&bytes) else {
        std::fs::rename(&f, &bad)?;
        return Ok(Config { unread: aside(), ..Default::default() });
    };
    let mut other = File::default();
    let (mac, channels) = (known(file.mac, &mut other.mac), known(file.channels, &mut other.channels));
    let n = other.channels.len();
    let unread = (n > 0).then(|| format!("This version of Hunt doesn't understand {n} channel{} in {FILE}. Nothing is sent there, and the file keeps {}", if n == 1 { "" } else { "s" }, if n == 1 { "it" } else { "them" }));
    Ok(Config { mac, channels, other, unread })
}

/// Readable by you alone from the first byte, and swapped in whole
fn save(dir: &Path, name: &str, v: &impl Serialize) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    mkdir(dir)?;
    match std::fs::remove_file(&tmp) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e), _ => {} }
    write_private(&tmp, &serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(tmp, dir.join(name))
}

fn kinds(v: &Value) -> ApiResult<BTreeSet<Kind>> { serde_json::from_value(v.clone()).map_err(|_| ApiErr::bad("Unknown alert")) }

fn default_name(s: Service) -> &'static str {
    match s { Service::Ntfy => "ntfy", Service::Discord => "Discord", Service::Slack => "Slack", Service::Webhook => "Webhook", Service::Kuma => "Uptime Kuma" }
}

/// Made-up channels for the demo. Nothing is ever sent there: tick and test stop before that
fn demo() -> Config {
    let ch = |id: &str, service, name: &str, url: &str, events: &[Kind]| Channel { id: id.into(), service, name: name.into(), url: url.into(), token: String::new(), events: events.iter().copied().collect() };
    Config { mac: [Kind::Offline, Kind::Cpu, Kind::Limits].into(), channels: vec![
        ch("d1", Service::Ntfy, "My phone", "https://ntfy.example.com/made-up", &[Kind::Offline, Kind::Ports, Kind::Disk]),
        ch("d2", Service::Discord, "Homelab", "https://discord.com/api/webhooks/1/made-up", &[Kind::Offline, Kind::Machines]),
        ch("d3", Service::Kuma, "Uptime Kuma", "http://kuma.local:3001/api/push/made-up", &[Kind::Offline, Kind::Machines]),
    ], ..Default::default() }
}

impl Alerts {
    fn config(&self, c: &Ctx) -> Config {
        let mut cur = self.cfg.lock().unwrap();
        if let Some(cfg) = &*cur { return cfg.clone(); }
        match if c.demo { Ok(demo()) } else { stored(&c.data) } {
            Ok(cfg) => cur.insert(cfg).clone(),
            // not kept: the next look reads it again
            Err(_) => Config { unread: Some(UNREAD.into()), ..Default::default() },
        }
    }

    /// Changes the channels and saves them; nothing changes when saving fails
    fn change(&self, c: &Ctx, f: impl FnOnce(&mut Config) -> ApiResult<()>) -> ApiResult<()> {
        self.config(c);
        let mut cur = self.cfg.lock().unwrap();
        let mut next = cur.clone().ok_or_else(|| ApiErr::new(500, UNREAD))?;
        f(&mut next)?;
        if next.other.channels.is_empty() { next.unread = None; } // the file makes sense from here on
        if !c.demo { save(&c.data, FILE, &next.file()).map_err(|e| ApiErr::new(500, format!("Could not save your alerts: {e}")))?; }
        if next.off() || cur.as_ref().is_some_and(Config::off) { self.live.lock().unwrap().forget(&c.data); }
        *cur = Some(next);
        Ok(())
    }

    /// The machines have to be read each minute even when nothing else needs it
    pub(crate) fn watches_machines(&self, c: &Ctx) -> bool {
        let w = self.config(c).wanted();
        !c.demo && [Kind::Offline, Kind::Ports, Kind::Machines].iter().any(|k| w.contains(k))
    }

    /// For the page: hosts, never whole addresses or tokens
    pub fn list(&self, c: &Ctx) -> Value {
        let cfg = self.config(c);
        let live = self.live.lock().unwrap();
        let channels: Vec<Value> = cfg.channels.iter().map(|ch| {
            let o = live.out.get(&ch.id);
            json!({ "id": ch.id, "service": ch.service, "name": ch.name, "events": ch.events, "token": !ch.token.is_empty(),
                "address": send::address(ch.service, &ch.url).map(|u| send::masked(&u)).unwrap_or_default(),
                "error": o.and_then(|o| o.error.as_ref()), "sent": o.and_then(|o| o.sent) })
        }).collect();
        json!({ "mac": { "id": MAC, "events": cfg.mac }, "channels": channels, "demo": c.demo, "unread": cfg.unread })
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        let id = p.str_of("id");
        match name {
            "add" => {
                let service: Service = serde_json::from_value(p["service"].clone()).map_err(|_| ApiErr::bad("Pick a kind of channel"))?;
                let url = send::address(service, p.str_of("url")).map_err(ApiErr::bad)?;
                if url.scheme() == "http" && !c.demo { if let Err(f) = send::on_lan(&url).await { if !f.again { return Err(ApiErr::bad(f.msg)); } } }
                let token = p.str_of("token").trim();
                if token.len() > 1000 || !token.bytes().all(|b| b.is_ascii_graphic()) { return Err(ApiErr::bad("That access token has characters a token can't have")); }
                let token = if matches!(service, Service::Ntfy | Service::Webhook) { token } else { "" };
                if !token.is_empty() && url.password().is_some() { return Err(ApiErr::bad("Use the password in the address or an access token, not both")); }
                let name = Some(plain(p.str_of("name"), 40)).filter(|n| !n.is_empty()).unwrap_or_else(|| default_name(service).into());
                let ch = Channel { id: random_hex(6), service, name, url: url.into(), token: token.into(), events: kinds(&p["events"])? };
                self.change(c, |cfg| {
                    if cfg.channels.len() >= MOST { return Err(ApiErr::bad(format!("{MOST} channels is the most. Remove one first"))); }
                    if cfg.channels.iter().any(|x| x.url == ch.url) { return Err(ApiErr::bad("That channel is already here")); }
                    cfg.channels.push(ch);
                    Ok(())
                })?;
            }
            "set" => {
                let events = kinds(&p["events"])?;
                self.change(c, |cfg| {
                    if id == MAC { cfg.mac = events; return Ok(()); }
                    cfg.channels.iter_mut().find(|x| x.id == id).ok_or_else(|| ApiErr::gone("That channel is gone"))?.events = events;
                    Ok(())
                })?;
            }
            "remove" => {
                self.change(c, |cfg| {
                    let n = cfg.channels.len();
                    cfg.channels.retain(|x| x.id != id);
                    if cfg.channels.len() == n { Err(ApiErr::gone("That channel is gone")) } else { Ok(()) }
                })?;
                self.live.lock().unwrap().out.remove(id);
            }
            "test" => self.test(c, id).await?,
            _ => return Err(ApiErr::gone("Unknown action")),
        }
        Ok(self.list(c))
    }

    async fn test(&self, c: &Ctx, id: &str) -> ApiResult<()> {
        let m = send::test_message(now_ms());
        if id == MAC {
            if c.demo { return Ok(()); }
            if !crate::state::can_notify() { return Err(ApiErr::bad("Only the Hunt app can show notifications, not a browser")); }
            crate::state::notify(&m.title, &m.body);
            return Ok(());
        }
        let ch = self.config(c).channels.into_iter().find(|x| x.id == id).ok_or_else(|| ApiErr::gone("That channel is gone"))?;
        if c.demo { return Ok(()); }
        // how things are now: a made-up "up" would clear a problem over there
        let r = if ch.service == Service::Kuma { let bad = wanted_by(&ch, &self.live.lock().unwrap().told); send::heartbeat(&c.local_http, &ch.url, &bad).await } else { send::message(&c.local_http, ch.service, &ch.url, &ch.token, &m).await };
        let mut live = self.live.lock().unwrap();
        let o = live.out.entry(ch.id).or_default();
        match r {
            Ok(()) => { (o.error, o.sent, o.tries, o.wait) = (None, Some(m.at), 0, 0); Ok(()) } // it works again: what waits goes next
            Err(f) => { o.error = Some(f.msg.clone()); Err(ApiErr::new(502, f.msg)) }
        }
    }

    /// Once a minute, right after the machines were read. Sending runs on its own and never holds this up.
    pub async fn tick(&'static self, c: &'static Ctx) { self.tick_at(c, now_ms()).await }

    pub(crate) async fn tick_at(&'static self, c: &'static Ctx, now: i64) {
        if c.demo { return; }
        let cfg = self.config(c);
        if cfg.off() { if self.cfg.lock().unwrap().is_some() { self.live.lock().unwrap().forget(&c.data); } return; }
        let want = cfg.wanted();
        let mut engine = { let mut l = self.live.lock().unwrap(); l.engine.take().unwrap_or_else(|| l.load(read(&c.data, TOLD).unwrap_or_default())) };
        let Readings { found, online, tools } = Readings::take(c, &want, &engine, now).await;
        let events = engine.step(now, found, |k| if want.contains(&k.0) { absent(k, &online, &tools) } else { Now::Gone });
        let cfg = self.config(c);
        let mut live = self.live.lock().unwrap();
        live.told = engine.told.clone();
        live.engine = Some(engine);
        let Live { told, out, .. } = &mut *live;

        let mac = out.entry(MAC.into()).or_default();
        mac.note(&events, told, &cfg.mac);
        let news = mac.take(told, &cfg.mac, now);
        // what Hunt already shows a notification for doesn't get a second one here
        let s = c.settings.get();
        let mine = for_mac(&news, s["notifications"] == true, s["diskLowAlert"] == true);
        mac.done(news, Ok(()), now);
        if !mine.is_empty() { let m = send::compose(mine, now); crate::state::notify(&m.title, &m.body); }

        for ch in cfg.channels {
            let o = out.entry(ch.id.clone()).or_default();
            if ch.service == Service::Kuma {
                if std::mem::replace(&mut o.busy, true) { continue; }
                let bad = wanted_by(&ch, told);
                tokio::spawn(async move { let r = send::heartbeat(&c.local_http, &ch.url, &bad).await; self.finish(c, &ch.id, vec![], r, now); });
                continue;
            }
            o.note(&events, told, &ch.events);
            let batch = o.take(told, &ch.events, now);
            if batch.is_empty() { continue; }
            tokio::spawn(async move {
                let m = send::compose(batch, now);
                let r = send::message(&c.local_http, ch.service, &ch.url, &ch.token, &m).await;
                self.finish(c, &ch.id, m.events, r, now);
            });
        }
        live.save(&c.data);
    }

    /// Nothing to note when the channel was removed meanwhile
    fn finish(&self, c: &Ctx, id: &str, events: Vec<Event>, r: Result<(), send::Fail>, now: i64) {
        let mut live = self.live.lock().unwrap();
        if let Some(o) = live.out.get_mut(id) { o.done(events, r, now); live.save(&c.data); }
    }
}

fn for_mac(events: &[Event], ports_told: bool, disk_told: bool) -> Vec<Event> {
    events.iter().filter(|e| match e.key.0 {
        // the port notifications are about this Mac's ports only; a machine's has its id in front
        Kind::Ports => !ports_told || e.key.1.contains('/'),
        Kind::Disk => !disk_told || e.cleared,
        _ => true,
    }).cloned().collect()
}

struct Readings {
    found: BTreeMap<Key, Now>,
    /// machine -> whether it answered
    online: HashMap<String, bool>,
    /// plan -> whether its limits could be read
    tools: HashMap<String, bool>,
}

/// What it means that something isn't among the minute's readings
fn absent(k: &Key, online: &HashMap<String, bool>, tools: &HashMap<String, bool>) -> Now {
    let of = k.1.split(':').next().unwrap_or("");
    match k.0 {
        Kind::Offline | Kind::Ports => Now::Gone,
        Kind::Machines => match online.get(of) { Some(true) => Now::Good, Some(false) => Now::Unknown, None => Now::Gone },
        Kind::Cpu | Kind::Disk => Now::Good,
        Kind::Limits => if tools.get(of) == Some(&true) { Now::Gone } else { Now::Unknown },
    }
}

impl Readings {
    async fn take(c: &Ctx, want: &BTreeSet<Kind>, engine: &Engine, now: i64) -> Readings {
        let mut found = BTreeMap::new();
        let mut online = HashMap::new();
        if [Kind::Offline, Kind::Ports, Kind::Machines].iter().any(|k| want.contains(k)) {
            let mut state = vec![];
            for (m, r) in c.sources.machines.readings(now) {
                let (id, name) = (m.str_of("id").to_string(), plain(m.str_of("name"), 40));
                let pins = m["portPins"].as_array().into_iter().flatten().filter_map(|p| p.as_str());
                let open = r.as_ref().and_then(|r| r.ports.as_ref());
                if want.contains(&Kind::Ports) { for p in pins { found.insert((Kind::Ports, format!("{id}/{p}")), open.map_or(Now::Unknown, |o| port(&format!("{} on {name}", p.trim_end_matches("/tcp")), o.contains(p)))); } }
                if want.contains(&Kind::Machines) { for i in r.iter().flat_map(|r| &r.items) { if let Some(p) = machine_problem(&name, i) { found.insert((Kind::Machines, i.str_of("id").into()), Now::Bad(p)); } } }
                // near its line: not over yet, so a disk that hovers there is told once
                for k in r.iter().flat_map(|r| &r.nearly) { let k = (Kind::Machines, k.clone()); if engine.told.contains_key(&k) { found.insert(k, Now::Unknown); } }
                if want.contains(&Kind::Offline) { found.insert((Kind::Offline, format!("{id}{CHANGED}")), key(&name, r.as_ref().map(|r| &r.answer))); }
                online.insert(id.clone(), matches!(r.as_ref().map(|r| &r.answer), Some(Answer::Online)));
                state.push((id, r.map_or(Now::Unknown, |r| machine(&name, &r.answer))));
            }
            if want.contains(&Kind::Offline) && !state.is_empty() {
                // asked only when one is down: a Mac with no network can't tell
                let here = !state.iter().any(|(_, n)| matches!(n, Now::Bad(_))) || crate::sources::home::default_iface().await.is_some();
                found.extend(engine.machines(state, here));
            }
        }
        if want.contains(&Kind::Ports) { if let Some(ports) = c.ports_read() {
            for p in c.settings.get()["favorites"].as_array().into_iter().flatten().filter_map(|p| u16::try_from(p.as_u64()?).ok()) {
                let key = (Kind::Ports, p.to_string());
                let now = if ports.iter().any(|x| x["port"] == p) { Now::Good }
                    else if !engine.known(&key) { Now::Unknown }
                    // off the list isn't down: its runtime may be hidden in Settings, or another user's
                    else { port(&p.to_string(), answers(p).await) };
                found.insert(key, now);
            }
        } }
        if want.contains(&Kind::Cpu) {
            // the minute's own reading refreshes the agents when the usage history is on
            if c.hub.clients() == 0 && c.settings.get()["usageHistory"] == json!(false) { c.sources.poll(c, "coding").await; }
            for i in c.sources.home.watch(c) { if let Some(p) = home_problem(&i) { found.insert((Kind::Cpu, i.str_of("id").into()), Now::Bad(p)); } }
            for k in engine.told.keys().filter(|k| k.0 == Kind::Cpu && c.sources.home.too_soon(&k.1, now)) { found.entry(k.clone()).or_insert(Now::Unknown); }
        }
        if want.contains(&Kind::Disk) {
            let free = crate::sources::storage::free_bytes().unwrap_or(0) as f64 / 1e9;
            let line = c.settings.get()["diskLowGB"].as_f64().unwrap_or(15.0);
            found.insert((Kind::Disk, String::new()), disk(free, line, engine.told.contains_key(&(Kind::Disk, String::new()))));
        }
        let mut tools = HashMap::new();
        if want.contains(&Kind::Limits) {
            let at = |l: &Option<Value>| l.as_ref().and_then(|l| l["at"].as_i64()).unwrap_or(0);
            let mut l = c.sources.limits.last();
            // a page reads them every 5 minutes; with none open, this does
            if c.hub.clients() == 0 && now - at(&l) >= 290_000 { c.sources.poll(c, "limits").await; l = c.sources.limits.last(); }
            for t in l.iter().flat_map(|l| l["tools"].as_array()).flatten() {
                tools.insert(t.str_of("tool").to_string(), t.get("error").is_none_or(Value::is_null));
                for l in t["limits"].as_array().into_iter().flatten() {
                    found.insert((Kind::Limits, format!("{}:{}", t.str_of("tool"), l.str_of("label"))), limit(t.str_of("tool"), l, now));
                }
            }
        }
        Readings { found, online, tools }
    }
}

/// Something still answers on this port of this Mac
async fn answers(port: u16) -> bool {
    tokio::time::timeout(Duration::from_secs(1), tokio::net::TcpStream::connect(("localhost", port))).await.is_ok_and(|r| r.is_ok())
}

fn problem(title: String, body: impl Into<String>, cleared: String) -> Problem { Problem { title, body: body.into(), cleared, at: 0 } }

fn port(what: &str, open: bool) -> Now {
    if open { return Now::Good; }
    Now::Bad(problem(format!("Port {what} is down"), "You pinned it, and nothing listens on it any more.", format!("Port {what} is back up")))
}

fn machine(name: &str, a: &Answer) -> Now {
    match a {
        Answer::Online => Now::Good,
        Answer::Offline => Now::Bad(problem(format!("{name} is offline"), "It stopped answering.", format!("{name} is back online"))),
        Answer::KeyChanged => Now::Unknown, // something answers, and key() has its say
    }
}

fn key(name: &str, a: Option<&Answer>) -> Now {
    match a {
        Some(Answer::Online) => Now::Good,
        Some(Answer::KeyChanged) => Now::Bad(problem(format!("{name}'s key changed"), "It may have been reinstalled, or someone is impersonating it. Hunt stopped talking to it.", format!("{name} has its own key again"))),
        _ => Now::Unknown,
    }
}

fn disk(free: f64, line: f64, told: bool) -> Now {
    if free <= 0.0 { return Now::Unknown; }
    match crate::sources::storage::low_now(free, line, told) {
        Some(false) => Now::Good,
        None if !told => Now::Good,
        None if free > line => Now::Unknown, // some room, not enough to call it over
        _ => Now::Bad(problem("Disk almost full".into(), format!("{free:.0} GB left. Storage shows what's taking the space."), "The disk has room again".into())),
    }
}

fn limit(tool: &str, l: &Value, now: i64) -> Now {
    let (used, label) = (l.f64_of("used"), plain(l.str_of("label"), 40).to_lowercase());
    if used < crate::sources::home::LIMIT_AT { return Now::Good; }
    let body = l["resetsAt"].as_i64().filter(|r| *r > now).map_or("Running low".into(), |r| format!("Resets in {}", span(r - now)));
    Now::Bad(problem(format!("{tool}: {:.0}% of the {label} limit left", (100.0 - used).max(0.0)), body, format!("{tool}: the {label} limit has room again")))
}

fn span(ms: i64) -> String {
    let m = (ms / 60_000).max(1);
    match m { 0..60 => format!("{m} min"), 60..2880 => format!("{} h {} min", m / 60, m % 60), _ => format!("{} days", m / 1440) }
}

fn gb(mb: f64) -> String { format!("{:.1} GB", mb / 1024.0) }

/// CPU and memory read the same on this Mac and on a machine
fn heavy(who: &str, i: &Value) -> Option<Problem> {
    let back = format!("{who} is back to normal");
    match i.str_of("type") {
        "cpu" => Some(problem(format!("{who} is using {:.0}% CPU", i.f64_of("value")), "It has been for minutes. 100% is one core.", back)),
        "mem" => Some(problem(format!("{who} keeps taking more memory"), format!("{} now, up from {} in 10 minutes.", gb(i.f64_of("value")), gb(i.f64_of("from"))), back)),
        _ => None,
    }
}

fn home_problem(i: &Value) -> Option<Problem> {
    let s = &i["subject"];
    // an agent's name can be what you asked it: its tool and folder say enough outside this Mac
    let name = if s.str_of("kind") == "agent" { s.str_of("agent") } else { s.str_of("name") };
    // a home folder's name is the account's
    let cwd = Path::new(s.str_of("cwd"));
    let own = cwd == crate::util::home() || cwd.parent() == Some(Path::new("/Users"));
    let (name, dir) = (plain(name, NAME), if own { String::new() } else { plain(basename(s.str_of("cwd")), 40) });
    heavy(&if dir.is_empty() { name } else { format!("{name} in {dir}") }, i)
}

/// The Machines tab's own cards, the ones that need someone: not finished agents or things to tidy
fn machine_problem(on: &str, i: &Value) -> Option<Problem> {
    let pct = format!("{:.0}%", i.f64_of("value"));
    let s = &i["subject"];
    match i.str_of("type") {
        "cpu" | "mem" => heavy(&format!("{on}: {}", plain(s.str_of("name"), NAME)), i),
        "crash" => { let n = plain(s.str_of("name"), NAME); Some(problem(format!("{on}: {n} keeps restarting"), "The container starts and stops in a loop.", format!("{on}: {n} stopped restarting"))) }
        "disk" => { let d = plain(s.str_of("mount"), NAME); Some(problem(format!("{on}: {d} is {pct} full"), format!("{:.0} GB left.", i.f64_of("free") / 1e9), format!("{on}: {d} has room again"))) }
        "pressure" => Some(problem(format!("{on} is almost out of memory"), format!("{pct} used, and over 90% for 5 minutes."), format!("{on} has memory again"))),
        "busy" => Some(problem(format!("{on}'s CPU is busy"), format!("{pct} used, and over 90% for 5 minutes."), format!("{on}'s CPU has calmed down"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::{AtomicU16, Ordering}, Arc};

    fn event(key: Key, cleared: bool) -> Event { Event { key, cleared, title: "t".into(), body: String::new(), at: 0 } }
    fn down(msg: &str, again: bool) -> Result<(), send::Fail> { Err(send::Fail { msg: msg.into(), again, maybe: false }) }

    #[tokio::test]
    async fn channels_are_saved_for_you_alone_and_shown_without_their_secrets() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let c = crate::state::test_ctx(dir.path());
        let a = Alerts::default();
        assert!(a.config(&c).off() && !a.watches_machines(&c), "off until you turn it on");
        assert!(!dir.path().join(FILE).exists());
        let add = json!({ "service": "ntfy", "url": "https://ntfy.sh/secret-topic", "token": "tk_secret", "events": ["offline"] });
        let l = a.action(&c, "add", &add).await.unwrap();
        assert!(!l.to_string().contains("secret"), "{l}");
        assert_eq!((l["channels"][0]["address"].clone(), l["channels"][0]["name"].clone(), l["channels"][0]["token"].clone()), (json!("ntfy.sh/••••••"), json!("ntfy"), json!(true)));
        let file = dir.path().join(FILE);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(std::fs::read_to_string(&file).unwrap().contains("secret-topic"));
        assert!(!crate::settings::Settings::load(dir.path().join("settings.json")).get().to_string().contains("secret"));

        assert_eq!(a.action(&c, "add", &add).await.unwrap_err().msg, "That channel is already here");
        for bad in [json!({ "service": "ntfy", "url": "https://ntfy.sh/x", "events": ["nope"] }), json!({ "service": "fax", "url": "https://x.example" }),
            json!({ "service": "webhook", "url": "http://8.8.8.8/secret", "events": [] }), json!({ "service": "ntfy", "url": "https://ntfy.sh/x", "token": "a\nb", "events": [] })] {
            let e = a.action(&c, "add", &bad).await.unwrap_err();
            assert!(e.status == 400 && !e.msg.contains("secret"), "{}", e.msg);
        }
        let id = l["channels"][0]["id"].clone();
        a.action(&c, "set", &json!({ "id": "mac", "events": ["disk"] })).await.unwrap();
        a.action(&c, "set", &json!({ "id": id, "events": [] })).await.unwrap();
        assert_eq!(Alerts::default().config(&c).wanted(), [Kind::Disk].into(), "read back from the file");
        a.action(&c, "remove", &json!({ "id": id })).await.unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("secret"));
        assert_eq!(a.action(&c, "remove", &json!({ "id": id })).await.unwrap_err().status, 404);
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{ half").unwrap();
        let c = stored(dir.path()).unwrap();
        assert!(c.off() && c.unread.is_some());
        assert!(stored(dir.path()).unwrap().unread.is_some(), "still said after a restart");
        let c = crate::state::test_ctx(dir.path());
        let a = Alerts::default();
        assert!(a.list(&c)["unread"].is_string());
        a.change(&c, |_| Ok(())).unwrap();
        assert!(a.list(&c)["unread"].is_null() && dir.path().join("alerts.json.bad").exists());
        assert_eq!(std::fs::read_to_string(dir.path().join("alerts.json.bad")).unwrap(), "{ half");
    }

    #[tokio::test]
    async fn the_demo_sends_and_saves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = crate::state::test_ctx(dir.path());
        c.demo = true;
        let a = Alerts::default();
        for id in ["mac", "d1", "d3"] { a.action(&c, "test", &json!({ "id": id })).await.unwrap(); }
        let l = a.action(&c, "remove", &json!({ "id": "d1" })).await.unwrap();
        assert_eq!(l["channels"].as_array().unwrap().len(), 2);
        assert!(!l.to_string().contains("made-up") && !a.watches_machines(&c));
        assert!(!dir.path().join(FILE).exists());
    }

    #[tokio::test]
    async fn a_minute_goes_from_the_reading_to_the_channel() {
        let dir = tempfile::tempdir().unwrap();
        let c: &'static Ctx = Box::leak(Box::new(crate::state::test_ctx(dir.path())));
        let (at, seen) = send::tests::fake(200, r#"{"ok":true}"#).await;
        c.settings.patch(&json!({ "diskLowGB": 1e9 })); // any disk is almost full
        c.alerts.tick_at(c, 0).await;
        assert!(c.alerts.live.lock().unwrap().engine.is_none(), "off: nothing is read");
        for (service, path) in [("webhook", "/in"), ("kuma", "/api/push/abc")] {
            c.alerts.action(c, "add", &json!({ "service": service, "url": format!("{at}{path}"), "events": ["disk"] })).await.unwrap();
        }
        let wait = |n: usize| { let seen = seen.clone(); async move { for _ in 0..200 { if seen.lock().unwrap().len() >= n { break; } tokio::time::sleep(Duration::from_millis(10)).await; } tokio::time::sleep(Duration::from_millis(30)).await; } };
        for (n, sent) in [(1, 1), (2, 2), (3, 4), (4, 5), (5, 6)] { c.alerts.tick_at(c, n * 60_000).await; wait(sent).await; }
        let heads = || seen.lock().unwrap().iter().map(|s| s.0.clone()).collect::<Vec<_>>();
        let posts = heads().iter().filter(|h| h.starts_with("POST")).count();
        assert_eq!((posts, heads().len()), (1, 6), "one message, and a heartbeat every minute: {:?}", heads());
        assert!(heads()[1].contains("status=up") && heads().last().unwrap().contains("status=down&msg=Disk+almost+full"));
        assert!(std::fs::read_to_string(dir.path().join(TOLD)).unwrap().contains("Disk almost full"));
        assert!(c.alerts.list(c)["channels"][0]["sent"].is_number());
        for ch in c.alerts.config(c).channels { c.alerts.action(c, "remove", &json!({ "id": ch.id })).await.unwrap(); }
        assert!(!dir.path().join(TOLD).exists(), "off again: nothing is left behind");
    }

    /// Hunt with one thing to say: a disk that is full or not, read by the minute
    struct Run { c: &'static Ctx, _dir: tempfile::TempDir, start: i64, minute: i64 }
    impl Run {
        fn new() -> Run {
            let dir = tempfile::tempdir().unwrap();
            let c: &'static Ctx = Box::leak(Box::new(crate::state::test_ctx(dir.path())));
            Run { c, _dir: dir, start: now_ms(), minute: 0 }
        }
        fn full(&self, yes: bool) { self.c.settings.patch(&json!({ "diskLowGB": if yes { 1e9 } else { 1e-6 } })); }
        async fn act(&self, name: &str, p: Value) -> Value { self.c.alerts.action(self.c, name, &p).await.unwrap() }
        async fn webhook(&self, at: &str) -> String {
            let l = self.act("add", json!({ "service": "webhook", "url": format!("{at}/in"), "events": ["disk"] })).await;
            l["channels"].as_array().unwrap().last().unwrap()["id"].as_str().unwrap().into()
        }
        async fn minutes(&mut self, n: i64) {
            for _ in 0..n {
                self.minute += 1;
                self.c.alerts.tick_at(self.c, self.start + self.minute * 60_000).await;
                while self.c.alerts.live.lock().unwrap().out.values().any(|o| o.busy) { tokio::time::sleep(Duration::from_millis(1)).await; }
            }
        }
    }
    impl Run {
        /// Hunt starts again with the files it left
        fn restart(&mut self) { self.c = Box::leak(Box::new(crate::state::test_ctx(self._dir.path()))); }
        /// A channel that has heard of a full disk
        async fn heard(at: &str) -> Run {
            let mut r = Run::new();
            r.full(true);
            r.webhook(at).await;
            r.minutes(4).await;
            r
        }
    }
    const FULL: &str = "Disk almost full";
    const ROOM: &str = "The disk has room again";
    fn titles(seen: &send::tests::Seen) -> Vec<String> { seen.lock().unwrap().iter().map(|s| s.1.str_of("title").into()).collect() }

    #[tokio::test]
    async fn a_problem_still_going_on_is_told_once_the_channel_works() {
        for (status, most) in [(503, 9), (403, 3)] {
            let mood = Arc::new(AtomicU16::new(status));
            let (at, seen) = send::tests::moody(mood.clone(), "").await;
            let mut r = Run::new();
            r.full(true);
            r.webhook(&at).await;
            r.minutes(100).await;
            let tried = titles(&seen).len();
            assert!((1..=most).contains(&tried), "{status}: tried {tried} times in 100 minutes");
            mood.store(200, Ordering::Relaxed);
            r.minutes(70).await;
            assert_eq!(titles(&seen).len(), tried + 1, "{status}: told when it works again, and once");
        }
    }

    #[tokio::test]
    async fn what_ended_before_it_could_be_told_is_no_news() {
        let mood = Arc::new(AtomicU16::new(503));
        let (at, seen) = send::tests::moody(mood.clone(), "").await;
        let mut r = Run::new();
        r.full(true);
        r.webhook(&at).await;
        r.minutes(80).await;
        r.full(false);
        r.minutes(10).await;
        let tried = titles(&seen).len();
        mood.store(200, Ordering::Relaxed);
        r.minutes(70).await;
        assert_eq!(titles(&seen).len(), tried, "no all-clear for what it never heard of");
    }

    #[tokio::test]
    async fn a_channel_added_meanwhile_hears_what_is_going_on() {
        let ((a, one), (b, two)) = (send::tests::fake(200, "").await, send::tests::fake(200, "").await);
        let mut r = Run::new();
        r.full(true);
        r.webhook(&a).await;
        r.minutes(4).await;
        let id = r.webhook(&b).await;
        r.minutes(2).await;
        assert_eq!((titles(&one), titles(&two)), (vec!["Disk almost full".into()], vec!["Disk almost full".to_string()]), "added");
        r.act("set", json!({ "id": id, "events": [] })).await;
        r.minutes(2).await;
        r.act("set", json!({ "id": id, "events": ["disk"] })).await;
        r.minutes(2).await;
        assert_eq!((titles(&one).len(), titles(&two).len()), (1, 2), "ticked again");
        r.full(false);
        r.minutes(8).await;
        for s in [&one, &two] { assert_eq!(titles(s).last().unwrap(), "The disk has room again"); }
    }

    #[tokio::test]
    async fn a_kind_turned_off_takes_back_what_was_waiting() {
        let mood = Arc::new(AtomicU16::new(503));
        let ((a, seen), (b, _)) = (send::tests::moody(mood.clone(), "").await, send::tests::fake(200, "").await);
        let mut r = Run::new();
        r.full(true);
        let id = r.webhook(&a).await;
        r.webhook(&b).await; // the disk is still watched for this one
        r.minutes(3).await;
        let tried = titles(&seen).len();
        assert!(tried > 0);
        r.act("set", json!({ "id": id, "events": [] })).await;
        mood.store(200, Ordering::Relaxed);
        r.minutes(40).await;
        assert_eq!(titles(&seen).len(), tried);
    }

    #[tokio::test]
    async fn a_clock_set_back_does_not_hold_a_channel() {
        let mood = Arc::new(AtomicU16::new(503));
        let (at, seen) = send::tests::moody(mood.clone(), "").await;
        let mut r = Run::new();
        r.full(true);
        r.webhook(&at).await;
        r.minutes(20).await;
        let tried = titles(&seen).len();
        mood.store(200, Ordering::Relaxed);
        r.minute -= 24 * 60;
        r.minutes(3).await;
        assert_eq!(titles(&seen).len(), tried + 1);
    }

    #[tokio::test]
    async fn a_message_cut_off_by_a_restart_goes_out_again() {
        let mood = Arc::new(AtomicU16::new(0));
        let (at, seen) = send::tests::moody(mood.clone(), "").await;
        let mut r = Run::new();
        r.full(true);
        r.webhook(&at).await;
        for n in 1..4 { r.c.alerts.tick_at(r.c, r.start + n * 60_000).await; }
        while titles(&seen).is_empty() { tokio::time::sleep(Duration::from_millis(1)).await; }
        r.minute = 3;
        r.restart();
        r.full(true);
        mood.store(200, Ordering::Relaxed);
        r.minutes(5).await;
        assert_eq!(titles(&seen), [FULL, FULL]);
    }

    #[tokio::test]
    async fn an_all_clear_outlasts_a_long_outage_and_a_restart() {
        for restart in [false, true] {
            let mood = Arc::new(AtomicU16::new(200));
            let (at, seen) = send::tests::moody(mood.clone(), "").await;
            let mut r = Run::heard(&at).await;
            mood.store(503, Ordering::Relaxed);
            r.full(false);
            r.minutes(90).await;
            if restart { r.restart(); r.full(false); }
            let tried = titles(&seen).len();
            mood.store(200, Ordering::Relaxed);
            r.minutes(70).await;
            assert_eq!(titles(&seen)[tried..], [ROOM], "restart: {restart}");
        }
    }

    #[tokio::test]
    async fn a_problem_that_came_back_during_an_outage_still_gets_its_end() {
        let mood = Arc::new(AtomicU16::new(200));
        let (at, seen) = send::tests::moody(mood.clone(), "").await;
        let mut r = Run::heard(&at).await;
        mood.store(503, Ordering::Relaxed);
        for full in [false, true, false] { r.full(full); r.minutes(12).await; }
        let tried = titles(&seen).len();
        mood.store(200, Ordering::Relaxed);
        r.minutes(70).await;
        assert_eq!(titles(&seen)[tried..], [ROOM]);
    }

    #[tokio::test]
    async fn a_channel_that_may_have_it_is_not_told_for_ever() {
        let mood = Arc::new(AtomicU16::new(302));
        let (at, seen) = send::tests::moody(mood.clone(), "").await;
        let mut r = Run::new();
        r.full(true);
        r.webhook(&at).await;
        r.minutes(600).await;
        assert_eq!(titles(&seen), [FULL; 3]);
        assert!(r.c.alerts.list(r.c)["channels"][0]["error"].is_string(), "and the card still says so");
        mood.store(200, Ordering::Relaxed);
        r.full(false);
        r.minutes(8).await;
        assert_eq!(titles(&seen)[3..], [ROOM]);
    }

    #[tokio::test]
    async fn turned_off_before_the_first_minute_forgets_too() {
        let (at, seen) = send::tests::fake(200, "").await;
        let mut r = Run::heard(&at).await;
        r.restart();
        r.full(true);
        let ch = r.c.alerts.config(r.c).channels.remove(0);
        for events in [json!([]), json!(["disk"])] { r.act("set", json!({ "id": ch.id, "events": events })).await; }
        r.minutes(4).await;
        assert_eq!(titles(&seen), [FULL, FULL]);
    }

    #[test]
    fn channels_not_understood_are_kept_and_stop_nobody_else() {
        let dir = tempfile::tempdir().unwrap();
        let c = crate::state::test_ctx(dir.path());
        let ok = json!({ "id": "a", "service": "ntfy", "name": "n", "url": "https://ntfy.sh/x", "token": "", "events": ["disk"] });
        let new = json!({ "id": "b", "service": "pager", "name": "p", "url": "https://p.example/made-up", "events": ["disk"] });
        let file = dir.path().join(FILE);
        std::fs::write(&file, json!({ "mac": ["offline", "moon"], "channels": [new, ok] }).to_string()).unwrap();
        let a = Alerts::default();
        assert_eq!(a.config(&c).wanted(), [Kind::Offline, Kind::Disk].into());
        let l = a.list(&c);
        assert!(l["unread"].as_str().is_some_and(|u| u.contains("1 channel")) && !l.to_string().contains("made-up"), "{l}");
        a.change(&c, |cfg| { cfg.mac.insert(Kind::Cpu); Ok(()) }).unwrap();
        let after = read::<Value>(dir.path(), FILE).unwrap();
        assert!(after["channels"].as_array().unwrap().contains(&new) && after["mac"].as_array().unwrap().contains(&json!("moon")), "{after}");
    }

    #[test]
    fn a_file_that_cannot_be_read_right_now_stays_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let c = crate::state::test_ctx(dir.path());
        let file = dir.path().join(FILE);
        std::fs::create_dir(&file).unwrap(); // a read that fails without the file being bad
        let a = Alerts::default();
        assert!(a.list(&c)["unread"].is_string());
        assert!(a.change(&c, |_| Ok(())).is_err(), "nothing is written over it");
        assert!(file.is_dir());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, r#"{"mac":["disk"]}"#).unwrap();
        assert_eq!(a.config(&c).wanted(), [Kind::Disk].into(), "read again the next minute");
        assert!(a.list(&c)["unread"].is_null());
    }

    #[test]
    fn a_home_folder_is_not_named() {
        let on = |cwd: &str| home_problem(&json!({ "type": "cpu", "value": 300, "subject": { "kind": "server", "name": "node", "cwd": cwd } })).unwrap().title;
        for home in ["/Users/jane.doe", "/Users/jane.doe/", &crate::util::home().to_string_lossy()] { assert_eq!(on(home), "node is using 300% CPU", "{home}"); }
        assert_eq!(on("/Users/jane.doe/shop"), "node in shop is using 300% CPU");
    }

    #[test]
    fn a_channel_hears_each_problem_once_and_its_end() {
        let (min, kinds) = (60_000, BTreeSet::from([Kind::Offline]));
        let (a, b) = ((Kind::Offline, "a".to_string()), (Kind::Offline, "b".to_string()));
        let told = |keys: &[&Key]| -> Told { keys.iter().map(|k| ((*k).clone(), Problem::default())).collect() };
        let mut o = Outbox::default();
        let mut tried = vec![];
        for n in 0..90 {
            let batch = o.take(&told(&[&a]), &kinds, n * min);
            if batch.is_empty() { continue; }
            assert!(o.take(&told(&[&a, &b]), &kinds, n * min).is_empty(), "one at a time");
            tried.push(n);
            o.done(batch, down("Couldn't reach it", true), n * min);
        }
        assert_eq!(tried, [0, 1, 2, 4, 8, 16, 32, 64]);
        assert_eq!(o.error.as_deref(), Some("Couldn't reach it"));

        o.note(&[event(a.clone(), true)], &told(&[]), &kinds);
        assert!(o.take(&told(&[]), &kinds, 90 * min).is_empty(), "it never heard of that one");
        let t = 100 * min;
        let batch = o.take(&told(&[&b]), &kinds, t);
        o.done(batch, down("x", true), t);
        assert_eq!(o.take(&told(&[&b]), &kinds, t + min).len(), 1, "a new outage starts with short waits");

        // it ends while the message is on its way
        for (sent, then) in [(Ok(()), 1), (down("x", true), 0)] {
            let mut o = Outbox::default();
            let batch = o.take(&told(&[&b]), &kinds, t);
            o.note(&[Event { at: t, ..event(b.clone(), true) }], &told(&[]), &kinds);
            o.done(batch, sent, t);
            assert_eq!(o.take(&told(&[]), &kinds, t + min).len(), then, "its end is news only to who heard of it");
        }
    }

    /// Problems, ends, failures, lost and late answers, restarts and unticking in any order, against
    /// a channel that remembers the last thing it was told of each
    #[test]
    fn whatever_happens_the_last_word_is_true() {
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Word { Down, Up }
        for seed in 1..=1000u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut roll = |n: u64| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 20) % n };
            let keys = [(Kind::Offline, "a"), (Kind::Offline, "b"), (Kind::Ports, "3000")].map(|(k, id)| -> Key { (k, id.into()) });
            let mut kinds = BTreeSet::from([Kind::Offline, Kind::Ports]);
            let (mut l, mut now, mut disk, mut air) = (Live::default(), 0i64, Saved::default(), None::<Vec<Event>>);
            let mut word: HashMap<Key, Word> = HashMap::new();
            let mut may_know: BTreeSet<Key> = BTreeSet::new(); // a problem that came or may have come since its last certain all-clear
            let mut certain: BTreeSet<(Key, i64)> = BTreeSet::new(); // told, and Hunt knows it
            let mut excused: BTreeSet<Key> = BTreeSet::new(); // nobody owes it an all-clear
            let mut midair: BTreeSet<Key> = BTreeSet::new(); // unpinned or unticked while its message was on its way
            for step in 0..260 {
                let calm = step >= 200; // the last hour or more: nothing new, and the channel works
                now += 60_000;
                let mut events = vec![];
                if !calm { for k in &keys { match roll(12) {
                    0 | 1 => { l.told.entry(k.clone()).or_insert(Problem { title: "down".into(), body: String::new(), cleared: "up".into(), at: now }); }
                    2 | 3 => if l.told.remove(k).is_some() { events.push(Event { key: k.clone(), cleared: true, title: "up".into(), body: String::new(), at: now }); },
                    4 => if roll(4) == 0 && l.told.remove(k).is_some() { excused.insert(k.clone()); if air.is_some() { midair.insert(k.clone()); } }, // unpinned
                    _ => {}
                } } }
                if calm { kinds.insert(Kind::Ports); }
                else if roll(25) == 0 && !kinds.remove(&Kind::Ports) { kinds.insert(Kind::Ports); }
                let told = l.told.clone();
                let o = l.out.entry("ch".into()).or_default();
                o.note(&events, &told, &kinds);
                if !kinds.contains(&Kind::Ports) { excused.insert(keys[2].clone()); if air.is_some() { midair.insert(keys[2].clone()); } certain.retain(|(k, _)| k.0 != Kind::Ports); }
                let batch = o.take(&told, &kinds, now);
                if !batch.is_empty() { assert!(air.is_none(), "one at a time"); air = Some(batch); }
                disk = l.state();

                let mut receive = |batch: &[Event]| for e in batch {
                    if e.cleared { assert!(may_know.contains(&e.key), "seed {seed}: an all-clear for what was never told"); }
                    else { may_know.insert(e.key.clone()); }
                    excused.remove(&e.key);
                    word.insert(e.key.clone(), if e.cleared { Word::Up } else { Word::Down });
                };
                if !calm && roll(20) == 0 { // Hunt stops, maybe with a message on its way
                    if let Some(batch) = air.take() { if roll(2) == 0 { receive(&batch); excused.extend(batch.into_iter().map(|e| e.key)); } }
                    midair.clear();
                    l = Live::default();
                    let e = l.load(disk.clone());
                    l.told = e.told;
                    continue;
                }
                if !calm && roll(5) == 0 { continue; } // still on its way
                let Some(batch) = air.take() else { continue };
                for e in &batch { assert!(e.cleared || !certain.contains(&(e.key.clone(), e.at)), "seed {seed}: told twice"); }
                let how = if calm { 0 } else { roll(6) };
                let (got, r) = match how {
                    0 | 1 => (true, Ok(())),
                    2 | 3 => (false, down("no", how == 2)),
                    _ => (how == 4, Err(send::Fail { msg: "late".into(), again: true, maybe: true })),
                };
                let dropped = std::mem::take(&mut midair);
                if got { receive(&batch); excused.extend(dropped.clone()); }
                if r.is_ok() { for e in &batch { if e.cleared { may_know.remove(&e.key); } else { may_know.insert(e.key.clone()); } } }
                if r.is_ok() { certain.extend(batch.iter().filter(|e| !e.cleared && !dropped.contains(&e.key)).map(|e| (e.key.clone(), e.at))); }
                if how == 5 { may_know.extend(batch.iter().filter(|e| !e.cleared).map(|e| e.key.clone())); }
                let o = l.out.get_mut("ch").unwrap();
                o.done(batch.clone(), r, now);
                // three all-clears lost in a row: given up
                if how == 5 { excused.extend(batch.into_iter().filter(|e| e.cleared && !o.heard.contains_key(&e.key)).map(|e| e.key)); }
                disk = l.state();
            }
            let o = &l.out["ch"];
            assert!(!o.busy && o.heard.len() <= keys.len() && disk == l.state());
            for k in &keys {
                match l.told.get(k) {
                    // three tries that all got lost count as told
                    Some(p) => assert!(word.get(k) == Some(&Word::Down) || o.heard[k].maybe >= MAYBE, "seed {seed}: {k:?} since {} was never told", p.at),
                    None => assert!(word.get(k) != Some(&Word::Down) || excused.contains(k), "seed {seed}: {k:?} is over and it never heard"),
                }
            }
        }
    }

    #[test]
    fn a_restart_keeps_what_was_told_but_not_pids() {
        let dir = tempfile::tempdir().unwrap();
        let keys = [(Kind::Offline, "a".to_string()), (Kind::Cpu, "cpu:p123".to_string())];
        let mut l = Live { told: keys.iter().map(|k| (k.clone(), Problem::default())).collect(), ..Default::default() };
        l.out.entry("ch".into()).or_default().heard.extend(keys.clone().map(|k| (k, Heard { at: 0, cleared: String::new(), over: None, maybe: 0 })));
        l.save(dir.path());
        let mut l = Live::default();
        let e = l.load(read(dir.path(), TOLD).unwrap());
        assert_eq!(e.told.keys().collect::<Vec<_>>(), [&keys[0]]);
        assert_eq!(l.out["ch"].heard.keys().collect::<Vec<_>>(), [&keys[0]], "and it isn't told there again");
    }

    #[test]
    fn a_machine_that_does_not_answer_has_solved_nothing() {
        let (online, tools) = (HashMap::from([("up".to_string(), true), ("off".to_string(), false)]), HashMap::from([("Codex".to_string(), false)]));
        let on = |k, of: &str| absent(&(k, of.into()), &online, &tools);
        assert_eq!((on(Kind::Machines, "up:disk:/"), on(Kind::Machines, "off:disk:/"), on(Kind::Machines, "gone:disk:/")), (Now::Good, Now::Unknown, Now::Gone));
        assert_eq!((on(Kind::Limits, "Codex:5-hour"), on(Kind::Offline, "gone")), (Now::Unknown, Now::Gone));
    }

    #[test]
    fn this_mac_is_not_told_twice() {
        let all = [(Kind::Ports, "3000"), (Kind::Ports, "aabb/3000/tcp"), (Kind::Disk, ""), (Kind::Offline, "a")].map(|(k, id)| event((k, id.into()), false));
        let left = |p, d| for_mac(&all, p, d).iter().map(|e| e.key.1.clone()).collect::<Vec<_>>();
        assert_eq!(left(false, false).len(), 4);
        assert_eq!(left(true, true), ["aabb/3000/tcp", "a"], "Hunt's own notifications cover this Mac's ports and its disk");
        assert_eq!(for_mac(&[event((Kind::Disk, String::new()), true)], true, true).len(), 1, "nothing else says it's over");
    }

    #[test]
    fn problems_read_plainly() {
        let title = |n: Option<Problem>| n.unwrap().title;
        let home = json!({ "type": "cpu", "value": 312.4, "subject": { "kind": "server", "name": "node", "cwd": "/Users/me/code/shop" } });
        assert_eq!(title(home_problem(&home)), "node in shop is using 312% CPU");
        let agent = json!({ "type": "mem", "value": 3072, "from": 2048, "subject": { "kind": "agent", "name": "my private question", "agent": "Claude Code", "cwd": "/Users/me/code/shop" } });
        let p = home_problem(&agent).unwrap();
        assert_eq!((p.title.as_str(), p.body.as_str()), ("Claude Code in shop keeps taking more memory", "3.0 GB now, up from 2.0 GB in 10 minutes."));
        let on = |i: Value| machine_problem("nas", &i);
        assert_eq!(title(on(json!({ "type": "disk", "value": 96.2, "free": 4e9, "subject": { "mount": "/data" } }))), "nas: /data is 96% full");
        assert_eq!(title(on(json!({ "type": "crash", "subject": { "name": "we\nb" } }))), "nas: we b keeps restarting");
        assert!(on(json!({ "type": "finished", "subject": { "name": "claude" } })).is_none() && on(json!({ "type": "stopped" })).is_none());
        let l = |used: i64| limit("Codex", &json!({ "label": "5-hour", "used": used, "resetsAt": 5_400_000 }), 0);
        assert!(matches!(l(86), Now::Bad(p) if p.title == "Codex: 14% of the 5-hour limit left" && p.body == "Resets in 1 h 30 min"));
        assert_eq!(l(79), Now::Good);
    }

    #[test]
    fn a_disk_near_the_line_holds_still() {
        assert!(matches!(disk(14.0, 15.0, false), Now::Bad(_)) && matches!(disk(14.0, 15.0, true), Now::Bad(_)));
        assert_eq!((disk(16.0, 15.0, false), disk(16.0, 15.0, true), disk(19.0, 15.0, true)), (Now::Good, Now::Unknown, Now::Good));
        assert_eq!(disk(0.0, 15.0, true), Now::Unknown, "it couldn't be read");
    }
}
