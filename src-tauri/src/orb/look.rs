//! What an answer can ask Hunt to look at next. The agent has no tools: it names checks from this
//! list, Hunt runs them itself, and what they found goes back as more facts, cleaned like the others.
//! Every check only reads, and a name counts only if a running process has it.
use super::facts::{self, bar, clean, dur, folder, join, mb, named, num, or, pid, rate, to, words, Data, Fact, AREAS};
use crate::state::Ctx;
use crate::util::{basename, now_ms, secs, Get};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

/// One of the system's own tools, with its numbers written the same in every language
async fn run(file: &str, args: &[&str], timeout: Duration) -> crate::util::Out { crate::util::run_env(file, args, timeout, &[("LC_ALL", "C")]).await }

/// Told to the agent with its instructions
pub const MENU: &str = "process NAME: what it is, how long it has run, who started it, its biggest parts
history NAME: its memory and CPU over the last 24 hours, so whether it grew
watch NAME: measure it for 8 seconds, right now
files NAME: how many files it holds open, and in which folders
disk: which of the person's own programs read and write the most, measured for 5 seconds
memory: memory pressure, swap and compression, and whether it is swapping right now
heat: whether heat is slowing this Mac down, and how long it has been on
ports, agents, containers, machines, jobs, storage: everything Hunt knows about these";

#[derive(Debug, Clone, PartialEq)]
pub struct Look { pub what: &'static str, pub name: String, pub pid: Option<i32>, pub vague: bool }

/// Settles which one a name means, from the facts the agent was sent: "f3", or a name only one of them has
pub fn aim(mut l: Look, facts: &[Fact]) -> Look {
    if l.name.is_empty() { return l; }
    let id = l.name.trim_matches(['[', ']']);
    if let Some(f) = id.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()).and_then(|n| facts.get(n.checked_sub(1)?)) {
        (l.name, l.pid, l.vague) = (f.name.clone(), f.pid(), !f.runs()); // a container or a job isn't the program that shares its name
        return l;
    }
    let mut who: Vec<Option<i32>> = facts.iter().filter(|f| f.runs() && f.name.eq_ignore_ascii_case(&l.name)).map(Fact::pid).collect();
    who.sort(); who.dedup();
    (l.pid, l.vague) = (who.first().copied().flatten().filter(|_| who.len() == 1), who.len() > 1);
    l
}

/// "@@look history Google Chrome; memory" -> the ones on the list, at most four at a time
pub fn wanted(full: &str) -> Vec<Look> {
    let line = full.lines().find_map(|l| l.trim().strip_prefix("@@look")).unwrap_or("");
    let mut out: Vec<Look> = vec![];
    for x in line.trim_start_matches(':').split(';') {
        let (verb, name) = x.trim().split_once(char::is_whitespace).unwrap_or((x.trim(), ""));
        let verb = verb.to_lowercase();
        let named = ["process", "history", "watch", "files"].into_iter().find(|v| *v == verb);
        let Some(what) = named.or_else(|| ["disk", "memory", "heat"].into_iter().chain(AREAS).find(|v| *v == verb && *v != "mac")) else { continue };
        let l = Look { what, name: if named.is_some() { clean(name.trim().trim_matches('"'), 70) } else { String::new() }, pid: None, vague: false };
        if (named.is_none() || !l.name.is_empty()) && out.len() < 4 && !out.contains(&l) { out.push(l); }
    }
    out
}

/// Where to start when a thorough look was asked for and none was picked: what it's about, then this Mac
pub fn first(facts: &[Fact], about: &str) -> Vec<Look> {
    let w = words(about);
    let look = |what, name: &str| Look { what, name: name.into(), pid: None, vague: false };
    let at = |what, f: &Fact| Look { pid: f.pid(), ..look(what, &f.name) };
    // "my api server" is the server, though the agent working in that folder is called api too
    let kind = ["server", "agent"].into_iter().find(|k| w.iter().any(|x| x == k));
    let served = |f: &Fact| f.text.split([' ', ',']).filter_map(|t| t.rsplit_once('/')).any(|(_, dir)| dir.chars().count() > 2 && w.contains(&dir.to_lowercase()));
    let is = |f: &&Fact| f.runs() && match kind { Some(k) => f.kind == k && (named(&w, &f.name) || served(f)), None => named(&w, &f.name) };
    match facts.iter().find(is) {
        Some(f) => vec![at("process", f), at("history", f), at("watch", f), look("memory", "")],
        None => vec![look("memory", ""), look("heat", ""), look("disk", "")],
    }
}

impl Look {
    /// What the page says while it runs
    pub fn say(&self) -> String {
        match self.what {
            "process" => format!("What {} is", self.name), "history" => format!("{} over the last day", self.name),
            "watch" => format!("Watching {} for 8 seconds", self.name), "files" => format!("Files {} has open", self.name),
            "disk" => "Who is using the disk".into(), "memory" => "Memory pressure and swap".into(), "heat" => "Heat and uptime".into(),
            "ports" => "Dev servers".into(), "agents" => "Coding agents".into(), "containers" => "Containers".into(), "machines" => "Other machines".into(), "jobs" => "Scheduled jobs".into(), _ => "Storage".into(),
        }
    }
    pub fn key(&self) -> String { format!("{} {}", self.what, self.name).trim().to_lowercase() }

    /// Its own on the page, where two of a name are two checks
    pub fn id(&self) -> String { format!("{} {}", self.key(), self.pid.unwrap_or(0)) }

    /// The facts it adds, and the few words the page puts next to it
    pub async fn run(&self, c: &'static Ctx, d: &Data) -> (Vec<Fact>, String) {
        let none = |why: &str| (vec![Fact::new("mac", "check", &self.say(), why.into())], "nothing to read".to_string());
        match self.what {
            "memory" => memory(c).await,
            "heat" => heat(c).await,
            "disk" => if c.demo { none("the sample data has none") } else { disk().await },
            area if AREAS.contains(&area) => {
                if c.settings.tab_hidden(area) { return none("that part of Hunt is turned off in Settings"); }
                let mut f = facts::gather("", "", &[area], d, now_ms());
                f.truncate(20);
                let n = f.len();
                (f, format!("{n} read"))
            }
            what => {
                if self.vague { return none("this checks one program running on this Mac, and that name isn't clearly one: ask with the number of its fact, like f3"); }
                let Some(g) = find(c, self).await else { return none("Hunt found nothing running now that is clearly this one") };
                match what {
                    "process" => process(c, &g).await,
                    "history" => history(c, d, &g).await,
                    "watch" if c.demo => none("the sample data can't be measured"),
                    "watch" => watch(&g).await,
                    _ => files(&g),
                }
            }
        }
    }
}

/// A group as Home ranks them. Not found is better than a neighbour measured under its name
async fn find(c: &Ctx, l: &Look) -> Option<Value> {
    let top = c.sources.home.top.scan_top(c, "any", usize::MAX).await;
    let groups = top["groups"].as_array()?;
    match l.pid { Some(p) => by_pid(groups, p), None => pick(groups, &l.name) }.cloned()
}
fn by_pid(groups: &[Value], p: i32) -> Option<&Value> {
    groups.iter().find(|g| pid(&g["pid"]) == p.to_string()).or_else(|| groups.iter().find(|g| pids(g).contains(&p)))
}
fn pick<'a>(groups: &'a [Value], name: &str) -> Option<&'a Value> {
    let low = name.to_lowercase();
    // "node :3001" is whoever serves 3001, whatever else is called node
    let (low, port) = low.split_once(" :").map_or((low.trim(), None), |(n, p)| (n.trim(), p.split(|c: char| !c.is_ascii_digit()).next().and_then(|p| p.parse::<u64>().ok())));
    if let Some(p) = port {
        if let Some(g) = groups.iter().find(|g| g["ports"].as_array().is_some_and(|l| l.iter().any(|x| x.as_u64() == Some(p)))) { return Some(g); }
        return groups.iter().find(|g| g["kind"] == "app" && basename(g.str_of("name")).to_lowercase() == low); // an app that listens stays an app
    }
    if low.is_empty() { return None; }
    let is = |g: &Value| basename(g.str_of("name")).to_lowercase() == low;
    groups.iter().find(|g| is(g)).or_else(|| groups.iter().find(|g| g["procs"].as_array().into_iter().flatten().any(|p| p.str_of("name").to_lowercase() == low)))
        .or_else(|| { let w = words(low); groups.iter().find(|g| { let n = words(title(g)); !w.is_empty() && w.iter().all(|x| n.contains(x)) }) }) // "Chrome" for Google Chrome
}
fn title(g: &Value) -> &str { basename(g.str_of("name")) }
fn pids(g: &Value) -> Vec<i32> { g["pids"].as_array().into_iter().flatten().filter_map(|p| pid(p).parse().ok()).collect() }
fn place(g: &Value) -> Value {
    let p = pid(&g["pid"]);
    match g.str_of("kind") { "server" => to("servers", format!("{p}:")), "agent" => to("coding", format!("g:{p}")), "app" => to("apps", format!("a:{p}")), _ => to("home", "mem") }
}
fn fact(g: &Value, kind: &str, text: String) -> Fact {
    let mut f = Fact::new("mac", kind, title(g), text);
    f.show = place(g);
    f.icon = facts::icon(g);
    if g["kind"] == "app" && g["hasIcon"] == json!(true) { f.icon["app"] = g["pid"].clone(); }
    f
}

/// "22-04:54:32", "04:54:32" or "54:32" as ps prints how long something has run, in ms
fn etime(s: &str) -> Option<i64> {
    let (d, rest) = s.split_once('-').map_or((0, s), |(d, r)| (d.parse().unwrap_or(0), r));
    rest.split(':').try_fold(0i64, |a, x| Some(a * 60 + x.parse::<i64>().ok()?)).map(|t| (d * 86_400 + t) * 1000)
}

/// When this Mac last started, from `kern.boottime`
fn booted(s: &str) -> Option<i64> { Some(s.split("sec = ").nth(1)?.split(',').next()?.trim().parse::<i64>().ok()? * 1000) }
/// What starts before the clock is set seems to have run since 1970: never longer than the Mac itself
fn ran(ms: i64, since: Option<i64>) -> i64 { since.map_or(ms, |s| ms.min(s)) }

async fn process(c: &Ctx, g: &Value) -> (Vec<Fact>, String) {
    let (cpu, mem) = (num(&g["cpu"]), num(&g["mem"]));
    let mut parts = vec![match g.str_of("kind") { "server" => "a dev server", "agent" => "a coding agent", "app" => "an app", "system" => "part of macOS, or run by another user", _ => "a program of yours" }.to_string(),
        format!("memory {}", mb(mem)), format!("CPU {cpu:.0}% of one core")];
    let mut found = mb(mem);
    if !c.demo {
        let (ps, boot) = tokio::join!(run("/bin/ps", &["-A", "-o", "pid=,ppid=,etime=,comm="], secs(5)), run("/usr/sbin/sysctl", &["-n", "kern.boottime"], secs(3)));
        let (ps, since) = (ps.stdout, booted(&boot.stdout).map(|b| now_ms() - b));
        let all: HashMap<&str, (&str, &str, String)> = ps.lines().filter_map(|l| { let mut w = l.split_whitespace(); Some((w.next()?, (w.next()?, w.next()?, w.collect::<Vec<_>>().join(" ")))) }).collect();
        if let Some((ppid, up, _)) = all.get(pid(&g["pid"]).as_str()) {
            if let Some(ms) = etime(up).map(|ms| ran(ms, since)) { parts.push(format!("running for {}", dur(ms))); found = format!("{found}, up {}", dur(ms)); }
            if let Some((_, _, who)) = all.get(ppid) { parts.push(format!("started by {}", clean(basename(who), 40))); }
        }
    }
    let n = num(&g["count"]);
    if n > 1.0 {
        parts.push(format!("{n:.0} processes"));
        let big: Vec<String> = g["procs"].as_array().into_iter().flatten().take(4).map(|p| format!("{} {}", clean(p.str_of("name"), 40), mb(num(&p["mem"])))).collect();
        parts.push(format!("the biggest: {}", big.join(", ")));
    }
    let mut f = fact(g, "process", join(parts));
    f.bars = vec![bar("mem", mem, mb(mem), &format!("{cpu:.0}% CPU"))];
    (vec![f], found)
}

/// The usage history Hunt keeps for Home's panels, for exactly this program over the last day
async fn history(c: &'static Ctx, d: &Data, g: &Value) -> (Vec<Fact>, String) {
    let name = title(g);
    if c.demo {
        let Some(it) = d.home["items"].as_array().into_iter().flatten().find(|i| i["spark"].is_array() && i["subject"].str_of("name") == name) else { return (vec![fact(g, "history", "the sample data has no history for it".into())], "no history".into()) };
        let p: Vec<f64> = it["spark"].as_array().into_iter().flatten().map(num).collect();
        return trend(g, if it["type"] == "mem" { "mem" } else { "cpu" }, &p, "the last 10 min");
    }
    if c.settings.get()["usageHistory"] == json!(false) { return (vec![fact(g, "history", "the usage history is off in Settings, so there is no record of it".into())], "history is off".into()); }
    let key = crate::usage::hkey(g);
    let mut p = tokio::task::spawn_blocking(move || crate::usage::past(&c.data.join("usage.jsonl"), &key, 1440, now_ms())).await.unwrap_or_default();
    if p.seen < 2 { return (vec![fact(g, "history", "never among the 25 biggest in a minute Hunt recorded in the last day, so there is no history of it".into())], "too small to be recorded".into()); }
    // small enough to go unrecorded since: the line still ends at what it uses now
    if now_ms() - p.last > 5 * 60_000 { p.mem.push(num(&g["mem"])); p.cpu.push(num(&g["cpu"])); }
    let span = format!("the last {}", dur(now_ms() - p.since));
    // it's recorded only while it's one of the biggest: say when that wasn't always
    let gaps = if p.seen * 10 < p.minutes * 9 { format!(", known for only {} of those {} minutes, when it was among the 25 biggest", p.seen, p.minutes) } else { String::new() };
    let (mut out, said) = trend(g, "mem", &p.mem, &span);
    let (cpu, _) = trend(g, "cpu", &p.cpu, &span);
    out.extend(cpu);
    for (f, peak) in out.iter_mut().zip([amount("mem", p.peak.1), amount("cpu", p.peak.0)]) { f.text = format!("{}, busiest minute {peak}{gaps}", f.text); }
    (out, said)
}
fn amount(by: &str, v: f64) -> String { if by == "mem" { mb(v) } else { format!("{v:.0}% of one core") } }

/// From where to where, as a line to draw and as words to read
fn trend(g: &Value, by: &str, points: &[f64], span: &str) -> (Vec<Fact>, String) {
    let (Some(a), Some(b)) = (points.first(), points.last()) else { return (vec![fact(g, "history", "nothing recorded yet".into())], "nothing recorded".into()) };
    let (low, high) = points.iter().fold((f64::MAX, 0f64), |(l, h), x| (l.min(*x), h.max(*x)));
    let steady = (b - a).abs() < a.max(*b) * 0.1;
    let mut f = fact(g, if by == "mem" { "memory history" } else { "CPU history" }, format!("over {span}: from {} to {}, lowest {}, highest {}", amount(by, *a), amount(by, *b), amount(by, low), amount(by, high)));
    f.trend = json!({ "unit": by, "points": points, "from": short(by, *a), "to": short(by, *b), "span": span });
    (vec![f], if steady { format!("steady at {}", short(by, *b)) } else { format!("{} to {}", short(by, *a), short(by, *b)) })
}
fn short(by: &str, v: f64) -> String { if by == "mem" { mb(v) } else { format!("{:.1} cores", v / 100.0) } }

/// A reading a second. ps, as only it can read other users' processes
async fn watch(g: &Value) -> (Vec<Fact>, String) {
    let list = pids(g).iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
    let mut seen: Vec<(std::time::Instant, f64, f64)> = vec![]; // when, CPU seconds, MB
    for i in 0..9 {
        if i > 0 { tokio::time::sleep(Duration::from_secs(1)).await; }
        let out = run("/bin/ps", &["-o", "time=,rss=", "-p", &list], secs(3)).await.stdout;
        let sum = out.lines().filter_map(|l| { let (t, m) = l.trim().split_once(char::is_whitespace)?; Some((crate::top::cpu_time(t)?, m.trim().parse::<f64>().ok()? / 1024.0)) }).fold((0.0, 0.0), |a, x| (a.0 + x.0, a.1 + x.1));
        if sum.1 > 0.0 { seen.push((std::time::Instant::now(), sum.0, sum.1)); }
    }
    let (Some(a), Some(b)) = (seen.first(), seen.last()) else { return (vec![fact(g, "measured now", "it ended before Hunt could measure it".into())], "it ended".into()) };
    let cpu: Vec<f64> = seen.windows(2).map(|w| ((w[1].1 - w[0].1) / (w[1].0 - w[0].0).as_secs_f64().max(0.1) * 100.0).max(0.0)).collect();
    let (avg, high, moved) = (cpu.iter().sum::<f64>() / cpu.len().max(1) as f64, cpu.iter().fold(0f64, |a, x| a.max(*x)), b.2 - a.2);
    let change = if moved.abs() < 1.0 { "did not change".into() } else { format!("{} by {}", if moved > 0.0 { "grew" } else { "shrank" }, mb(moved.abs())) };
    let f = fact(g, "measured now", format!("over 8 seconds: CPU {avg:.0}% of one core on average, {high:.0}% at most; resident memory {change}"));
    (vec![f], format!("{:.1} cores, memory {}", avg / 100.0, if moved.abs() < 1.0 { "steady".into() } else { change }))
}

fn files(g: &Value) -> (Vec<Fact>, String) {
    if matches!(g.str_of("kind"), "system" | "rest") { return (vec![fact(g, "open files", "macOS doesn't let Hunt see the files of a process it runs itself".into())], "macOS keeps this private".into()); }
    let mut by: HashMap<String, usize> = HashMap::new();
    let mut total = 0;
    for p in pids(g) {
        for path in crate::fds::files(p) {
            total += 1;
            if let Some((dir, _)) = path.rsplit_once('/') { *by.entry(folder(dir)).or_default() += 1; }
        }
    }
    let mut top: Vec<(String, usize)> = by.into_iter().filter(|x| !x.0.is_empty()).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let most = top.iter().take(4).map(|(d, n)| format!("{n} in {}", clean(d, 60))).collect::<Vec<_>>().join(", ");
    (vec![fact(g, "open files", format!("{total} files open{}", if most.is_empty() { String::new() } else { format!(": {most}") }))], format!("{total} open"))
}

async fn disk() -> (Vec<Fact>, String) {
    let read = || tokio::task::spawn_blocking(crate::procs::snapshot);
    let (Ok(a), t) = (read().await, std::time::Instant::now()) else { return (vec![], "nothing to read".into()) };
    tokio::time::sleep(Duration::from_secs(5)).await;
    let Ok(b) = read().await else { return (vec![], "nothing to read".into()) };
    let took = t.elapsed().as_secs_f64();
    let mut by: HashMap<String, (f64, f64)> = HashMap::new();
    for (pid, p) in &b {
        // the same process both times: a reused number would show another's total
        let (Some(now), Some(then)) = (p.disk, a.get(pid).filter(|q| q.started == p.started).and_then(|q| q.disk)) else { continue };
        let e = by.entry(basename(&p.comm).to_string()).or_default();
        e.0 += now.0.saturating_sub(then.0) as f64 / took;
        e.1 += now.1.saturating_sub(then.1) as f64 / took;
    }
    let mut top: Vec<(String, (f64, f64))> = by.into_iter().filter(|x| x.1.0 + x.1.1 >= 10_000.0).collect();
    top.sort_by(|a, b| (b.1.0 + b.1.1).total_cmp(&(a.1.0 + a.1.1)));
    let rest = "measured for 5 seconds; macOS doesn't show what its own processes write";
    let Some(first) = top.first() else { return (vec![Fact::new("mac", "disk use", "Disk", format!("none of your own programs read or wrote anything worth noting, {rest}"))], "quiet".into()) };
    let found = format!("{} {}", first.0, rate(first.1.0 + first.1.1));
    (top.iter().take(5).map(|(n, (r, w))| { let mut f = Fact::new("mac", "disk use", n, format!("{} in all, reads {}, writes {}, {rest}", rate(r + w), rate(*r), rate(*w)));
        f.bars = vec![bar("net", r + w, rate(r + w), &format!("reads {}, writes {}", rate(*r), rate(*w)))]; f.show = to("home", "disk"); f }).collect(), clean(&found, 60))
}

/// Memory pressure as macOS itself judges it: "81% used" says little, as macOS fills memory on purpose
pub async fn memory(c: &Ctx) -> (Vec<Fact>, String) {
    if c.demo { return (vec![], "the sample data has none".into()); }
    let vm = || run("/usr/bin/vm_stat", &[], secs(3));
    let sys = ["-n", "kern.memorystatus_vm_pressure_level", "vm.swapusage", "hw.pagesize"];
    let first = vm().await.stdout;
    let (s, _) = tokio::join!(run("/usr/sbin/sysctl", &sys, secs(3)), tokio::time::sleep(Duration::from_millis(700)));
    pressure(&s.stdout, &first, &vm().await.stdout, 0.7)
}
fn pressure(sys: &str, then: &str, now: &str, took: f64) -> (Vec<Fact>, String) {
    let l: Vec<&str> = sys.lines().collect();
    let (Some(level), Some(swap)) = (l.first().and_then(|x| x.trim().parse::<u32>().ok()), l.get(1)) else { return (vec![], "nothing to read".into()) };
    let page = l.get(2).and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(16384.0);
    let word = match level { 1 => "normal", 2 => "high", _ => "critical" };
    let used = swap.split("used = ").nth(1).and_then(|x| x.split('M').next()).and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
    let count = |t: &str, k: &str| t.lines().find_map(|l| l.strip_prefix(k)).and_then(|x| x.trim_start_matches(['"', ':', ' ']).trim_end_matches('.').trim().parse::<f64>().ok()).unwrap_or(0.0);
    let moving = (count(now, "Swapins") + count(now, "Swapouts") - count(then, "Swapins") - count(then, "Swapouts")).max(0.0) * page / took;
    let packed = count(now, "Pages stored in compressor") * page / 1048576.0;
    let mut f = Fact::new("mac", "memory pressure", "Memory pressure", format!("{word}, as macOS judges it; swap holds {} that didn't fit in memory, {}; {} more is compressed", mb(used),
        if moving >= 1e5 { format!("and it is swapping now at {}", rate(moving)) } else { "and nothing is being swapped right now".into() }, mb(packed)));
    f.show = to("home", "mem");
    if level > 1 { f.sev = if level > 2 { "critical" } else { "warning" }; }
    let mut out = vec![f];
    if used >= 512.0 { let mut s = Fact::new("mac", "swap", "Swap", format!("{} moved from memory to the disk", mb(used))); s.bars = vec![bar("mem", used, mb(used), "moved from memory to the disk")]; s.show = to("home", "mem"); out.push(s); }
    (out, if used >= 512.0 { format!("{word}, {} in swap", mb(used)) } else { word.into() })
}

pub async fn heat(c: &Ctx) -> (Vec<Fact>, String) {
    if c.demo { return (vec![], "the sample data has none".into()); }
    let (t, b) = tokio::join!(run("/usr/bin/pmset", &["-g", "therm"], secs(3)), run("/usr/sbin/sysctl", &["-n", "kern.boottime"], secs(3)));
    warm(&t.stdout, &b.stdout, now_ms())
}
fn warm(therm: &str, boot: &str, now: i64) -> (Vec<Fact>, String) {
    let limit = therm.lines().find(|l| l.contains("CPU_Speed_Limit")).and_then(|l| l.split('=').nth(1)).and_then(|x| x.trim().parse::<f64>().ok());
    let (text, found, hot) = match limit { Some(x) if x < 100.0 => (format!("heat is holding the processor at {x:.0}% of its speed"), format!("held at {x:.0}%"), true), _ => ("macOS reports no slowdown from heat".into(), "no slowdown".into(), false) };
    let up = booted(boot).map(|b| dur(now - b));
    let mut f = Fact::new("mac", "heat and uptime", "Heat and uptime", join(vec![text, up.as_ref().map(|u| format!("last restarted {u} ago")).unwrap_or_default()]));
    if hot { f.sev = "warning"; }
    (vec![f], or(&up.map(|u| format!("{found}, up {u}")).unwrap_or_default(), "read"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_checks_on_the_list_run() {
        let l = |w, n: &str| Look { what: w, name: n.into(), pid: None, vague: false };
        assert_eq!(wanted("@@look history Google Chrome; memory; rm -rf /; process; MEMORY; mac; files \"web\"; disk; heat"), [l("history", "Google Chrome"), l("memory", ""), l("files", "web"), l("disk", "")]);
        assert_eq!(wanted("It's Chrome.\n@@do show f1"), []);
        assert_eq!(wanted("@@look process a <facts> | f9\u{202e}b")[0].name, "a facts f9 b", "one plain name, never markup");
    }

    #[test]
    fn two_of_a_name_are_never_mixed_up() {
        let f = |kind: &str, tab: &str, key: &str| { let mut f = Fact::new("agents", kind, "api", "x".into()); f.show = to(tab, key); f };
        let two = [f("agent", "coding", "g:300"), f("server", "servers", "200:")];
        let ask = |n: &str, of: &[Fact]| { let l = aim(wanted(&format!("@@look process {n}")).remove(0), of); (l.name, l.pid, l.vague) };
        assert_eq!(ask("api", &two), ("api".into(), None, true));
        assert_eq!((ask("f1", &two), ask("f2", &two).1, ask("API", &two[..1]).1), (("api".into(), Some(300), false), Some(200), Some(300)));
        assert_eq!(first(&two, "why is my api agent slow")[0].pid, Some(300));
        let mut node = f("server", "servers", "200:");
        (node.name, node.text) = ("node :3001".into(), "Node.js, CPU 2%, in code/api".into());
        let both = [f("agent", "coding", "g:300"), node, f("container", "containers", "c:1")];
        assert_eq!(["why is my api server so slow", "why is my api agent so slow"].map(|q| first(&both, q)[0].pid), [Some(200), Some(300)]);
        assert_eq!((ask("[f2]", &both).1, ask("f3", &both).2), (Some(200), true), "a container isn't the agent that shares its name");
        let g = [json!({ "name": "api", "pid": "200", "pids": ["200", "201"] }), json!({ "name": "api", "pid": "300", "pids": ["300"] })];
        assert_eq!([300, 201, 9].map(|p| by_pid(&g, p).map(|g| g.str_of("pid"))), [Some("300"), Some("200"), None]);
    }

    #[test]
    fn a_name_finds_its_own_group_first() {
        let g = [json!({ "name": "node watcher", "procs": [] }), json!({ "name": "/usr/libexec/fseventsd", "procs": [] }), json!({ "name": "node", "procs": [{ "name": "esbuild" }] })];
        let at = |n: &str| pick(&g, n).map(|x| x["name"].as_str().unwrap().to_string());
        assert_eq!((at("Node").as_deref(), at("fseventsd").as_deref(), at("esbuild").as_deref(), at("node :3000").as_deref(), at("ghost")), (Some("node"), Some("/usr/libexec/fseventsd"), Some("node"), None, None));
        let g = [json!({ "name": "web", "kind": "server", "ports": [3000], "procs": [{ "name": "node" }] }), json!({ "name": "api", "kind": "server", "ports": [3001], "procs": [{ "name": "node" }] }), json!({ "name": "Google Chrome", "kind": "app" })];
        let at = |n: &str| pick(&g, n).map(|x| x.str_of("name").to_string());
        assert_eq!((at("node :3001").as_deref(), at("chrome").as_deref()), (Some("api"), Some("Google Chrome")));
        assert_eq!([at("Google Drive"), at("node :9"), at(" ")], [None, None, None], "never a neighbour's numbers");
    }

    #[test]
    fn full_memory_is_told_from_too_little() {
        let vm = |n: u32| format!("Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages stored in compressor:   655360.\nSwapins:   {n}.\nSwapouts:   10.\n");
        let (f, found) = pressure("1\ntotal = 9216.00M  used = 8223.44M  free = 992.56M  (encrypted)\n16384\n", &vm(100), &vm(100), 0.7);
        assert_eq!(found, "normal, 8.0 GB in swap");
        assert!(f[0].text.contains("nothing is being swapped") && f[0].text.contains("10.0 GB more") && f[0].sev.is_empty(), "{}", f[0].text);
        assert_eq!(f[1].bars[0].str_of("label"), "8.0 GB");
        let (f, found) = pressure("4\ntotal = 0.00M  used = 0.00M  free = 0.00M\n16384", &vm(100), &vm(1100), 0.7);
        assert!(f.len() == 1 && f[0].sev == "critical" && f[0].text.contains("swapping now at 23.4 MB/s") && found == "critical", "{} {found}", f[0].text);
        assert!(pressure("", "", "", 0.7).0.is_empty());
    }

    #[test]
    fn times_and_heat_read_as_macos_prints_them() {
        assert_eq!(["22-04:54:32", "04:54:32", "54:32", "x"].map(etime), [Some(1_918_472_000), Some(17_672_000), Some(3_272_000), None]);
        assert_eq!([(1_600_992_000_000, Some(86_400_000)), (5000, Some(86_400_000)), (5000, None)].map(|(m, s)| ran(m, s)), [86_400_000, 5000, 5000]);
        let boot = "{ sec = 1000, usec = 5 } Thu Jan  1";
        assert_eq!(warm("Note: No thermal warning level has been recorded", boot, 172_800_000 + 1_000_000).1, "no slowdown, up 2 d");
        let (f, _) = warm(" CPU_Speed_Limit \t= 60\n", boot, 172_800_000);
        assert!(f[0].text.starts_with("heat is holding the processor at 60%") && f[0].sev == "warning");
    }

    #[test]
    fn a_trend_says_what_its_line_shows() {
        let g = json!({ "name": "fseventsd", "kind": "system", "pid": "1" });
        let (f, found) = trend(&g, "mem", &[1024.0, 2048.0, 4096.0], "the last 24 h");
        assert_eq!(found, "1.0 GB to 4.0 GB");
        assert!(f[0].text.contains("from 1.0 GB to 4.0 GB") && f[0].trend["points"].as_array().unwrap().len() == 3);
        assert_eq!(trend(&g, "cpu", &[100.0, 104.0], "x").1, "steady at 1.0 cores");
    }
}
