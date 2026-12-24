use super::*;
use crate::usage::{self, Usage};

pub(super) fn paired(list: &[Value]) -> Arc<[Value]> {
    list.iter().filter(|m| has(m, "agentFp") && m["confirmed"] != false)
        .map(|m| json!({"id":m["id"],"host":m["host"],"port":m["port"],"agentFp":m["agentFp"],"portPins":m["portPins"]})).collect()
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

async fn fallback(at: Option<i64>, now: i64, on: bool, clients: usize, fetch: impl std::future::Future<Output = Option<Value>>) -> Option<Value> {
    if on && clients == 0 && stale(at, now) { fetch.await } else { None }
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
        let days = st["usageDays"].as_u64().unwrap_or(1).clamp(1, 7);
        let now = now_ms();
        futures_util::future::join_all(machines.iter().map(|m| async move {
            let id = m.str_of("id");
            let at = self.live.lock().unwrap().get(id).and_then(|s| s.at);
            let fetched = fallback(at, now, on, c.hub.clients(), async {
                let master = self.master(c).await.ok()?;
                let client = {
                    let paired = self.paired.lock().unwrap();
                    if !still_paired(paired.as_deref()?, m) { return None; }
                    self.client(&master, m).ok()?
                };
                Self::snapshot(&client, m).await.ok()
            }).await;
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
                let sample = entry(st, fetched.as_ref(), now, days, on);
                drop(live);
                store(&path, sample, now, days)
            }).await;
            if let Ok(Err(e)) = result { eprintln!("machine usage: {e}"); }
        })).await;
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
