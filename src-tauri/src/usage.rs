//! Usage history: what each app used, minute by minute, so Home's panels can rank by the last hour
//! or day instead of the last 2 seconds, where bursty apps jump around. One ps reading a minute
//! (the process table is read anyway). Kept on this Mac only, in usage.jsonl next to the settings,
//! for `usageDays` (1 or 7), and off with `usageHistory`. CPU and disk are exact averages over each
//! minute, from cumulative counters; memory is the reading at the minute; network counts only the
//! seconds the Network panel was open, as nettop costs too much to run always. The Mac's own
//! network total, from the interface, is always recorded.
use crate::state::Ctx;
#[cfg(not(target_os = "macos"))]
use crate::other::libc;
use crate::sys::{self, CpuTicks};
use crate::table::Table;
use crate::top::{self, Ps, Row};
#[cfg(target_os = "linux")]
use crate::{procs::basename, util::{now_ms, round1, Get}};
#[cfg(not(target_os = "linux"))]
use crate::util::{basename, now_ms, round1, Get};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Mutex;
#[cfg(windows)]
use crate::sys::Instant;
#[cfg(not(windows))]
use std::time::Instant;

const FILE: &str = "usage.jsonl";
const KEYS: &str = "usage-keys.json";
pub(crate) const KEEP: usize = 25; // groups kept a minute, per measure
const SPARK: usize = 30;

// Clear increments the generation under the write lock so in-flight samples cannot refill history.
#[derive(Default)]
pub struct Usage { prev: Mutex<Option<Snap>>, keys: Mutex<Option<Map<String, Value>>>, pruned: Mutex<(i64, u64)>, pub(crate) generation: Mutex<u64> }

struct Snap { at: i64, up: Instant, ps: Ps, ticks: Option<CpuTicks>, disk: HashMap<i32, (Option<i64>, (u64, u64))>, iface: Option<(String, (u64, u64))> }

/// Who a group is, the same across restarts: servers and agents by their folder, not their pid
pub(crate) fn hkey(g: &Value) -> String {
    match g.str_of("kind") {
        "server" => format!("srv:{}", Some(g.str_of("cwd")).filter(|c| !c.is_empty()).unwrap_or(g.str_of("name"))),
        "agent" => format!("agent:{}:{}", g.str_of("agent"), Some(g.str_of("cwd")).filter(|c| !c.is_empty()).unwrap_or(g.str_of("key"))),
        "app" => format!("a:{}{}", g.str_of("bundleId"), g.str_of("path")),
        _ => g.str_of("key").to_string(),
    }
}

/// One minute between two readings: a line for the file, and who each group is
fn minute(p: &Snap, cur: &Snap, t: &Table, me: u32, net: &HashMap<i32, (String, (u64, u64))>, net_secs: f64, ports: &[Value], agents: &[Value], apps: &[Value]) -> Option<(Value, Vec<(String, Value)>)> {
    if !(20_000..=300_000).contains(&(cur.at - p.at)) { return None; } // asleep, or stalled: not a minute
    // awake time (Instant stops while the Mac sleeps), as the CPU ticks behind the total count it
    let secs = cur.up.duration_since(p.up).as_millis() as f64 / 1000.0;
    if secs < 20.0 { return None; }
    // a process new since the last reading (or a reused pid) used all its CPU time in this minute
    let cpu: HashMap<i32, f64> = cur.ps.iter().map(|(pid, c)| {
        // the same one under another name (postgres retitles itself all the time) isn't new: its start says so
        let same = |q: &str| q == c.3 || t.get(pid).and_then(|x| x.started_at).is_some_and(|s| s < p.at - 1000);
        let used = match p.ps.get(pid) { Some(q) if c.1 >= q.1 && same(&q.3) => c.1 - q.1, _ => c.1 };
        (*pid, round1(used / secs * 100.0))
    }).collect();
    let mut rows: Vec<Row> = top::mine(t, me, &cpu).into_iter().filter(|r| cur.ps.contains_key(&r.pid)).collect();
    let known: HashSet<i32> = rows.iter().map(|r| r.pid).collect();
    let theirs = top::others(&cur.ps, &cpu, me, &rows);
    rows.extend(theirs);
    // ours the table hasn't seen yet (it reads every few seconds)
    rows.extend(cur.ps.iter().filter(|(pid, c)| c.0 == me && !known.contains(pid)).map(|(&pid, c)| Row {
        pid, mine: true, name: basename(&c.3).to_string(), path: c.3.clone(), mem: c.2, cpu: cpu[&pid], ..Default::default()
    }));
    for r in rows.iter_mut() {
        (r.dr, r.dw) = (0.0, 0.0);
        if let Some(&(started, (rd, wr))) = cur.disk.get(&r.pid) {
            let base = match p.disk.get(&r.pid) {
                Some(&(s, d)) if s == started && rd >= d.0 && wr >= d.1 => d,
                _ if started.is_some_and(|s| s >= p.at) => (0, 0), // started this minute
                _ => (rd, wr), // no reading to measure from
            };
            (r.dr, r.dw) = (((rd - base.0) as f64 / secs).round(), ((wr - base.1) as f64 / secs).round());
        }
        if net_secs > 0.0 { if let Some((_, (rx, tx))) = net.get(&r.pid) { (r.rx, r.tx) = ((*rx as f64 / net_secs).round(), (*tx as f64 / net_secs).round()); } }
    }
    // traffic of processes that ended during the minute: by what the last reading knew of them, else nettop's name
    if net_secs > 0.0 {
        rows.extend(net.iter().filter(|(pid, _)| !cur.ps.contains_key(pid)).map(|(&pid, (name, (rx, tx)))| {
            let (mine, name, path) = match p.ps.get(&pid) { Some(q) => (q.0 == me, basename(&q.3).to_string(), q.3.clone()), None => (false, name.clone(), String::new()) };
            Row { pid, mine, name, path, rx: (*rx as f64 / net_secs).round(), tx: (*tx as f64 / net_secs).round(), ..Default::default() }
        }));
    }
    let total = p.ticks.zip(cur.ticks).and_then(|(a, b)| sys::cpu_percent(a, b)).map(|x| x * sys::cores() as f64);
    rows.extend(total.and_then(|x| top::kernel(x, &rows)));

    let groups = top::group(&rows, ports, agents, apps, "any");
    let measure = |g: &Value, m: usize| match m { 0 => g.f64_of("cpu"), 1 => g.f64_of("mem"), 2 => g.f64_of("diskR") + g.f64_of("diskW"), _ => g.f64_of("rx") + g.f64_of("tx") };
    let mut keep: HashSet<usize> = HashSet::new();
    for m in 0..4 {
        let mut idx: Vec<usize> = (0..groups.len()).filter(|&i| measure(&groups[i], m) > 0.0).collect();
        idx.sort_by(|&a, &b| measure(&groups[b], m).total_cmp(&measure(&groups[a], m)));
        keep.extend(idx.into_iter().take(KEEP));
    }
    let mut entries = vec![];
    let mut who = vec![];
    for (_, g) in groups.into_iter().enumerate().filter(|(i, _)| keep.contains(i)) {
        let k = hkey(&g);
        entries.push(json!([k, g["cpu"], g["mem"], g["diskR"], g["diskW"], g["rx"], g["tx"]]));
        let mut meta = g;
        if let Some(m) = meta.as_object_mut() { for f in ["key", "pid", "cpu", "mem", "diskR", "diskW", "rx", "tx", "count", "pids", "starts", "procs"] { m.remove(f); } }
        who.push((k, meta));
    }
    let iface = p.iface.as_ref().zip(cur.iface.as_ref()).filter(|(a, b)| a.0 == b.0).map(|(a, b)| (a.1, b.1)) // each interface has its own counter
        .filter(|(a, b)| b.0 >= a.0 && b.1 >= a.1).map(|(a, b)| (((b.0 - a.0) as f64 / secs).round(), ((b.1 - a.1) as f64 / secs).round()));
    Some((json!({ "t": cur.at, "s": secs, "ns": round1(net_secs), "cpu": total.map(round1), "rx": iface.map(|i| i.0), "tx": iface.map(|i| i.1), "g": entries }), who))
}

/// "{"t":123,..." -> 123, without parsing the rest of a line that's too old to matter
fn t_of(line: &str) -> Option<i64> {
    let rest = line.strip_prefix("{\"t\":")?;
    rest[..rest.find(|c: char| !c.is_ascii_digit())?].parse().ok()
}

impl Usage {
    fn keys<'a>(dir: &Path, k: &'a mut Option<Map<String, Value>>) -> &'a mut Map<String, Value> {
        k.get_or_insert_with(|| std::fs::read(dir.join(KEYS)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
    }

    /// Once a minute, from housekeeping. The file work runs off the async threads.
    pub async fn record(&'static self, c: &'static Ctx) {
        let generation = *self.generation.lock().unwrap();
        let (net, net_secs) = c.sources.home.top.net.take(); // always, so nothing piles up while it's off
        if c.demo { return; }
        let s = c.settings.get();
        c.sources.home.top.net.keep(s["netAlways"] == json!(true) && s["usageHistory"] != json!(false));
        let days = s["usageDays"].as_u64().unwrap_or(1).clamp(1, 7);
        let entry = if s["usageHistory"] == json!(false) { *self.prev.lock().unwrap() = None; None } else { self.minute(c, generation, net, net_secs).await };
        // the retention holds while it's off too
        let dir = c.data.clone();
        match tokio::task::spawn_blocking(move || self.store(&dir, generation, entry, days)).await {
            Ok(Err(e)) => eprintln!("usage history: {e}"),
            Err(e) => eprintln!("usage history: {e}"),
            _ => {}
        }
    }

    async fn minute(&self, c: &Ctx, generation: u64, net: HashMap<i32, (String, (u64, u64))>, net_secs: f64) -> Option<(Value, Vec<(String, Value)>)> {
        #[cfg(not(target_os = "macos"))]
        let ps = crate::procs::ps();
        #[cfg(target_os = "macos")]
        let ps = top::parse_ps(&crate::util::run("/bin/ps", &["-A", "-o", "pid=,uid=,time=,rss=,comm="], crate::util::secs(5)).await.stdout);
        if ps.is_empty() { return None; }
        let iface = match crate::sources::home::default_iface().await { Some(i) => sys::iface_bytes(&i).map(|b| (i, b)), None => None };
        let t = c.table();
        let cur = Snap {
            at: now_ms(), up: Instant::now(), ps, ticks: sys::cpu_ticks(), iface,
            disk: t.values().filter_map(|p| Some((p.pid, (p.started_at, p.disk_total?)))).collect(),
        };
        // with no page in view the app and agent lists aren't kept up: refresh them for the grouping
        if crate::sources::asleep("apps", c.hub.clients(), c.hub.watched()) { for id in ["apps", "coding"] { c.sources.poll(c, id).await; } }
        let current = self.generation.lock().unwrap();
        if *current != generation { return None; }
        let mut g = self.prev.lock().unwrap();
        let p = g.replace(cur)?;
        let s = &c.sources;
        minute(&p, g.as_ref().unwrap(), &t, unsafe { libc::getuid() }, &net, net_secs, &c.ports(), &s.coding.last(), &s.apps.last())
    }

    /// Appends a minute, if there is one, and keeps to the retention. One lock with `clear`, so a
    /// prune can't bring back what was just deleted.
    fn store(&self, dir: &Path, generation: u64, entry: Option<(Value, Vec<(String, Value)>)>, days: u64) -> std::io::Result<()> {
        let current = self.generation.lock().unwrap();
        if *current != generation { return Ok(()); }
        let path = dir.join(FILE);
        let mut new = false;
        let mut k = self.keys.lock().unwrap();
        if let Some((line, who)) = entry {
            std::fs::create_dir_all(dir)?;
            append(&path, &line)?;
            let keys = Self::keys(dir, &mut k);
            new = who.iter().any(|(key, _)| !keys.contains_key(key));
            for (key, meta) in who { keys.insert(key, meta); }
        }
        if !path.exists() { return Ok(()); }
        let keys = Self::keys(dir, &mut k);
        // the retention, hourly, or as soon as it's shortened
        let now = now_ms();
        let mut pr = self.pruned.lock().unwrap();
        if now - pr.0 >= 3_600_000 || pr.1 != days {
            *pr = (now, days);
            prune(dir, keys, now - days as i64 * 86_400_000)?;
        } else if new {
            crate::util::save_whole(&dir.join(KEYS), &serde_json::to_vec(&*keys)?)?;
        }
        Ok(())
    }

}

pub(crate) fn append(path: &Path, line: &Value) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).read(true).open(path)?;
    // a line cut short (a crash, a full disk) stays on its own, not glued to this one
    let len = f.metadata()?.len();
    if len > 0 {
        use std::io::{Read, Seek, SeekFrom};
        let mut last = [0u8];
        f.seek(SeekFrom::Start(len - 1))?;
        f.read_exact(&mut last)?;
        if last[0] != b'\n' { writeln!(f)?; }
    }
    writeln!(f, "{line}")?;
    Ok(())
}

/// Drops minutes older than `cutoff`, and who's no longer in what's left
fn prune(dir: &Path, keys: &mut Map<String, Value>, cutoff: i64) -> std::io::Result<()> {
    prune_file(&dir.join(FILE), cutoff, Some(keys))?;
    crate::util::save_whole(&dir.join(KEYS), &serde_json::to_vec(&*keys)?)
}

pub(crate) fn prune_file(path: &Path, cutoff: i64, keys: Option<&mut Map<String, Value>>) -> std::io::Result<()> {
    let keep = |l: &str| t_of(l).is_some_and(|t| t >= cutoff);
    // line by line, never the whole file: who's in what stays, and whether anything goes.
    // A read that fails (invalid UTF-8 too) counts as an empty file, as reading it whole did
    let (mut seen, mut dropped) = (HashSet::new(), false);
    if let Ok(f) = std::fs::File::open(&path) {
        for line in std::io::BufReader::new(f).lines() {
            let Ok(line) = line else { seen.clear(); dropped = false; break };
            if !keep(&line) { dropped = true; continue; }
            if keys.is_none() { continue; }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                for key in v["g"].as_array().into_iter().flatten().filter_map(|e| e[0].as_str()) { seen.insert(key.to_string()); }
            }
        }
    }
    // rewritten only when something went, so a young history isn't copied every hour
    if dropped {
        let tmp = path.with_extension("tmp");
        let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for line in std::io::BufReader::new(std::fs::File::open(&path)?).lines() { let line = line?; if keep(&line) { writeln!(w, "{line}")?; } }
        w.into_inner().map_err(|e| e.into_error())?;
        std::fs::rename(tmp, &path)?;
    }
    if let Some(k) = keys { k.retain(|k, _| seen.contains(k)); }
    Ok(())
}

/// One group's own past: only the minutes it was recorded in, as the rest aren't zeros but unknown
#[derive(Default)]
pub(crate) struct Past { pub since: i64, pub last: i64, pub minutes: usize, pub seen: usize, pub cpu: Vec<f64>, pub mem: Vec<f64>, pub peak: (f64, f64) }

pub(crate) fn past(path: &Path, key: &str, mins: i64, now: i64) -> Past {
    let from = now - mins * 60_000;
    let mut p = Past::default();
    let mut at: Vec<(i64, f64, f64)> = vec![];
    for l in std::fs::File::open(path).into_iter().flat_map(|f| std::io::BufReader::new(f).lines().map_while(Result::ok)) {
        let Some(t) = t_of(&l).filter(|t| *t > from) else { continue };
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        if !at.is_empty() { p.minutes += 1; }
        // two sessions in one folder share a key: their minute is the sum
        let mine: Vec<&Value> = v["g"].as_array().into_iter().flatten().filter(|e| e[0] == key).collect();
        if mine.is_empty() { continue; }
        let sum = |i: usize| mine.iter().map(|e| e[i].as_f64().unwrap_or(0.0)).sum::<f64>();
        if at.is_empty() { p.minutes = 1; }
        at.push((t, sum(1), sum(2)));
    }
    let (Some(first), Some(last)) = (at.first().map(|x| x.0), at.last().map(|x| x.0)) else { return p };
    (p.since, p.last, p.seen) = (first, last, at.len());
    for m in &at { p.peak = (p.peak.0.max(m.1), p.peak.1.max(m.2)); }
    let mut slots = [(0.0, 0.0, 0.0); SPARK];
    for (t, cpu, mem) in &at {
        let s = &mut slots[((t - first) * (SPARK as i64 - 1) / (last - first).max(1)) as usize];
        *s = (s.0 + 1.0, s.1 + cpu, s.2 + mem);
    }
    for (n, cpu, mem) in slots.into_iter().filter(|s| s.0 > 0.0) { p.cpu.push(round1(cpu / n)); p.mem.push(round1(mem / n)); }
    p
}

impl Usage {
    /// Who used the most `by` over the last `mins`: averages and the busiest minute.
    /// ponytail: reads the file each time (7 days is about 25 MB); an index if it gets slow.
    pub fn query(&self, dir: &Path, by: &str, mins: i64) -> Value {
        let mut k = self.keys.lock().unwrap();
        Self::query_file(&dir.join(FILE), Self::keys(dir, &mut k), by, mins)
    }

    pub(crate) fn query_file(path: &Path, keys: &Map<String, Value>, by: &str, mins: i64) -> Value {
        let now = now_ms();
        let from = now - mins * 60_000;
        let lines = std::fs::File::open(path).into_iter().flat_map(|f| std::io::BufReader::new(f).lines().map_while(Result::ok))
            .filter(|l| t_of(l).is_some_and(|t| t > from)).filter_map(|l| serde_json::from_str::<Value>(&l).ok());
        Self::rank(lines, keys, by, mins, now)
    }

    pub(crate) fn rank(lines: impl Iterator<Item=Value>, keys: &Map<String, Value>, by: &str, mins: i64, now: i64) -> Value {
        let from = now - mins * 60_000;
        let mut machine = [0.0; 4]; // memory, reads, writes, disk coverage
        let net = by == "net";
        let (mut covered, mut net_covered, mut since) = (0.0, 0.0, None::<i64>);
        let (mut tot_cpu, mut tot_rx, mut tot_tx, mut if_secs) = (0.0, 0.0, 0.0, 0.0);
        let mut bucket_secs = [0.0; SPARK];
        // per group: sums of value x seconds for the six measures, its busiest minute, its sparkline
        let mut agg: HashMap<String, ([f64; 6], f64, [f64; SPARK])> = HashMap::new();
        for l in lines {
            let (t, s, ns) = (l["t"].as_i64().unwrap_or(0), l.f64_of("s"), l.f64_of("ns"));
            let start = t - (s * 1000.0) as i64;
            since = Some(since.map_or(start, |x| x.min(start)));
            machine[0] += l.f64_of("mem") * s;
            if l["diskR"].is_number() { machine[1] += l.f64_of("diskR") * s; machine[2] += l.f64_of("diskW") * s; machine[3] += s; }
            covered += s; net_covered += ns;
            tot_cpu += l.f64_of("cpu") * s;
            if l["rx"].is_number() { tot_rx += l.f64_of("rx") * s; tot_tx += l.f64_of("tx") * s; if_secs += s; }
            let w = if net { ns } else { s };
            let b = (((t - from) as f64 / (now - from) as f64 * SPARK as f64) as usize).min(SPARK - 1);
            bucket_secs[b] += w;
            let mut minute: HashMap<&str, f64> = HashMap::new(); // two sessions in one folder share a key: their minute is the sum
            for e in l["g"].as_array().into_iter().flatten() {
                let Some(k) = e[0].as_str() else { continue };
                let v: Vec<f64> = (1..7).map(|i| e[i].as_f64().unwrap_or(0.0)).collect();
                let a = agg.entry(k.to_string()).or_insert(([0.0; 6], 0.0, [0.0; SPARK]));
                for i in 0..6 { a.0[i] += v[i] * if i >= 4 { ns } else { s }; }
                let m = match by { "mem" => v[1], "disk" => v[2] + v[3], "net" => v[4] + v[5], _ => v[0] };
                a.2[b] += m * w;
                *minute.entry(k).or_default() += m;
            }
            if !net || ns >= 30.0 { for (k, m) in minute { if let Some(a) = agg.get_mut(k) { a.1 = a.1.max(m); } } } // a busiest "minute" of a few watched seconds isn't one
        }
        let avg = |sum: f64, secs: f64| if secs > 0.0 { round1(sum / secs) } else { 0.0 };
        let mut groups: Vec<(f64, Value)> = agg.into_iter().map(|(key, (sum, peak, spark))| {
            let mut g = keys.get(&key).cloned().unwrap_or_else(|| json!({ "kind": "process", "name": key.split_once(':').map_or(key.as_str(), |x| x.1) }));
            g["key"] = json!(key);
            for (i, f) in ["cpu", "mem", "diskR", "diskW", "rx", "tx"].iter().enumerate() { g[*f] = json!(avg(sum[i], if i >= 4 { net_covered } else { covered })); }
            g["peak"] = json!(round1(peak));
            g["spark"] = json!((0..SPARK).filter(|&b| bucket_secs[b] > 0.0).map(|b| avg(spark[b], bucket_secs[b])).collect::<Vec<_>>()); // time not recorded isn't 0
            let v = match by { "mem" => g.f64_of("mem"), "disk" => g.f64_of("diskR") + g.f64_of("diskW"), "net" => g.f64_of("rx") + g.f64_of("tx"), _ => g.f64_of("cpu") };
            (v, g)
        }).filter(|(v, _)| *v > 0.0).collect();
        groups.sort_by(|a, b| b.0.total_cmp(&a.0));
        let count = groups.len();
        let sum = |f: &str| round1(groups.iter().map(|g| g.1.f64_of(f)).sum());
        let mut result = json!({ "by": by, "mins": mins, "count": count, "since": since, "covered": round1(covered), "netCovered": round1(net_covered),
            "total": { "cpu": avg(tot_cpu, covered), "diskR": sum("diskR"), "diskW": sum("diskW"), "rx": avg(tot_rx, if_secs), "tx": avg(tot_tx, if_secs) },
            "groups": groups.into_iter().take(40).map(|g| g.1).collect::<Vec<_>>() });
        if machine[0] > 0.0 { result["total"]["mem"] = json!(avg(machine[0], covered)); }
        if machine[3] > 0.0 {
            result["diskAvailable"] = json!(true);
            result["total"]["diskR"] = json!(avg(machine[1], machine[3]));
            result["total"]["diskW"] = json!(avg(machine[2], machine[3]));
        }
        result
    }

    /// What's stored, for Settings
    pub fn info(&self, dir: &Path) -> Value {
        let bytes: u64 = history_files(dir).map(|p| p.metadata().map(|m| m.len()).unwrap_or(0)).sum();
        let first = std::fs::File::open(dir.join(FILE)).ok().and_then(|f| std::io::BufReader::new(f).lines().map_while(Result::ok).next()).and_then(|l| t_of(&l));
        json!({ "path": dir.join(FILE).to_string_lossy(), "bytes": bytes, "since": first })
    }

    pub fn clear(&self, dir: &Path, machines: &crate::sources::machines::Machines) {
        let mut generation = self.generation.lock().unwrap();
        *generation += 1;
        *self.prev.lock().unwrap() = None;
        *self.keys.lock().unwrap() = None;
        *self.pruned.lock().unwrap() = (0, 0);
        machines.reset_minutes();
        for path in history_files(dir) { let _ = std::fs::remove_file(path); }
    }
}

fn history_files(dir: &Path) -> impl Iterator<Item = std::path::PathBuf> + '_ {
    std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).filter(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        matches!(name.as_ref(), FILE | KEYS) || name.strip_prefix("usage-").and_then(|n| n.strip_suffix(".jsonl"))
            .is_some_and(|id| id.len() == 12 && id.bytes().all(|b| b.is_ascii_hexdigit()))
    }).map(|e| e.path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_without_it_is_unknown_not_zero() {
        let f = tempfile::NamedTempFile::new().unwrap();
        let l: String = (0..720).map(|i| format!("{}\n", json!({ "t": i * 60_000 + 60_000, "s": 60.0, "g": if i % 2 == 0 { json!([["p:web", 10.0, 500.0, 0, 0, 0, 0]]) } else { json!([["p:other", 90.0, 9000.0, 0, 0, 0, 0]]) } }))).collect();
        std::fs::write(f.path(), l).unwrap();
        let p = past(f.path(), "p:web", 1440, 721 * 60_000);
        assert!(p.mem.len() > 20 && p.mem.iter().all(|m| *m == 500.0), "{:?}", p.mem);
        assert_eq!((p.seen, p.minutes, p.peak), (360, 720, (10.0, 500.0)));
        assert_eq!(past(f.path(), "p:we", 1440, 721 * 60_000).seen, 0);
    }

    fn ps(rows: &[(i32, u32, f64, &str)]) -> Ps { rows.iter().map(|&(p, u, t, c)| (p, (u, t, 10.0, c.to_string()))).collect() }
    static UP: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    fn snap(at: i64, p: Ps) -> Snap { Snap { at, up: *UP + std::time::Duration::from_millis(at as u64), ps: p, ticks: None, disk: HashMap::new(), iface: None } }

    #[test]
    fn a_minute_is_exact_averages_and_new_processes_count_whole() {
        let a = snap(0, ps(&[(10, 0, 100.0, "/usr/sbin/WindowServer"), (20, 501, 5.0, "/bin/zsh")]));
        let b = snap(60_000, ps(&[(10, 0, 130.0, "/usr/sbin/WindowServer"), (20, 501, 5.0, "/bin/zsh"), (30, 501, 6.0, "/usr/bin/make")]));
        let net = HashMap::from([(40, ("curl".to_string(), (6_000_000, 60_000)))]); // ended before the reading
        let (line, who) = minute(&a, &b, &Table::new(), 501, &net, 60.0, &[], &[], &[]).unwrap();
        let g = |k: &str| line["g"].as_array().unwrap().iter().find(|e| e[0] == k).cloned();
        assert_eq!(g("s:curl").unwrap()[5], json!(100_000.0), "an ended process keeps its traffic, by nettop's name");
        assert_eq!(g("s:WindowServer").unwrap()[1], json!(50.0), "30 s of CPU in 60 s");
        assert_eq!(g("p:make").unwrap()[1], json!(10.0), "started this minute: all 6 s count");
        assert_eq!(g("p:zsh").unwrap()[1], json!(0.0), "kept for its memory");
        assert_eq!(line["s"], json!(60.0));
        assert!(who.iter().all(|(_, m)| m.get("pids").is_none() && m.get("cpu").is_none()), "who it is, not what it used");
        assert!(minute(&a, &snap(3_600_000, b.ps.clone()), &Table::new(), 501, &HashMap::new(), 0.0, &[], &[], &[]).is_none(), "an hour asleep isn't a minute");
    }

    #[test]
    fn a_minute_that_changed_interface_has_no_network_total() {
        let at = |t, name: &str, rx| Snap { iface: Some((name.into(), (rx, 0))), ..snap(t, ps(&[(20, 501, 5.0, "/bin/zsh")])) };
        let rx = |a: &Snap, b: &Snap| minute(a, b, &Table::new(), 501, &HashMap::new(), 0.0, &[], &[], &[]).unwrap().0["rx"].clone();
        assert_eq!(rx(&at(0, "en0", 1_000), &at(60_000, "en0", 61_000)), json!(1000.0));
        assert_eq!(rx(&at(0, "en0", 1_000), &at(60_000, "en7", 900_000_000_000)), Value::Null, "Wi-Fi to cable: not 900 GB in a minute");
    }

    #[test]
    fn a_new_title_is_not_a_new_process_and_sleep_is_not_running_time() {
        let a = snap(100_000, ps(&[(10, 501, 3600.0, "postgres: app idle"), (11, 501, 3.0, "/bin/old")]));
        let mut b = snap(160_000, ps(&[(10, 501, 3606.0, "postgres: app SELECT"), (11, 501, 30.0, "/bin/reused")]));
        let started = |pid, started_at| (pid, crate::table::Proc { pid, uid: 501, comm: if pid == 10 { "postgres: app SELECT" } else { "/bin/reused" }.into(), started_at, ..Default::default() });
        let t = Table::from([started(10, Some(5000)), started(11, Some(120_000))]);
        let cpu = |b: &Snap| { let l = minute(&a, b, &t, 501, &HashMap::new(), 0.0, &[], &[], &[]).unwrap().0;
            l["g"].as_array().unwrap().iter().map(|e| (e[0].as_str().unwrap().to_string(), e[1].as_f64().unwrap())).collect::<HashMap<_, _>>() };
        assert_eq!(cpu(&b), HashMap::from([("p:postgres: app SELECT".into(), 10.0), ("p:reused".into(), 50.0)]), "6 s in this minute, not its hour; the reused pid whole");
        b.at += 120_000; // the clock went on for two minutes the Mac slept through
        assert_eq!(cpu(&b)["p:postgres: app SELECT"], 10.0, "over the minute it ran");
    }

    #[test]
    fn the_busiest_minute_adds_up_what_shares_a_key() {
        let now = 1_000_000_000;
        let l = |ago: i64, a: f64, b: f64| json!({ "t": now - ago * 60_000, "s": 60, "ns": 0, "cpu": 100, "g": [["agent:x:/r", a, 1, 0, 0, 0, 0], ["agent:x:/r", b, 1, 0, 0, 0, 0]] });
        let q = Usage::rank([l(2, 40.0, 50.0), l(1, 10.0, 10.0)].into_iter(), &Map::new(), "cpu", 60, now);
        assert_eq!((q["groups"][0]["cpu"].as_f64(), q["groups"][0]["peak"].as_f64()), (Some(55.0), Some(90.0)));
    }

    #[test]
    fn a_period_is_the_average_of_its_minutes_and_the_busiest_one() {
        let dir = std::env::temp_dir().join(format!("hunt-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let u = Usage::default();
        let now = now_ms();
        let line = |ago: i64, cpu: f64, ns: f64, rx: f64| json!({ "t": now - ago * 60_000, "s": 60.0, "ns": ns, "cpu": 100.0, "rx": 1000.0, "tx": 0.0,
            "g": [["a:chrome", cpu, 500.0, 0.0, 0.0, rx, 0.0]] });
        let who = || vec![("a:chrome".to_string(), json!({ "kind": "app", "name": "Chrome" }))];
        u.store(&dir, 0, Some((line(90, 99.0, 0.0, 0.0), who())), 1).unwrap(); // outside the hour
        u.store(&dir, 0, Some((line(2, 80.0, 30.0, 2000.0), who())), 1).unwrap();
        // a line cut short by a crash stays apart from the next one
        std::fs::OpenOptions::new().append(true).open(dir.join(FILE)).unwrap().write_all(br#"{"t":1,"s":6"#).unwrap();
        u.store(&dir, 0, Some((line(1, 20.0, 0.0, 0.0), who())), 1).unwrap();
        let q = u.query(&dir, "cpu", 60);
        let g = &q["groups"][0];
        assert_eq!((g["name"].clone(), g["cpu"].clone(), g["peak"].clone()), (json!("Chrome"), json!(50.0), json!(80.0)));
        assert_eq!(g["rx"], json!(2000.0), "network averages over the seconds it was watched");
        assert_eq!((q["covered"].clone(), q["total"]["rx"].clone()), (json!(120.0), json!(1000.0)));
        assert_eq!(u.info(&dir)["since"].as_i64(), Some(now - 90 * 60_000));
        prune(&dir, &mut Map::new(), now - 60 * 60_000).unwrap();
        assert_eq!(u.info(&dir)["since"].as_i64(), Some(now - 2 * 60_000), "older than the retention is gone");
        let bytes = u.info(&dir)["bytes"].as_u64().unwrap();
        let remote = dir.join("usage-aabbccddeeff.jsonl");
        std::fs::write(&remote, b"sample").unwrap();
        assert_eq!(u.info(&dir)["bytes"], bytes + 6);
        u.clear(&dir, &Default::default());
        u.store(&dir, 0, Some((line(0, 1.0, 0.0, 0.0), who())), 1).unwrap();
        assert!(!remote.exists());
        assert_eq!(u.info(&dir)["bytes"], json!(0));
        u.store(&dir, 1, None, 1).unwrap();
        assert!(!dir.join(KEYS).exists(), "with nothing recorded, nothing is written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn query_weights_each_group_in_file_order() {
        let dir = std::env::temp_dir().join(format!("hunt-usage-query-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let now = now_ms();
        let line = |ago, s, ns, g: Value| json!({ "t": now - ago * 60_000i64, "s": s, "ns": ns, "cpu": 10, "rx": 100, "tx": 10, "g": g });
        let lines = [
            line(5i64, 60, 0, json!([["a", 1.25, 10, 2, 3, 0, 0]])),
            line(3, 30, 30, json!([["a", 1.5, 10, 2, 3, 100, 10], ["b", 20, 20, 5, 10, 30, 3]])),
            line(1, 60, 15, json!([["a", 2.25, 10, 2, 3, 400, 40]])),
        ];
        let mut f = std::fs::File::create(dir.join(FILE)).unwrap();
        for l in lines { writeln!(f, "{l}").unwrap(); }
        let q = Usage::default().query(&dir, "net", 60);
        assert_eq!(q.to_string(), json!({ "by": "net", "mins": 60, "count": 2, "since": now - 360_000, "covered": 150.0, "netCovered": 45.0,
            "total": { "cpu": 10.0, "diskR": 3.0, "diskW": 5.0, "rx": 100.0, "tx": 10.0 },
            "groups": [
                { "kind": "process", "name": "a", "key": "a", "cpu": 1.7, "mem": 10.0, "diskR": 2.0, "diskW": 3.0, "rx": 200.0, "tx": 20.0, "peak": 110.0, "spark": [110.0, 440.0] },
                { "kind": "process", "name": "b", "key": "b", "cpu": 4.0, "mem": 4.0, "diskR": 1.0, "diskW": 2.0, "rx": 20.0, "tx": 2.0, "peak": 33.0, "spark": [33.0, 0.0] }
            ] }).to_string());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn prune_replaces_only_when_lines_drop_and_retains_their_keys() {
        use std::os::unix::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("hunt-usage-prune-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(FILE);
        let kept = "{\"t\":2, \"g\":[[\"b\"],[\"c\"]]}\n{\"t\":3, \"g\":[]}\n";
        std::fs::write(&path, format!("{{\"t\":1,\"g\":[[\"a\"]]}}\n{}", kept.replace('\n', "\r\n"))).unwrap();
        let mut keys = json!({ "a": 1, "b": 2, "c": 3 }).as_object().unwrap().clone();
        prune(&dir, &mut keys, 2).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), kept.as_bytes());
        assert_eq!(std::fs::read(dir.join(KEYS)).unwrap(), br#"{"b":2,"c":3}"#);
        let ino = std::fs::metadata(&path).unwrap().ino();
        prune(&dir, &mut keys, 2).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), ino);
        assert!(!path.with_extension("tmp").exists());

        let invalid = [kept.as_bytes(), b"junk\n\xff"].concat();
        std::fs::write(&path, &invalid).unwrap();
        prune(&dir, &mut keys, 2).unwrap();
        assert!(keys.is_empty());
        assert_eq!(std::fs::read(dir.join(KEYS)).unwrap(), b"{}");
        assert_eq!(std::fs::read(&path).unwrap(), invalid);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), ino);
        assert!(!path.with_extension("tmp").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lines_are_found_by_time_without_parsing() {
        assert_eq!(t_of(r#"{"t":1795792322000,"s":60.0}"#), Some(1795792322000));
        assert_eq!(t_of("junk"), None);
    }

    #[test]
    fn servers_and_agents_keep_their_key_across_restarts() {
        assert_eq!(hkey(&json!({ "key": "s:123", "kind": "server", "cwd": "/r/shop", "name": "shop" })), "srv:/r/shop");
        assert_eq!(hkey(&json!({ "key": "g:9", "kind": "agent", "agent": "Claude Code", "cwd": "/r/x" })), "agent:Claude Code:/r/x");
        assert_eq!(hkey(&json!({ "key": "a:77", "kind": "app", "bundleId": "com.x", "path": "/Applications/X.app" })), "a:com.x/Applications/X.app");
    }
}
