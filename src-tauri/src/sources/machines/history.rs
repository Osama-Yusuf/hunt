use super::*;
use crate::usage::{self, Usage};

pub(super) fn paired(list: &[Value]) -> Arc<[Value]> {
    list.iter().filter(|m| has(m, "agentFp") && m["confirmed"] != false)
        .map(|m| json!({"id":m["id"],"name":m["name"],"host":m["host"],"port":m["port"],"agentFp":m["agentFp"],"portPins":m["portPins"]})).collect()
}

fn still_paired(list: &[Value], machine: &Value) -> bool {
    list.iter().any(|m| ["id", "host", "port", "agentFp"].iter().all(|k| m[*k] == machine[*k]))
}

fn file(dir: &Path, id: &str) -> PathBuf { dir.join(format!("usage-{id}.jsonl")) }

pub(super) fn remove(dir: &Path, id: &str) -> std::io::Result<()> {
    match std::fs::remove_file(file(dir, id)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

// Agent snapshots already carry rates. Weight each sample by time between readings.
fn minute(s: &Value, prev: i64, at: i64) -> Option<Value> {
    let secs = (at - prev) as f64 / 1000.0;
    if !(20.0..=120.0).contains(&secs) { return None; }
    let mut groups = HashMap::<String, [f64; 6]>::new();
    for p in s["processes"].as_array().into_iter().flatten() {
        let g = groups.entry(format!("p:{}", p.str_of("name"))).or_default();
        g[0] += p.f64_of("cpu");
        g[1] += p.f64_of("mem") / 1048576.0;
    }
    for c in s["containers"].as_array().into_iter().flatten() {
        let g = groups.entry(format!("c:{}", c.str_of("name"))).or_default();
        g[4] += c.f64_of("rx");
        g[5] += c.f64_of("tx");
    }
    let mut keep = HashSet::new();
    for i in [0, 1, 4] {
        let mut ranked: Vec<_> = groups.iter().map(|(k,v)| (k, v[i] + if i == 4 { v[5] } else { 0.0 })).filter(|x| x.1 > 0.0).collect();
        ranked.sort_by(|a,b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        keep.extend(ranked.into_iter().take(usage::KEEP).map(|x| x.0));
    }
    let entries: Vec<_> = keep.into_iter().map(|k| { let v = groups[k]; json!([k,v[0],v[1],0,0,v[4],v[5]]) }).collect();
    let net = |k| s["net"].as_array().into_iter().flatten().filter(|i| i["virtual"] != true).map(|i| i.f64_of(k)).sum::<f64>();
    Some(json!({"t":at,"s":secs,"ns":secs,"cpu":s["cpu"].f64_of("usage") * s["host"].f64_of("cores"),
        "mem":s["mem"].f64_of("used") / 1048576.0,"diskR":s["diskIO"]["read"],"diskW":s["diskIO"]["write"],"rx":net("rx"),"tx":net("tx"),"g":entries}))
}

fn stale(at: Option<i64>, now: i64) -> bool { at.is_none_or(|at| now - at > 60_000) }

async fn fallback<T>(at: Option<i64>, now: i64, on: bool, clients: usize, fetch: impl std::future::Future<Output = Option<T>>) -> Option<T> {
    if on && clients == 0 && stale(at, now) { fetch.await } else { None }
}

pub(crate) enum Answer { Online, Offline, KeyChanged }

/// What alerts need to know of a machine, once a minute
pub(crate) struct Reading {
    pub at: i64,
    pub answer: Answer,
    /// what the Machines tab would show for it
    pub items: Vec<Value>,
    /// disks just under the line for an item, named like one
    pub nearly: Vec<String>,
    /// "3000/tcp" for each open port; None when it doesn't share them or couldn't read them all
    pub ports: Option<HashSet<String>>,
}

/// `got` is this minute's own request; None means a page already read the machine a moment ago
fn reading(m: &Value, st: &mut Live, got: Option<&Result<Value, String>>, now: i64) -> Reading {
    let changed = |e: &str| e.to_lowercase().contains("key changed");
    let none = |answer| Reading { at: now, answer, items: vec![], nearly: vec![], ports: None };
    match got {
        Some(Err(e)) => { st.client = None; return none(if changed(e) { Answer::KeyChanged } else { Answer::Offline }); }
        None if st.error.as_deref().is_some_and(changed) => return none(Answer::KeyChanged),
        _ => {}
    }
    // the rules read st.snap, which stays the page's: when it was last there decides what it shows
    let page = got.and_then(|g| g.as_ref().ok()).map(|s| st.snap.replace(s.clone()));
    let items = attention(m, st, "online", now);
    let list = |k: &str| st.snap.as_ref().and_then(|s| s[k].as_array()).cloned().unwrap_or_default();
    let nearly = list("disks").iter().filter(|d| (DISK_AT - 5.0..DISK_AT).contains(&disk_pct(d))).map(|d| format!("{}:disk:{}", m.str_of("id"), d.str_of("mount"))).collect();
    let (open, shared) = (list("ports"), st.snap.as_ref().is_some_and(|s| s["scope"]["ports"] == true));
    let unread = open.len() >= 256 || open.is_empty() && !list("errors").is_empty();
    let ports = (shared && !unread).then(|| open.iter().map(|p| format!("{}/{}", p["port"], p.str_of("proto"))).collect());
    if let Some(page) = page { st.snap = page; }
    Reading { at: now, answer: Answer::Online, items, nearly, ports }
}

// Release the snapshot lock before the file work.
fn entry(st: &mut Live, fetched: Option<&Value>, now: i64, days: u64, on: bool) -> (Option<Value>, bool) {
    // the charts and the "for 5 minutes" alerts keep going while no page looks
    if let Some(s) = fetched { record(st, s, now); watch_procs(st, s, now); }
    let sample = st.at.filter(|at| !stale(Some(*at), now)).zip(st.snap.as_ref()).or_else(|| fetched.map(|s| (now, s)));
    let line = if let Some((at, snap)) = sample.filter(|_| on) {
        let prev = st.minute_at.replace(at);
        prev.and_then(|prev| minute(snap, prev, at))
    } else { st.minute_at = None; None };
    let prune = now - st.pruned.0 >= 3_600_000 || days != st.pruned.1;
    if prune { st.pruned = (now, days); }
    (line, prune)
}

fn store(path: &Path, (line, prune): (Option<Value>, bool), now: i64, days: u64) -> std::io::Result<()> {
    if let Some(line) = line { usage::append(path, &line)?; }
    if prune && path.exists() { usage::prune_file(path, now - days as i64 * 86_400_000, None)?; }
    Ok(())
}

impl Machines {
    pub(crate) fn reset_minutes(&self) {
        for st in self.live.lock().unwrap().values_mut() { st.minute_at = None; st.pruned = (0, 0); }
    }

    pub async fn record_minutes(&'static self, c: &'static Ctx) {
        if c.demo { return; }
        let generation = *c.usage.generation.lock().unwrap();
        let machines = {
            let mut cache = self.paired.lock().unwrap();
            let machines = cache.get_or_insert_with(|| paired(&load(&c.data)));
            if machines.is_empty() { return; }
            machines.clone()
        };
        let st = c.settings.get();
        let on = st["usageHistory"] != false;
        #[cfg(target_os = "macos")]
        let watch = c.alerts.watches_machines(c);
        #[cfg(not(target_os = "macos"))]
        let watch = false; // no alerts there yet
        let days = st["usageDays"].as_u64().unwrap_or(1).clamp(1, 7);
        let now = now_ms();
        futures_util::future::join_all(machines.iter().map(|m| async move {
            let id = m.str_of("id");
            let at = self.live.lock().unwrap().get(id).and_then(|s| s.at);
            let fetched = fallback(at, now, on || watch, if watch { 0 } else { c.hub.clients() }, async {
                let master = self.master(c).await.ok()?;
                let client = {
                    let paired = self.paired.lock().unwrap();
                    if !still_paired(paired.as_deref()?, m) { return None; }
                    self.client(&master, m).ok()?
                };
                Some(Self::snapshot(&client, m).await)
            }).await;
            let read = fetched.is_some() || !stale(at, now);
            let machine = m.clone();
            let id = id.to_owned();
            let result = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                let current = c.usage.generation.lock().unwrap();
                if *current != generation { return Ok(()); }
                // Removal updates this list before unlinking the file.
                let paired = self.paired.lock().unwrap();
                if !still_paired(paired.as_deref().unwrap_or_default(), &machine) { return Ok(()); }
                let path = file(&c.data, &id);
                let mut live = self.live.lock().unwrap();
                let st = live.entry(id).or_default();
                let sample = entry(st, fetched.as_ref().and_then(|f| f.as_ref().ok()), now, days, on);
                st.reading = (watch && read).then(|| reading(&machine, st, fetched.as_ref(), now));
                drop(live);
                store(&path, sample, now, days)
            }).await;
            if let Ok(Err(e)) = result { eprintln!("machine usage: {e}"); }
        })).await;
    }

    /// Every paired machine with what this minute found, for alerts
    pub(crate) fn readings(&self, now: i64) -> Vec<(Value, Option<Reading>)> {
        let paired = self.paired.lock().unwrap().clone();
        let mut live = self.live.lock().unwrap();
        paired.iter().flat_map(|p| p.iter()).map(|m| {
            let r = live.get_mut(m.str_of("id")).and_then(|s| s.reading.take()).filter(|r| now - r.at < 60_000);
            (m.clone(), r)
        }).collect()
    }

    pub(super) async fn usage(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let id = p.str_of("id");
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(bad("Invalid machine")); }
        let by = p.str_of("by").to_owned();
        let st = c.settings.get();
        let days = st["usageDays"].as_i64().unwrap_or(1).clamp(1, 7);
        let mins = p["mins"].as_i64().unwrap_or(60).clamp(1, days * 1440);
        let path = file(&c.data, id);
        let id = id.to_string();
        let demo = c.demo;
        let mut q = tokio::task::spawn_blocking(move || {
            if !demo { return Usage::query_file(&path, &Map::new(), &by, mins); }
            let fixture = crate::demo::get("machines");
            let m = fixture["machines"].as_array().into_iter().flatten().find(|m| m["id"] == id);
            let now = now_ms();
            let sample = m.and_then(|m| minute(&m["snap"], now - 60_000, now));
            let buckets = mins.min(30);
            let lines = (0..buckets).filter_map(|i| {
                let mut line = sample.clone()?;
                let scale = 0.8 + 0.2 * (i as f64 * 1.3 + mins as f64).sin();
                for f in ["cpu","mem","diskR","diskW","rx","tx"] {
                    if let Some(v) = line[f].as_f64() { line[f] = json!(v * scale); }
                }
                for row in line["g"].as_array_mut()?.iter_mut() {
                    for v in row.as_array_mut()?.iter_mut().skip(1) { *v = json!(v.as_f64()? * scale); }
                }
                line["t"] = json!(now - i * mins * 60_000 / buckets);
                line["s"] = json!(mins as f64 * 60.0 / buckets as f64);
                line["ns"] = line["s"].clone();
                Some(line)
            });
            Usage::rank(lines, &Map::new(), &by, mins, now)
        }).await.map_err(|e| ApiErr::new(500,e.to_string()))?;
        q["days"] = json!(days); q["on"] = json!(st["usageHistory"] != false);
        Ok(q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_uses_fresh_paired_snapshots_and_prunes_when_disabled() {
        let dir = std::env::temp_dir().join(format!("machine-usage-{}", random_hex(8)));
        std::fs::create_dir(&dir).unwrap();
        let id = "aabbccddeeff";
        let path = file(&dir, id);
        let now = now_ms();
        let old = now - 2 * 86_400_000;
        let sample = |cpu| json!({"cpu":{"usage":40},"host":{"cores":4},"mem":{"used":10485760},
            "processes":[{"name":"worker","cpu":cpu,"mem":1048576},{"name":"worker","cpu":10,"mem":2097152},{"name":"db","cpu":50}],
            "diskIO":{"read":200,"write":30},"net":[{"rx":600,"tx":80},{"rx":600,"tx":80,"virtual":true}],"containers":[{"name":"web","rx":100,"tx":20}]});
        let mut st = Live::default();
        for (at, cpu) in [(old - 60_000, 30), (old, 30), (now - 660_000, 180), (now - 600_000, 180), (now - 60_000, 20), (now, 20)] {
            st.at = Some(at); st.snap = Some(sample(cpu));
            store(&path, entry(&mut st, None, at, 7, true), at, 7).unwrap();
        }
        let machines = Machines::default();
        machines.live.lock().unwrap().insert(id.into(), st);
        machines.reset_minutes();
        let mut st = machines.live.lock().unwrap().remove(id).unwrap();
        assert!(st.minute_at.is_none());
        let query = |by, mins| Usage::query_file(&path, &Map::new(), by, mins);
        let q = query("cpu",5);
        assert_eq!(q["groups"][0]["name"], "db");
        assert_eq!(query("cpu",60)["groups"][0]["name"], "worker");
        assert_eq!(q["groups"][1]["cpu"], 30.0);
        assert_eq!(q["groups"][1]["mem"], 3.0);
        assert_eq!(q["total"], json!({"cpu":160.0,"diskR":200.0,"diskW":30.0,"rx":600.0,"tx":80.0,"mem":10.0}));
        assert_eq!(query("net",5)["groups"][0]["name"], "web");
        assert!(query("cpu",10080)["covered"].as_f64().unwrap() > q["covered"].as_f64().unwrap());
        store(&path, entry(&mut st, None, now, 1, false), now, 1).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&old.to_string()));
        remove(&dir,id).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn a_background_reading_feeds_the_charts_and_alerts() {
        let (mut st, snap) = (Live::default(), json!({"cpu":{"usage":40},"processes":[{"pid":7,"name":"db","cpu":50}]}));
        for n in 1..=3 {
            entry(&mut st, Some(&snap), n * 60_000, 1, true);
            assert_eq!((st.hist.len(), st.procs.values().map(|l| l.len()).sum::<usize>()), (n as usize, n as usize));
        }
        entry(&mut st, None, 240_000, 1, true);
        assert_eq!(st.hist.len(), 3, "nothing answered");
    }

    #[test]
    fn a_reading_for_alerts_leaves_the_page_its_own() {
        let m = json!({"id":"aabbccddeeff"});
        let snap = |disk: u64| json!({"scope":{"ports":true},"ports":[{"port":5432,"proto":"tcp"}],"disks":[{"mount":"/","total":100,"used":disk}]});
        let mut st = Live { snap: Some(snap(10)), at: Some(1), ..Default::default() };
        let r = reading(&m, &mut st, Some(&Ok(snap(97))), 90_000);
        assert!(matches!(r.answer, Answer::Online) && r.ports.unwrap().contains("5432/tcp"));
        assert_eq!(r.items[0]["id"], "aabbccddeeff:disk:/");
        assert_eq!((st.at, st.snap.as_ref().unwrap()["disks"][0]["used"].as_i64()), (Some(1), Some(10)), "the page still says when it last looked");
        assert!(matches!(reading(&m, &mut st, Some(&Err("No answer".into())), 0).answer, Answer::Offline));
        assert!(matches!(reading(&m, &mut st, Some(&Err(pin::KEY_CHANGED.into())), 0).answer, Answer::KeyChanged));
        let hidden = json!({"scope":{"ports":true},"errors":["ports: denied"]});
        assert!(reading(&m, &mut st, Some(&Ok(hidden)), 0).ports.is_none(), "couldn't be read isn't closed");
    }

    #[cfg(target_os = "macos")]
    /// Alerts over made-up minutes of one machine; after each, what they have told and not cleared
    async fn told(events: &[&str], minutes: Vec<Result<Value, String>>) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let c: &'static Ctx = Box::leak(Box::new(crate::state::test_ctx(dir.path())));
        let m = json!({"id":"aabbccddeeff","name":"nas"});
        *c.sources.machines.paired.lock().unwrap() = Some(vec![m.clone()].into());
        c.alerts.action(c, "set", &json!({"id":"mac","events":events})).await.unwrap();
        let mut out = vec![];
        for (n, got) in minutes.iter().enumerate() {
            let now = n as i64 * 60_000;
            { let mut live = c.sources.machines.live.lock().unwrap(); let st = live.entry("aabbccddeeff".into()).or_default(); st.reading = Some(reading(&m, st, Some(got), now)); }
            c.alerts.tick_at(c, now).await;
            out.push(std::fs::read_to_string(dir.path().join("alerts-told.json")).unwrap_or_default());
        }
        out
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_changed_key_is_told_whatever_came_before() {
        let (up, off, key) = (|| Ok(json!({})), || Err("No answer".to_string()), || Err(pin::KEY_CHANGED.to_string()));
        let t = told(&["offline"], vec![up(), up(), off(), off(), off(), key(), key(), key()]).await;
        assert!(t[4].contains("nas is offline") && !t[4].contains("key changed"));
        assert!(t[7].contains("nas's key changed"), "after it went offline: {}", t[7]);
        let t = told(&["offline"], vec![key(), key(), key()]).await;
        assert!(t[2].contains("nas's key changed"), "while Hunt was closed: {}", t[2]);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_machine_disk_near_the_line_holds_still() {
        let disk = |used: u64| Ok(json!({"disks":[{"mount":"/data","total":1000,"used":used}]}));
        let mut minutes: Vec<_> = [500, 860, 860].map(disk).into();
        minutes.extend((0..20).map(|n| disk(if n % 10 < 8 { 845 } else { 851 })));
        minutes.extend((0..6).map(|_| disk(790)));
        let t = told(&["machines"], minutes).await;
        assert!(t[2..23].iter().all(|t| t.contains("/data is 86% full")), "told once and still told");
        assert!(!t[28].contains("/data"), "over once there's clearly room");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn alerts_have_every_machine_asked_once_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let c: &'static Ctx = Box::leak(Box::new(crate::state::test_ctx(dir.path())));
        std::fs::write(dir.path().join("machines.json"), json!([{"id":"aabbccddeeff","name":"nas","host":"127.0.0.1","port":1,"agentFp":"00"}]).to_string()).unwrap();
        c.settings.patch(&json!({"usageHistory":false}));
        c.hub.connect(); // a page is open, and the Machines tab may be turned off
        c.sources.machines.record_minutes(c).await;
        assert!(c.sources.machines.readings(now_ms())[0].1.is_none(), "alerts are off: it isn't asked");
        c.alerts.action(c, "set", &json!({"id":"mac","events":["offline"]})).await.unwrap();
        c.sources.machines.record_minutes(c).await;
        let r = c.sources.machines.readings(now_ms());
        assert_eq!(r[0].0["name"], "nas");
        assert!(matches!(r[0].1.as_ref().unwrap().answer, Answer::Offline));
        assert!(c.sources.machines.live.lock().unwrap()["aabbccddeeff"].at.is_none());
    }

    #[tokio::test]
    async fn fallback_only_for_a_stale_snapshot_of_a_confirmed_machine() {
        let mut calls = 0;
        for (at, on, clients, expected) in [(None, false, 0, 0), (None, true, 1, 0), (Some(30_000), true, 0, 0), (Some(29_999), true, 0, 1), (None, true, 0, 2)] {
            fallback(at, 90_000, on, clients, async { calls += 1; Some(json!({})) }).await;
            assert_eq!(calls, expected);
        }
        let confirmed = json!({"agentFp":"fp","confirmed":true});
        let list = paired(&[json!({"token":"pending"}),json!({"agentFp":"other","confirmed":false}),confirmed]);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["agentFp"], "fp");
    }

    #[tokio::test]
    async fn demo_periods_use_the_fixture_without_recording_or_polling() {
        let dir = std::env::temp_dir().join(format!("machine-demo-{}", random_hex(8)));
        let c = crate::state::init(dir.clone(), dir.clone(), dir.join("settings.json"), true);
        c.sources.machines.record_minutes(c).await;
        assert!(c.sources.machines.paired.lock().unwrap().is_none());
        let id = crate::demo::get("machines")["machines"][0]["id"].clone();
        for by in ["cpu","mem","net","disk"] {
            let q = c.sources.action(c,"machines","usage",&json!({"id":id,"by":by,"mins":60})).await.unwrap();
            assert_eq!(q["covered"], 3600.0);
            if by == "disk" { assert_eq!(q["diskAvailable"],true); }
            else { assert!(q["groups"][0]["spark"].as_array().unwrap().len() > 1); }
        }
        assert!(futures_util::FutureExt::now_or_never(c.sources.pokes[crate::sources::idx("machines").unwrap()].notified()).is_none());
        let path = file(&dir, id.as_str().unwrap());
        assert!(!path.exists());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"fixture").unwrap();
        let local = dir.join("usage.jsonl");
        std::fs::write(&local, b"local").unwrap();
        for action in ["usageClear", "usageReveal"] {
            assert_eq!(c.sources.action(c, "home", action, &json!({})).await.unwrap(), json!({"ok": true}));
            assert_eq!(std::fs::read(&local).unwrap(), b"local");
            assert_eq!(std::fs::read(&path).unwrap(), b"fixture");
        }
        std::fs::remove_file(local).unwrap();
        c.sources.machines.forget(c, vec![json!({"id":id})], id.as_str().unwrap()).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir(&dir).unwrap();
    }
}
