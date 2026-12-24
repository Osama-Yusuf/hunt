//! Alerts: tells you when something needs you, with the window closed too, as a macOS notification
//! and through the channels you add. All of it is off until you turn it on, and then it costs one
//! pass a minute over what Hunt reads anyway (engine.rs decides, send.rs sends).
//!
//!   ~/Library/Application Support/Hunt/alerts.json        (0600) channels, with their addresses and tokens
//!   ~/Library/Application Support/Hunt/alerts-told.json   (0600) problems told and not cleared yet
use crate::sources::machines::{mkdir, random_hex, write_private, Answer};
use crate::state::Ctx;
use crate::util::{basename, now_ms, ApiErr, ApiResult, Get};
use engine::{Engine, Event, Key, Kind, Now, Problem};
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

/// No Debug here: the address and the token are secrets
#[derive(Clone, Serialize, Deserialize)]
struct Channel { id: String, service: Service, name: String, url: String, #[serde(default)] token: String, events: BTreeSet<Kind> }

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Config { mac: BTreeSet<Kind>, channels: Vec<Channel> }

impl Config {
    fn wanted(&self) -> BTreeSet<Kind> { self.channels.iter().flat_map(|c| &c.events).chain(&self.mac).copied().collect() }
    fn off(&self) -> bool { self.wanted().is_empty() && !self.channels.iter().any(|c| c.service == Service::Kuma) }
}

/// What waits to go to a channel, and how the last try went
#[derive(Default)]
struct Outbox { queue: Vec<Event>, tries: u32, next: i64, busy: bool, error: Option<String>, sent: Option<i64> }

impl Outbox {
    fn add(&mut self, events: Vec<Event>) { self.queue.extend(events); }

    /// The next message's events, unless one is on its way or it isn't time to try again.
    /// What couldn't be sent within the hour is no news any more.
    fn take(&mut self, now: i64) -> Vec<Event> {
        self.queue.retain(|e| now - e.at < HOUR);
        if self.busy || now < self.next || self.queue.is_empty() { return vec![]; }
        self.busy = true;
        std::mem::take(&mut self.queue)
    }

    fn done(&mut self, mut events: Vec<Event>, r: Result<(), send::Fail>, now: i64) {
        self.busy = false;
        match r {
            Ok(()) => (self.tries, self.next, self.error, self.sent) = (0, 0, None, Some(now)),
            Err(f) => {
                self.error = Some(f.msg);
                if !f.again { (self.tries, self.next) = (0, 0); return; }
                // again in 1, 2, 4, 8 minutes and so on, until an hour has passed
                self.next = now + (30_000 << self.tries.min(6)).max(50_000);
                self.tries += 1;
                events.append(&mut self.queue);
                self.queue = events.split_off(events.len().saturating_sub(50));
            }
        }
    }
}

#[derive(Default)]
struct Live { engine: Option<Engine>, problems: Vec<(Kind, String)>, out: HashMap<String, Outbox> }

impl Live {
    /// Turned off: what was told is forgotten, so turning alerts on later starts fresh
    fn forget(&mut self, dir: &Path) { if self.engine.take().is_some() || !self.problems.is_empty() { self.problems.clear(); let _ = std::fs::remove_file(dir.join(TOLD)); } }
}

fn wanted_by(ch: &Channel, problems: &[(Kind, String)]) -> Vec<String> { problems.iter().filter(|p| ch.events.contains(&p.0)).map(|p| p.1.clone()).collect() }

#[derive(Default)]
pub struct Alerts { cfg: Mutex<Option<Config>>, live: Mutex<Live> }

fn read<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Option<T> { serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok() }

/// The channels. A file that can't be read is set aside, so the next change doesn't write over it
fn stored(dir: &Path) -> Config {
    let f = dir.join(FILE);
    if !f.exists() { return Config::default(); }
    read(dir, FILE).unwrap_or_else(|| {
        eprintln!("Alerts: {FILE} can't be read, starting without it");
        let _ = std::fs::rename(&f, dir.join(format!("{FILE}.bad")));
        Config::default()
    })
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
    ] }
}

impl Alerts {
    fn config(&self, c: &Ctx) -> Config {
        self.cfg.lock().unwrap().get_or_insert_with(|| if c.demo { demo() } else { stored(&c.data) }).clone()
    }

    /// Changes the channels and saves them; nothing changes when saving fails
    fn change(&self, c: &Ctx, f: impl FnOnce(&mut Config) -> ApiResult<()>) -> ApiResult<()> {
        self.config(c);
        let mut cur = self.cfg.lock().unwrap();
        let mut next = cur.clone().unwrap_or_default();
        f(&mut next)?;
        if !c.demo { save(&c.data, FILE, &next).map_err(|e| ApiErr::new(500, format!("Could not save your alerts: {e}")))?; }
        if next.off() { self.live.lock().unwrap().forget(&c.data); }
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
        json!({ "mac": { "id": MAC, "events": cfg.mac }, "channels": channels, "demo": c.demo })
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
        let r = if ch.service == Service::Kuma { let bad = wanted_by(&ch, &self.live.lock().unwrap().problems); send::heartbeat(&c.local_http, &ch.url, &bad).await } else { send::message(&c.local_http, ch.service, &ch.url, &ch.token, &m).await };
        let mut live = self.live.lock().unwrap();
        let o = live.out.entry(ch.id).or_default();
        match r {
            Ok(()) => { (o.error, o.sent, o.next) = (None, Some(m.at), 0); Ok(()) } // it works again: what waits goes next
            Err(f) => { o.error = Some(f.msg.clone()); Err(ApiErr::new(502, f.msg)) }
        }
    }

    /// Once a minute, right after the machines were read. Sending runs on its own and never holds this up.
    pub async fn tick(&'static self, c: &'static Ctx) { self.tick_at(c, now_ms()).await }

    async fn tick_at(&'static self, c: &'static Ctx, now: i64) {
        if c.demo { return; }
        let cfg = self.config(c);
        if cfg.off() { self.live.lock().unwrap().forget(&c.data); return; }
        let want = cfg.wanted();
        let mut engine = { self.live.lock().unwrap().engine.take() }
            .unwrap_or_else(|| Engine::new(read::<Vec<(Key, Problem)>>(&c.data, TOLD).unwrap_or_default().into_iter().collect()));
        let read = Readings::take(c, &want, &engine, now).await;
        let before = engine.told.clone();
        let events = engine.step(now, read.found, |k| if want.contains(&k.0) { (read.absent)(k) } else { Now::Gone });
        if engine.told != before {
            // a pid means nothing after a restart: those aren't kept
            let keep: Vec<_> = engine.told.iter().filter(|(k, _)| k.0 != Kind::Cpu).collect();
            if let Err(e) = save(&c.data, TOLD, &keep) { eprintln!("Alerts: {e}"); }
        }
        let problems: Vec<(Kind, String)> = engine.told.iter().map(|(k, p)| (k.0, p.title.clone())).collect();
        { let mut l = self.live.lock().unwrap(); (l.engine, l.problems) = (Some(engine), problems.clone()); }

        // what Hunt already shows a notification for doesn't get a second one here
        let s = c.settings.get();
        let mine = for_mac(&events, &cfg.mac, s["notifications"] == true, s["diskLowAlert"] == true);
        if !mine.is_empty() { let m = send::compose(mine, now); crate::state::notify(&m.title, &m.body); }
        for ch in self.config(c).channels { self.dispatch(c, ch, &events, &problems, now); }
    }

    fn dispatch(&'static self, c: &'static Ctx, ch: Channel, events: &[Event], problems: &[(Kind, String)], now: i64) {
        let mut live = self.live.lock().unwrap();
        let o = live.out.entry(ch.id.clone()).or_default();
        if ch.service == Service::Kuma {
            if std::mem::replace(&mut o.busy, true) { return; }
            let bad = wanted_by(&ch, problems);
            tokio::spawn(async move { let r = send::heartbeat(&c.local_http, &ch.url, &bad).await; self.finish(&ch.id, vec![], r); });
            return;
        }
        o.add(events.iter().filter(|e| ch.events.contains(&e.kind)).cloned().collect());
        let batch = o.take(now);
        if batch.is_empty() { return; }
        tokio::spawn(async move {
            let m = send::compose(batch, now);
            let r = send::message(&c.local_http, ch.service, &ch.url, &ch.token, &m).await;
            self.finish(&ch.id, m.events, r);
        });
    }

    /// Nothing to note when the channel was removed meanwhile
    fn finish(&self, id: &str, events: Vec<Event>, r: Result<(), send::Fail>) {
        if let Some(o) = self.live.lock().unwrap().out.get_mut(id) { o.done(events, r, now_ms()); }
    }
}

fn for_mac(events: &[Event], mac: &BTreeSet<Kind>, ports_told: bool, disk_told: bool) -> Vec<Event> {
    events.iter().filter(|e| mac.contains(&e.kind)).filter(|e| match e.kind {
        // the port notifications are about this Mac's ports only
        Kind::Ports => !ports_told || e.remote,
        Kind::Disk => !disk_told || e.cleared,
        _ => true,
    }).cloned().collect()
}

type Absent = Box<dyn Fn(&Key) -> Now + Send>;
struct Readings { found: BTreeMap<Key, Now>, absent: Absent }

impl Readings {
    async fn take(c: &Ctx, want: &BTreeSet<Kind>, engine: &Engine, now: i64) -> Readings {
        let mut found = BTreeMap::new();
        let mut online = HashMap::new(); // machine -> whether it answered
        if [Kind::Offline, Kind::Ports, Kind::Machines].iter().any(|k| want.contains(k)) {
            let mut state = vec![];
            for (m, r) in c.sources.machines.readings(now) {
                let (id, name) = (m.str_of("id").to_string(), plain(m.str_of("name"), 40));
                let pins = m["portPins"].as_array().into_iter().flatten().filter_map(|p| p.as_str());
                let open = r.as_ref().and_then(|r| r.ports.as_ref());
                if want.contains(&Kind::Ports) { for p in pins { found.insert((Kind::Ports, format!("{id}/{p}")), open.map_or(Now::Unknown, |o| port(&format!("{} on {name}", p.trim_end_matches("/tcp")), o.contains(p)))); } }
                if want.contains(&Kind::Machines) { for i in r.iter().flat_map(|r| &r.items) { if let Some(p) = machine_problem(&name, i) { found.insert((Kind::Machines, i.str_of("id").into()), Now::Bad(p)); } } }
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
        }
        if want.contains(&Kind::Disk) {
            let free = crate::sources::storage::free_bytes().unwrap_or(0) as f64 / 1e9;
            let line = c.settings.get()["diskLowGB"].as_f64().unwrap_or(15.0);
            found.insert((Kind::Disk, String::new()), disk(free, line, engine.told.contains_key(&(Kind::Disk, String::new()))));
        }
        let mut tools = HashMap::new(); // plan -> whether its limits could be read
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
        let absent = move |k: &Key| match k.0 {
            Kind::Offline | Kind::Ports => Now::Gone,
            Kind::Machines => match online.get(k.1.split(':').next().unwrap_or("")) { Some(true) => Now::Good, Some(false) => Now::Unknown, None => Now::Gone },
            Kind::Cpu | Kind::Disk => Now::Good,
            Kind::Limits => if tools.get(k.1.split(':').next().unwrap_or("")) == Some(&true) { Now::Gone } else { Now::Unknown },
        };
        Readings { found, absent: Box::new(absent) }
    }
}

/// Something still answers on this port of this Mac
async fn answers(port: u16) -> bool {
    tokio::time::timeout(Duration::from_secs(1), tokio::net::TcpStream::connect(("localhost", port))).await.is_ok_and(|r| r.is_ok())
}

fn problem(title: String, body: impl Into<String>, cleared: String) -> Problem { Problem { title, body: body.into(), cleared } }

fn port(what: &str, open: bool) -> Now {
    if open { return Now::Good; }
    Now::Bad(problem(format!("Port {what} is down"), "You pinned it, and nothing listens on it any more.", format!("Port {what} is back up")))
}

fn machine(name: &str, a: &Answer) -> Now {
    let back = format!("{name} is back online");
    match a {
        Answer::Online => Now::Good,
        Answer::Offline => Now::Bad(problem(format!("{name} is offline"), "It stopped answering.", back)),
        Answer::KeyChanged => Now::Bad(problem(format!("{name}'s key changed"), "It may have been reinstalled, or someone is impersonating it. Hunt stopped talking to it.", back)),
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
    let (name, dir) = (plain(name, NAME), plain(basename(s.str_of("cwd")), 40));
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

    fn event(kind: Kind, remote: bool, cleared: bool) -> Event { Event { kind, remote, cleared, title: "t".into(), body: String::new(), at: 0 } }
    fn down(msg: &str, again: bool) -> Result<(), send::Fail> { Err(send::Fail { msg: msg.into(), again }) }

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
        assert!(stored(dir.path()).off());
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

    #[test]
    fn a_failed_message_waits_its_turn_and_is_dropped_in_the_end() {
        let min = 60_000;
        let mut o = Outbox::default();
        o.add(vec![event(Kind::Offline, false, false)]);
        let mut tried = vec![];
        for n in 0..90 {
            let batch = o.take(n * min);
            if batch.is_empty() { continue; }
            assert!(o.take(n * min).is_empty(), "one at a time");
            tried.push(n);
            o.done(batch, down("Couldn't reach it", true), n * min);
        }
        assert_eq!(tried, [0, 1, 2, 4, 8, 16, 32], "bounded, and no news after an hour");
        assert_eq!(o.error.as_deref(), Some("Couldn't reach it"));

        o.add(vec![event(Kind::Offline, false, true)]);
        o.next = 0;
        let batch = o.take(1);
        o.add(vec![event(Kind::Ports, false, false)]); // came while the first was on its way
        o.done(batch, down("x", true), 1);
        assert_eq!(o.queue.iter().map(|e| e.kind).collect::<Vec<_>>(), [Kind::Offline, Kind::Ports], "in the order they happened");
        o.next = 0;
        let batch = o.take(2);
        o.done(batch, down("The webhook may have been deleted", false), 2);
        assert!(o.queue.is_empty(), "trying again wouldn't help");
    }

    #[test]
    fn this_mac_is_not_told_twice() {
        let all = [event(Kind::Ports, false, false), event(Kind::Ports, true, false), event(Kind::Disk, false, false), event(Kind::Offline, false, false)];
        let mac: BTreeSet<Kind> = [Kind::Ports, Kind::Disk].into();
        let kinds = |p, d| for_mac(&all, &mac, p, d).iter().map(|e| (e.kind, e.remote)).collect::<Vec<_>>();
        assert_eq!(kinds(false, false), [(Kind::Ports, false), (Kind::Ports, true), (Kind::Disk, false)]);
        assert_eq!(kinds(true, true), [(Kind::Ports, true)], "Hunt's own notifications cover this Mac's ports and its disk");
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
