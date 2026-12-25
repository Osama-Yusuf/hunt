//! Jobs on Linux: systemd timers and services, yours and the system's, beside your crontab (../sources/jobs.rs).
//! Only units in ~/.config/systemd/user are ever changed; the rest needs root and is shown as it is.
//! The page speaks launchd's schedule keys (StartInterval, StartCalendarInterval, RunAtLoad, KeepAlive), so a job
//! is a dictionary of those here too, turned into a .service and, when it has a time, a .timer.
//! Every write backs up first, asks systemd whether it can read the result, and puts the old files back if not.
use super::*;
use std::collections::{BTreeSet, BTreeMap};

const SYSTEMCTL: &str = "systemctl";
const PROPS: &str = "Id,Description,LoadState,ActiveState,UnitFileState,FragmentPath,Unit,TimersCalendar,TimersMonotonic,ExecStart,MainPID,ExecMainCode,ExecMainStatus,Restart";
/// Sections of a timer that say when it fires
const WHEN: [&str; 8] = ["OnActiveSec", "OnBootSec", "OnStartupSec", "OnUnitActiveSec", "OnUnitInactiveSec", "OnCalendar", "OnClockChange", "OnTimezoneChange"];

pub fn short_hash(s: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// Whether it exited, without reaping it: see the Mac's in ../sources/jobs.rs
pub(crate) fn exited(pid: i32) -> bool {
    let mut i: libc::siginfo_t = unsafe { std::mem::zeroed() };
    unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut i, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) == 0 && i.si_pid() != 0 }
}

// ── reading what systemd says ────────────────────────────────────────
/// One unit's properties. A key can come up more than once: a timer has a line for each time it names
#[derive(Debug, Default, Clone)]
struct Unit(Vec<(String, String)>);

impl Unit {
    fn all<'a>(&'a self, k: &'a str) -> impl Iterator<Item = &'a str> { self.0.iter().filter(move |x| x.0 == k).map(|x| x.1.as_str()) }
    fn get(&self, k: &str) -> &str { self.0.iter().find(|x| x.0 == k).map_or("", |x| &x.1) }
    fn on(&self) -> bool { matches!(self.get("ActiveState"), "active" | "activating" | "reloading") }
    fn enabled(&self) -> bool { self.get("UnitFileState").starts_with("enabled") }
}

/// `systemctl show`: KEY=value lines, a blank one between units
fn parse_show(out: &str) -> BTreeMap<String, Unit> {
    out.split("\n\n").filter_map(|b| {
        let u = Unit(b.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| PROPS.split(',').any(|p| p == *k)).map(|(k, v)| (k.into(), v.into())).collect());
        Some((u.get("Id").to_string(), u)).filter(|(id, u)| !id.is_empty() && u.get("LoadState") != "masked" && u.get("LoadState") != "not-found")
    }).collect()
}

/// `{ path=/bin/sh ; argv[]=/bin/sh -c x ; ignore_errors=no ; ... }`: what one entry of a list property holds
fn entry<'a>(v: &'a str, key: &str, end: &str) -> Option<&'a str> {
    let rest = &v[v.find(&format!("{key}="))? + key.len() + 1..];
    Some(rest[..rest.find(end).unwrap_or(rest.len())].trim_end_matches(" }"))
}

/// "1d 2h 30min" in seconds, None when it isn't whole ones
fn span(s: &str) -> Option<u64> {
    s.split_whitespace().map(|w| {
        let (n, unit) = w.split_at(w.find(|c: char| !c.is_ascii_digit())?);
        let secs = match unit { "s" => 1, "min" => 60, "h" => 3600, "d" => 86400, "w" => 604_800, "month" => 2_629_800, "y" => 31_557_600, _ => return None };
        n.parse::<u64>().ok()?.checked_mul(secs)
    }).sum::<Option<u64>>().filter(|n| *n > 0)
}

/// One field of a calendar: "*" is Some(None); "1,5", "0/6" and "1..5" are their numbers
fn field(x: &str, lo: u64, hi: u64) -> Option<Option<Vec<u64>>> {
    if x == "*" { return Some(None); }
    let mut out = vec![];
    for part in x.split(',') {
        let (range, step) = match part.split_once('/') { Some((r, s)) => (r, Some(s.parse::<usize>().ok().filter(|s| *s > 0)?)), None => (part, None) };
        let (a, b) = match range.split_once("..") { Some((a, b)) => (a.parse().ok()?, b.parse().ok()?), None if range == "*" => (lo, hi), None => { let a = range.parse().ok()?; (a, if step.is_some() { hi } else { a }) } };
        if a < lo || b > hi || a > b { return None; }
        out.extend((a..=b).step_by(step.unwrap_or(1)));
    }
    out.sort();
    out.dedup();
    Some(Some(out))
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// "Mon..Fri" as launchd's day numbers, Sunday 0
fn weekdays(x: &str) -> Option<Vec<u64>> {
    let day = |d: &str| DAYS.iter().position(|n| *n == d);
    let mut out = vec![];
    for part in x.split(',') {
        let (a, b) = part.split_once("..").unwrap_or((part, part));
        let (a, b) = (day(a)?, day(b)?);
        out.extend((0..7).map(|i| (a + i) % 7).take((b + 7 - a) % 7 + 1).map(|d| d as u64));
    }
    out.sort();
    out.dedup();
    Some(out)
}

/// systemd's normal form of a calendar ("Mon *-*-* 09:00:00") as the page's: `interval` when it's an even step
/// through the hour, else `calendar` dictionaries. None for what those can't say (seconds, a year, a time zone)
fn calendar(spec: &str) -> Option<Value> {
    let mut f: Vec<&str> = spec.split_whitespace().collect();
    let wd = if f.first()?.starts_with(|c: char| c.is_ascii_alphabetic()) { Some(weekdays(f.remove(0))?) } else { None };
    let [date, time] = f[..] else { return None };
    let (d, t): (Vec<&str>, Vec<&str>) = (date.split('-').collect(), time.split(':').collect());
    let (&[y, mo, day], &[h, mi, s]) = (&d[..], &t[..]) else { return None };
    if y != "*" || s.trim_start_matches('0') != "" { return None; }
    let (mo, day, h, mi) = (field(mo, 1, 12)?, field(day, 1, 31)?, field(h, 0, 23)?, field(mi, 0, 59)?);
    if wd.is_none() && mo.is_none() && day.is_none() && h.is_none() {
        let mins = mi.clone().unwrap_or_else(|| (0..60).collect());
        let step = 60 / mins.len().max(1);
        if (mi.is_none() || mins.len() > 1) && 60 % mins.len() == 0 && mins.iter().enumerate().all(|(i, m)| *m == (i * step) as u64) { return Some(json!({ "interval": step * 60 })); }
    }
    let mut out = vec![serde_json::Map::new()];
    for (key, list) in [("Weekday", wd), ("Month", mo), ("Day", day), ("Hour", h), ("Minute", mi)] {
        let Some(list) = list else { continue };
        if out.len() * list.len() > 64 { return None; }
        out = out.into_iter().flat_map(|c| list.iter().map(move |n| { let mut c = c.clone(); c.insert(key.into(), json!(n)); c })).collect();
    }
    Some(json!({ "calendar": out }))
}

/// When a job runs, in the page's words: interval, calendar, runAtLoad, keepAlive, and `on` for the rest as systemd says it
fn schedule(timer: Option<&Unit>, service: &Unit) -> Value {
    let mut s = json!({});
    let Some(t) = timer else {
        if service.enabled() { s["runAtLoad"] = json!(true); }
        match service.get("Restart") { "always" => s["keepAlive"] = json!(true), "" | "no" => {}, r => s["keepAlive"] = json!({ "Restart": r }) }
        return s;
    };
    let (mut cal, mut other) = (vec![], vec![]);
    let mut specs: Vec<&str> = t.all("TimersCalendar").filter_map(|v| entry(v, "OnCalendar", " ; ")).collect();
    specs.reverse(); // systemd shows the last line of the file first
    for spec in &specs {
        match calendar(spec) {
            Some(c) if c["interval"].is_number() && specs.len() == 1 => s["interval"] = c["interval"].clone(),
            Some(c) if c["calendar"].is_array() => cal.extend(c["calendar"].as_array().unwrap().clone()),
            _ => other.push(spec.to_string()),
        }
    }
    let mono: Vec<(&str, &str)> = t.all("TimersMonotonic").filter_map(|v| v.trim_start_matches("{ ").split(" ; ").next()?.split_once('=')).collect();
    for (k, v) in &mono {
        match (*k, span(v)) {
            ("OnUnitActiveUSec", Some(n)) if s["interval"].is_null() => s["interval"] = json!(n),
            // the first run of a repeating one
            ("OnActiveUSec" | "OnBootUSec" | "OnStartupUSec", _) if mono.iter().any(|m| m.0 == "OnUnitActiveUSec" || m.0 == "OnUnitInactiveUSec") => {}
            ("OnActiveUSec", _) => other.push(format!("{v} after it's enabled")),
            ("OnBootUSec", _) => other.push(format!("{v} after startup")),
            ("OnStartupUSec", _) => other.push(format!("{v} after login")),
            ("OnUnitInactiveUSec", _) => other.push(format!("{v} after it last ended")),
            _ => other.push(format!("every {v}")),
        }
    }
    match cal.len() { 0 => {}, 1 => s["calendar"] = cal[0].clone(), _ => s["calendar"] = json!(cal) }
    if !other.is_empty() { s["on"] = json!(other.join(", ")); }
    if service.enabled() { s["runAtLoad"] = json!(true); }
    s
}

// ── unit files ───────────────────────────────────────────────────────
/// Text as one word of a unit file. `$` means a variable only in commands
fn word(s: &str, command: bool) -> String {
    let s = s.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    format!("\"{}\"", if command { s.replace('$', "$$") } else { s })
}

/// The words of a value, as systemd splits them. None when one holds a specifier or a variable, which only
/// systemd can fill in
fn words(s: &str, command: bool) -> Option<Vec<String>> {
    let (mut out, mut it) = (vec![], s.chars().peekable());
    loop {
        while it.peek().is_some_and(|c| c.is_whitespace()) { it.next(); }
        if it.peek().is_none() { return Some(out); }
        let (mut w, mut q) = (String::new(), None);
        while let Some(c) = it.next() {
            match c {
                '"' | '\'' if q == Some(c) => q = None,
                '"' | '\'' if q.is_none() => q = Some(c),
                '\\' => w.push(match it.next()? { c @ ('\\' | '"' | '\'') => c, 'n' => '\n', 't' => '\t', 's' => ' ', _ => return None }),
                '%' => { if it.next() != Some('%') { return None; } w.push('%'); }
                '$' if command => { if it.next() != Some('$') { return None; } w.push('$'); }
                c if c.is_whitespace() && q.is_none() => break,
                c => w.push(c),
            }
        }
        if q.is_some() { return None; }
        out.push(w);
    }
}

/// A path that is a whole value: no quotes there, but specifiers
fn whole(s: &str) -> Option<String> { let t = s.replace("%%", "\0"); (!t.contains('%')).then(|| t.replace('\0', "%")) }

/// A unit file by its lines, so an edit leaves every other one as it was
#[derive(Clone, Debug, PartialEq)]
struct File(Vec<String>);

impl File {
    fn new(text: &str) -> File { File(text.lines().map(String::from).collect()) }
    fn text(&self) -> String { format!("{}\n", self.0.join("\n")) }

    /// (first line, line after the last) of a section's body
    fn section(&self, name: &str) -> Option<(usize, usize)> {
        let at = self.0.iter().position(|l| l.trim() == format!("[{name}]"))? + 1;
        Some((at, self.0[at..].iter().position(|l| l.trim_start().starts_with('[')).map_or(self.0.len(), |n| at + n)))
    }

    /// (key, value, first line, line after it) for each setting. One that ends in \ goes on in the next line
    fn settings(&self, section: &str) -> Vec<(String, String, usize, usize)> {
        let Some((mut i, end)) = self.section(section) else { return vec![] };
        let mut out = vec![];
        while i < end {
            let from = i;
            i += 1;
            let l = self.0[from].trim_start();
            if l.is_empty() || l.starts_with(['#', ';']) { continue; }
            let mut v = l.to_string();
            while v.ends_with('\\') && i < end { v.pop(); v = format!("{v} {}", self.0[i].trim_start()); i += 1; }
            if let Some((k, x)) = v.split_once('=') { out.push((k.trim().to_string(), x.trim().to_string(), from, i)); }
        }
        out
    }

    /// Every value of a key; an empty one takes back those before it
    fn all(&self, section: &str, key: &str) -> Vec<String> {
        self.settings(section).into_iter().filter(|s| s.0 == key).fold(vec![], |mut a, s| { if s.1.is_empty() { a.clear() } else { a.push(s.1) } a })
    }
    fn get(&self, section: &str, key: &str) -> Option<String> { self.all(section, key).pop() }

    /// A key with these values and no others, where it was or at the end of its section
    fn set(&mut self, section: &str, key: &str, values: &[String]) {
        let old: Vec<_> = self.settings(section).into_iter().filter(|s| s.0 == key).collect();
        let at = old.first().map(|s| s.2);
        for s in old.iter().rev() { self.0.drain(s.2..s.3); }
        if values.is_empty() { return; }
        let at = at.unwrap_or_else(|| {
            if self.section(section).is_none() { if self.0.last().is_some_and(|l| !l.is_empty()) { self.0.push(String::new()); } self.0.push(format!("[{section}]")); }
            let (from, mut end) = self.section(section).unwrap();
            while end > from && self.0[end - 1].trim().is_empty() { end -= 1; }
            end
        });
        self.0.splice(at..at, values.iter().map(|v| format!("{key}={v}")));
    }
}

/// A .service as the dictionary the form works on. `ProgramArguments` only when Hunt can read them back exactly
fn dict(f: &File) -> serde_json::Map<String, Value> {
    let mut d = serde_json::Map::new();
    let secs = |k: &str| f.get("Service", k).and_then(|v| v.parse::<u64>().ok().or_else(|| span(&v))).unwrap_or(0);
    let exec = f.all("Service", "ExecStart");
    if let [one] = &exec[..] {
        if let Some(mut a) = words(one, true).filter(|a| a.first().is_some_and(|p| p.starts_with('/'))) {
            // the page reads a timeout off the argv the Mac writes
            if let (Some((cmd, 0)), t @ 1..) = (sh_cmd(&a.iter().map(|x| json!(x)).collect::<Vec<_>>()), if once(f) { secs("TimeoutStartSec") } else { secs("RuntimeMaxSec") }) {
                a = argv(&cmd, t).as_array().unwrap().iter().filter_map(|x| x.as_str().map(String::from)).collect();
            }
            d.insert("ProgramArguments".into(), json!(a));
        }
    }
    if let Some(p) = f.get("Service", "WorkingDirectory").and_then(|p| whole(&p)) { d.insert("WorkingDirectory".into(), json!(p)); }
    let env: Option<Vec<String>> = f.all("Service", "Environment").iter().map(|e| words(e, false)).collect::<Option<Vec<_>>>().map(|v| v.concat());
    let env: serde_json::Map<String, Value> = env.unwrap_or_default().iter().filter_map(|e| e.split_once('=')).map(|(k, v)| (k.into(), json!(v))).collect();
    if !env.is_empty() { d.insert("EnvironmentVariables".into(), json!(env)); }
    for (k, u) in [("StandardOutPath", "StandardOutput"), ("StandardErrorPath", "StandardError")] {
        let v = f.get("Service", u).unwrap_or_default();
        if let Some(p) = ["append:", "file:", "truncate:"].iter().find_map(|x| v.strip_prefix(x)).and_then(whole) { d.insert(k.into(), json!(p)); }
    }
    d
}

/// Writes what the form changed into the unit, and only that: `was` and `d` are its settings before and after,
/// `keep` and `login` say whether always running and at login were turned on or off
fn put(f: &mut File, was: &serde_json::Map<String, Value>, d: &serde_json::Map<String, Value>, keep: Option<bool>, login: Option<bool>) {
    let changed = |k: &str| was.get(k) != d.get(k);
    let one = |v: Option<String>| v.into_iter().collect::<Vec<_>>();
    let path = |k: &str| d.get(k).and_then(|v| v.as_str()).map(|p| p.replace('%', "%%"));
    let cmd = |d: &serde_json::Map<String, Value>| d.get("ProgramArguments").and_then(|a| a.as_array()).and_then(|a| sh_cmd(a));
    // a one-shot is "starting" for as long as it runs
    let limit = |f: &File| if once(f) { "TimeoutStartSec" } else { "RuntimeMaxSec" };
    let limited = limit(f);
    if let Some(on) = keep {
        let kind = f.get("Service", "Type");
        // systemd restarts any type but a one-shot, and exec is what Hunt made of one
        if on && once(f) { f.set("Service", "Type", &["exec".into()]); } else if !on && kind.as_deref() == Some("exec") { f.set("Service", "Type", &["oneshot".into()]); }
        f.set("Service", "Restart", &one(on.then(|| "always".into())));
        if on && f.get("Service", "RestartSec").is_none() { f.set("Service", "RestartSec", &["10".into()]); }
    }
    if let Some((c, t)) = cmd(d) {
        let old = cmd(was);
        if old.as_ref().is_none_or(|o| o.0 != c) { f.set("Service", "ExecStart", &[format!("/bin/sh -c {}", word(&c, true))]); }
        let (was, now) = (old.map_or(0, |o| o.1), limit(f));
        if was != t || t > 0 && now != limited {
            if was > 0 { f.set("Service", limited, &[]); }
            f.set("Service", now, &one((t > 0).then(|| t.to_string())));
        }
    }
    if changed("WorkingDirectory") { f.set("Service", "WorkingDirectory", &one(path("WorkingDirectory"))); }
    if changed("EnvironmentVariables") {
        let mut env = d.get("EnvironmentVariables").and_then(|e| e.as_object()).cloned().unwrap_or_default();
        // a line whose variables all stay is kept as it was written
        let mut lines: Vec<String> = f.all("Service", "Environment").into_iter().filter(|l| {
            let vars: Vec<(String, String)> = words(l, false).unwrap_or_default().iter().filter_map(|w| w.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
            let same = vars.iter().all(|(k, v)| env.get(k).is_some_and(|x| x == v));
            if same { for (k, _) in &vars { env.remove(k); } }
            same
        }).collect();
        lines.extend(env.iter().map(|(k, v)| word(&format!("{k}={}", v.as_str().unwrap_or("")), false)));
        f.set("Service", "Environment", &lines);
    }
    for (k, u) in [("StandardOutPath", "StandardOutput"), ("StandardErrorPath", "StandardError")] {
        if changed(k) { f.set("Service", u, &one(path(k).map(|p| format!("append:{p}")))); }
    }
    // what starts it at login; another target it names stays
    let wanted = f.all("Install", "WantedBy");
    match login {
        Some(true) if wanted.is_empty() => f.set("Install", "WantedBy", &["default.target".into()]),
        Some(false) if wanted == ["default.target"] => f.set("Install", "WantedBy", &[]),
        _ => {}
    }
}

fn once(f: &File) -> bool { f.get("Service", "Type").as_deref() == Some("oneshot") }

/// What an edit turns on or off against what the row shows, None for what it leaves: (always running, at login)
fn turned(j: &Value, p: &Value) -> (Option<bool>, Option<bool>) {
    let of = |key: &str, shown: &str| (!p["schedule"].is_null()).then(|| p["schedule"][key] == true).filter(|on| *on != (j["schedule"][shown] == true));
    (of("KeepAlive", "keepAlive"), of("RunAtLoad", "runAtLoad"))
}

/// How its last run ended, which systemd forgets with the rest when a timer is set anew
fn ended(j: &Value) -> Option<String> { j["lastExit"].as_i64().map(|n| if n < 0 { format!("signal {}", -n) } else { format!("exit {n}") }) }

/// One that stays running would keep its new timer from ever starting it
fn stops(old: &Files, new: &Files, keep: Option<bool>) -> bool { old.1.is_none() && !once(&old.0) && (new.1.is_some() || keep == Some(false)) }

/// The timer lines for a schedule, None when it has no time of its own (at login, always running)
fn when(s: &serde_json::Map<String, Value>) -> ApiResult<Option<Vec<(&'static str, String)>>> {
    if let Some(n) = s.get("StartInterval").and_then(|n| n.as_u64()) { return Ok(Some(vec![("OnActiveSec", n.to_string()), ("OnUnitActiveSec", n.to_string())])); }
    let Some(c) = s.get("StartCalendarInterval") else { return Ok(None) };
    let two = |c: &Value, k: &str| c[k].as_u64().map_or("*".to_string(), |n| format!("{n:02}"));
    c.as_array().cloned().unwrap_or_else(|| vec![c.clone()]).iter().map(|c| {
        // launchd takes either of the two, systemd only days that are both
        if !c["Weekday"].is_null() && !c["Day"].is_null() { return Err(ApiErr::bad("That schedule doesn't fit systemd")); }
        let day = c["Weekday"].as_u64().map_or(String::new(), |d| format!("{} ", DAYS[d as usize % 7]));
        Ok(("OnCalendar", format!("{day}*-{}-{} {}:{}:00", two(c, "Month"), two(c, "Day"), two(c, "Hour"), two(c, "Minute"))))
    }).collect::<ApiResult<Vec<_>>>().map(Some)
}

fn timer_file(old: Option<File>, name: &str, when: &[(&str, String)]) -> File {
    let mut f = old.unwrap_or_else(|| File::new(&format!("# Made by Hunt\n[Unit]\nDescription={}\n\n[Timer]\nPersistent=true\nAccuracySec=1s\n\n[Install]\nWantedBy=timers.target", name.replace('%', "%%"))));
    for k in WHEN { f.set("Timer", k, &when.iter().filter(|w| w.0 == k).map(|w| w.1.clone()).collect::<Vec<_>>()); }
    f
}

/// A job's files: the service, and the timer when it has one
type Files = (File, Option<File>);

// ── the source ───────────────────────────────────────────────────────
fn manager(user: bool) -> &'static [&'static str] { if user { &["--user"] } else { &[] } }

async fn ctl(user: bool, args: &[&str]) -> Out {
    run(SYSTEMCTL, &[manager(user), &["--no-pager", "--no-legend", "--plain", "--full"], args].concat(), T).await
}

/// The units one manager knows that are worth a row, None when it doesn't answer (no systemd, no login session)
async fn units(user: bool, own: &Path) -> Option<BTreeMap<String, Unit>> {
    let (files, live) = tokio::join!(ctl(user, &["list-unit-files", "--type=timer,service"]), ctl(user, &["list-units", "--all", "--type=timer,service"]));
    if files.code != 0 || live.code != 0 { return None; }
    let mut want = BTreeSet::new();
    let mut add = |n: &str| { if (n.ends_with(".timer") || n.ends_with(".service")) && !n.contains("@.") && !n.starts_with('-') { want.insert(n.to_string()); } };
    for l in files.stdout.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.get(1).is_some_and(|s| s.starts_with("enabled")) { add(f[0]); }
    }
    for l in live.stdout.lines() {
        let f: Vec<&str> = l.trim_start_matches(['●', '*', '×', ' ']).split_whitespace().collect();
        if f.len() > 3 && f[1] == "loaded" && (f[0].ends_with(".timer") || f[2] == "failed" || matches!(f[3], "running" | "start")) { add(f[0]); }
    }
    if user { for e in std::fs::read_dir(own).into_iter().flatten().flatten() { if !e.path().is_dir() { add(&e.file_name().to_string_lossy()); } } }
    if want.is_empty() { return Some(BTreeMap::new()); }
    let show = async |names: Vec<&str>| {
        let o = ctl(user, &[&["show", "-p", PROPS, "--"], &names[..]].concat()).await;
        (!o.stdout.is_empty()).then(|| parse_show(&o.stdout))
    };
    let mut all = show(want.iter().map(String::as_str).collect()).await?;
    let more: BTreeSet<String> = all.values().map(|u| u.get("Unit").to_string()).filter(|u| u.ends_with(".service") && !all.contains_key(u)).collect();
    if !more.is_empty() { all.extend(show(more.iter().map(String::as_str).collect()).await.unwrap_or_default()); }
    Some(all)
}

/// A timer with the service it starts is one job; so is a service no timer starts
fn rows(all: &BTreeMap<String, Unit>, user: bool, own: &Path) -> Vec<Value> {
    let none = Unit::default();
    let timed: BTreeSet<&str> = all.values().map(|u| u.get("Unit")).filter(|u| !u.is_empty()).collect();
    all.iter().filter(|(n, _)| !timed.contains(n.as_str())).filter_map(|(name, u)| {
        let (label, kind) = name.rsplit_once('.')?;
        let (timer, service) = if kind == "timer" { (Some(u), all.get(u.get("Unit")).unwrap_or(&none)) } else { (None, u) };
        let path = u.get("FragmentPath");
        let mine = user && Path::new(path).parent().is_some_and(|p| p == own || p.canonicalize().is_ok_and(|p| own.canonicalize().is_ok_and(|o| p == o)));
        let program = service.all("ExecStart").filter_map(|v| entry(v, "argv[]", " ; ignore_errors=")).collect::<Vec<_>>().join("; ");
        let pid = service.get("MainPID").parse::<i64>().ok().filter(|p| *p > 0);
        let status = service.get("ExecMainStatus").parse::<i64>().ok();
        // CLD_EXITED, or a signal
        let last = match service.get("ExecMainCode") { _ if pid.is_some() => None, "1" => status, "2" | "3" => status.map(|s| -s), _ => None };
        let words = label_words(label).0;
        let said = Some(u.get("Description")).filter(|d| !d.is_empty() && *d != name.as_str()).unwrap_or(&words);
        let mut j = json!({
            "id": short_hash(&format!("systemd:{user}:{name}")), "kind": "systemd", "scope": if mine { "user" } else if user { "system-agent" } else { "daemon" },
            "label": label, "name": said, "path": if path.is_empty() { Value::Null } else { json!(path) }, "program": program, "args": null, "hasProgram": false,
            "schedule": schedule(timer, service), "loaded": if timer.is_some() { u.on() } else { u.on() || u.enabled() }, "pid": pid, "lastExit": last,
            "stdout": null, "stderr": null, "cwd": null, "env": null, "user": user,
            "timer": timer.map(|_| name), "service": if timer.is_some() { u.get("Unit") } else { name },
        });
        if mine {
            j["origin"] = json!(if label.starts_with("dev.hunt.") { "Hunt" } else { "You" });
            if let Ok(t) = std::fs::read_to_string(own.join(j["service"].as_str().unwrap_or(""))) {
                let f = File::new(&t);
                let d = dict(&f);
                // off: what turning it on again would bring back. A timer's is kept by Hunt: see `at_login_kept`
                if j["loaded"] == false && timer.is_none() && !f.all("Install", "WantedBy").is_empty() { j["schedule"]["runAtLoad"] = json!(true); }
                for (k, from) in [("args", "ProgramArguments"), ("cwd", "WorkingDirectory"), ("env", "EnvironmentVariables"), ("stdout", "StandardOutPath"), ("stderr", "StandardErrorPath")] { j[k] = d.get(from).cloned().unwrap_or(Value::Null); }
                if let Some((c, _)) = j["args"].as_array().and_then(|a| sh_cmd(a)) { j["program"] = json!(c); }
            }
        }
        Some(j)
    }).collect()
}

/// /etc/crontab and /etc/cron.d: the same lines as yours, with the user they run as after the time
fn system_cron(file: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let path = file.to_string_lossy();
    text.lines().enumerate().filter_map(|(i, l)| {
        let mut j = cron_row(i, l).filter(|_| cron_off(l.trim()).is_none())?;
        let (user, cmd) = j["program"].as_str()?.split_once(char::is_whitespace)?;
        let cmd = cmd.trim().to_string();
        j["origin"] = json!(user);
        for k in ["label", "name", "program"] { j[k] = json!(cmd); }
        (j["kind"], j["scope"], j["path"], j["loaded"], j["cronFile"]) = (json!("systemd"), json!("daemon"), json!(path), json!(true), json!(true));
        j["id"] = json!(short_hash(&format!("{path}:{i}:{l}")));
        Some(j)
    }).collect()
}

/// Lines of a crontab while no cron runs: still on, but nothing starts them
fn idle(jobs: &mut [Value]) { for j in jobs { if j["kind"] == "cron" || j["cronFile"] == true { j["idle"] = json!(true); } } }

/// BusyBox's words for a user who has no crontab yet (Alpine)
pub(super) fn no_crontab(stderr: &str) -> bool { let s = stderr.trim(); s.starts_with("crontab: can't open '") && s.ends_with("': No such file or directory") }

impl Jobs {
    fn own(&self) -> PathBuf { self.home.join(".config/systemd/user") }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { let mut jobs = c.demo_data.get("jobs")["jobs"].as_array().cloned().unwrap_or_default(); for j in &mut jobs { if j["kind"] == "launchd" { j["kind"] = json!("systemd"); } } *self.last.lock().unwrap() = jobs.clone(); return Ok(json!({ "jobs": jobs, "schedulers": ["systemd", "cron"] })); }
        let own = self.own();
        let (mine, system, cron) = tokio::join!(units(true, &own), units(false, &own), run(CRONTAB, &["-l"], T));
        // a crontab nothing reads would be a job that never runs. systemd-cron has timers in place of a daemon
        let daemon = c.table().values().any(|p| matches!(p.name.as_str(), "cron" | "crond" | "fcron"))
            || system.as_ref().is_some_and(|s| s.keys().any(|n| n.starts_with("cron-") && n.ends_with(".timer")));
        let mut schedulers = vec![];
        if mine.is_some() { schedulers.push("systemd"); }
        if daemon && Path::new(CRONTAB).is_file() { schedulers.push("cron"); }
        let jobs = crate::util::aside(|| {
            let mut jobs = rows(&mine.unwrap_or_default(), true, &own);
            for j in &mut jobs { if j["loaded"] == false && !j["timer"].is_null() && self.at_login_kept(&c.data, j["label"].as_str().unwrap_or("")).exists() { j["schedule"]["runAtLoad"] = json!(true); } }
            if cron.code == 0 { jobs.extend(parse_crontab(&cron.stdout)); }
            jobs.extend(rows(&system.unwrap_or_default(), false, &own));
            let mut files: Vec<PathBuf> = std::fs::read_dir("/etc/cron.d").into_iter().flatten().flatten().map(|e| e.path())
                .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)))).collect(); // cron skips the rest
            files.sort();
            for f in std::iter::once(PathBuf::from("/etc/crontab")).chain(files) { jobs.extend(system_cron(&f)); }
            if !daemon { idle(&mut jobs); }
            jobs
        });
        *self.last.lock().unwrap() = jobs.clone();
        Ok(json!({ "jobs": jobs, "schedulers": schedulers }))
    }

    /// What systemd says about it, and the end of what it wrote: its log file, else the journal
    pub(super) async fn detail(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        if j["kind"] != "systemd" { return Ok(json!({})); }
        if c.demo { return Ok(json!({ "print": "", "stdout": "", "stderr": "" })); }
        let file = |k: &str| j[k].as_str().map(String::from);
        let read = |p: String| tokio::task::spawn_blocking(move || match std::fs::metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "Not written yet".to_string(),
            // a pipe or device would block or never end
            m if !m.as_ref().is_ok_and(|m| m.is_file()) => format!("{p} is not a regular file"),
            _ => crate::server::tail(&p, 8192).map(|t| t.1).unwrap_or_else(|e| format!("Can't read {p}: {e}")),
        });
        if j["cronFile"] == true { return Ok(json!({ "print": read(file("path").unwrap_or_default()).await.unwrap_or_default(), "stdout": "cron keeps no output of its own", "stderr": "" })); }
        let user = j["user"] == true;
        let service = j["service"].as_str().unwrap_or("");
        let names: Vec<&str> = j["timer"].as_str().into_iter().chain([service]).collect();
        let status = ctl(user, &[&["status", "--lines=0", "--"], &names[..]].concat()).await;
        let stdout = match file("stdout") { Some(p) => read(p).await.unwrap_or_default(), None => {
            let unit = format!("--unit={service}");
            let o = run("journalctl", &[manager(user), &["--no-pager", "--quiet", "--lines=100", "--output=short-iso", &unit]].concat(), T).await;
            if !o.stdout.trim().is_empty() { o.stdout } else if o.code != 0 { format!("Hunt couldn't read the journal: {}", o.stderr.trim()) }
                else if user { "Nothing in the journal".into() } else { "Nothing in the journal that you may read. System logs are for root and the systemd-journal group".into() }
        } };
        let stderr = match file("stderr") { Some(p) => read(p).await.unwrap_or_default(), None => String::new() };
        Ok(json!({ "print": if status.stdout.trim().is_empty() { status.stderr } else { status.stdout }, "stdout": stdout, "stderr": stderr }))
    }

    /// The unit's folder, in the file manager
    pub(super) async fn reveal(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let path = self.job(p)?["path"].as_str().map(String::from).ok_or_else(|| ApiErr::bad("No file for this job"))?;
        if c.demo { return Err(ApiErr::bad("Not in the demo")); }
        if !Path::new(&path).exists() { return Err(ApiErr::gone("It's gone")); }
        open(crate::util::dirname(&path)).await
    }

    pub(super) async fn open_log(&self, p: &Value) -> ApiResult<Value> {
        let j = self.job(p)?;
        open(j["stdout"].as_str().filter(|l| Path::new(l).is_file()).ok_or_else(|| ApiErr::gone("No log written yet"))?).await
    }

    /// Paths are typed here, with completion
    pub(super) async fn pick(&self, _: &Value) -> ApiResult<Value> { Err(super::super::unknown()) }

    // ── changes ──
    /// A row Hunt may change: its label and where its files are
    pub(super) fn own_unit(&self, j: &Value) -> ApiResult<(String, PathBuf)> {
        let label = j["label"].as_str().unwrap_or("");
        if j["kind"] != "systemd" || j["scope"] != "user" { return Err(ApiErr::new(403, "Hunt only changes your own units, in ~/.config/systemd/user")); }
        if !valid_label(label) || !label.starts_with(|c: char| c.is_ascii_alphanumeric()) { return Err(ApiErr::bad("That name has characters Hunt won't pass to systemctl")); }
        Ok((label.into(), PathBuf::from(j["path"].as_str().unwrap_or(""))))
    }

    fn user(&self, args: &[&str]) -> ApiResult<Out> {
        let o = (self.runner)(SYSTEMCTL, &[&["--user", "--no-pager"], args].concat(), None);
        checked(SYSTEMCTL, args, o)
    }

    fn not_a_link(&self, name: &str) -> ApiResult<()> {
        let p = self.own().join(name);
        if p.is_symlink() { Err(ApiErr::new(403, format!("{} is a link. Change what it points to", p.display()))) } else { Ok(()) }
    }

    /// `systemctl disable` takes every link to a unit away. One made by hand, with no [Install] to make it again
    /// from, would be gone for good
    fn not_hand_linked(&self, name: &str, f: &File) -> ApiResult<()> {
        if f.section("Install").is_none() && self.state(name)?.enabled() { return Err(ApiErr::bad(format!("{name} is turned on by a link made by hand, and has no [Install] section to make it again. Hunt leaves it as it is"))); }
        Ok(())
    }

    fn state(&self, name: &str) -> ApiResult<Unit> { Ok(parse_show(&self.user(&["show", "-p", PROPS, "--", name])?.stdout).into_values().next().unwrap_or_default()) }

    /// The files of a job, by label. Both are plain files right in your folder: a link's target may be a package's
    /// or a dotfiles repo's, and a job whose service is somewhere else isn't yours to rewrite
    fn files(&self, j: &Value) -> ApiResult<Files> {
        let (label, _) = self.own_unit(j)?;
        if j["service"] != json!(format!("{label}.service")) { return Err(ApiErr::bad(format!("This timer starts {}, so Hunt can't edit it", j["service"].as_str().unwrap_or("another unit")))); }
        let read = |ext: &str| {
            let p = self.own().join(format!("{label}.{ext}"));
            self.not_a_link(&format!("{label}.{ext}"))?;
            if p.with_extension(format!("{ext}.d")).exists() { return Err(ApiErr::bad("This job has drop-in files (systemctl --user edit), so Hunt can't edit it")); }
            std::fs::read_to_string(&p).map(|t| File::new(&t)).map_err(io)
        };
        Ok((read("service")?, if j["timer"].is_null() { None } else { Some(read("timer")?) }))
    }

    /// Both files on disk and read by systemd. An error means systemd can't use them; they're still there
    fn place(&self, label: &str, (service, timer): &Files) -> ApiResult<()> {
        let dir = self.own();
        std::fs::create_dir_all(&dir).map_err(io)?;
        crate::util::save_whole(&dir.join(format!("{label}.service")), service.text().as_bytes()).map_err(io)?;
        let t = dir.join(format!("{label}.timer"));
        match timer { Some(f) => crate::util::save_whole(&t, f.text().as_bytes()).map_err(io)?, None => gone_ok(std::fs::remove_file(&t))? }
        self.user(&["daemon-reload"])?;
        for name in [Some(format!("{label}.service")), timer.as_ref().map(|_| format!("{label}.timer"))].into_iter().flatten() {
            let o = self.user(&["show", "-p", "LoadState,LoadError", "--", &name])?.stdout;
            if !o.lines().any(|l| l == "LoadState=loaded") { return Err(ApiErr::bad(format!("systemd can't use {name}: {}", o.lines().find_map(|l| l.strip_prefix("LoadError=")).unwrap_or(o.trim())))); }
        }
        Ok(())
    }

    /// Marks a timer job that was turned off here and also ran at login. Its service having an [Install] section
    /// doesn't say so: that can be there and never have been turned on
    fn at_login_kept(&self, data: &Path, label: &str) -> PathBuf { data.join("jobs-login").join(label) }
    fn keep_at_login(&self, data: &Path, label: &str, on: bool) -> ApiResult<()> {
        let p = self.at_login_kept(data, label);
        if !on { return gone_ok(std::fs::remove_file(p)); }
        std::fs::create_dir_all(p.parent().unwrap()).and_then(|_| std::fs::write(p, "")).map_err(io)
    }

    /// On from now. A timer starts counting, and `login` says whether its service starts at login too; what always
    /// runs starts; a one-shot waits for the next login. `mine`: the service is this job's own, not one with another name
    fn on(&self, label: &str, (service, timer): &Files, mine: bool, login: bool) -> ApiResult<()> {
        if let Some(f) = timer {
            self.forget(label, mine)?;
            self.unstamp(label)?;
            return self.count(label, f, mine && login, true);
        }
        if service.all("Install", "WantedBy").is_empty() { return Err(ApiErr::bad("This service has no [Install] section, so nothing would start it")); }
        self.at_login(label, Some(true))?;
        if once(service) { Ok(()) } else { self.start(label) }
    }

    fn at_login(&self, label: &str, login: Option<bool>) -> ApiResult<()> {
        let s = format!("{label}.service");
        match login { Some(true) => self.user(&["enable", "--", &s]).map(|_| ()), Some(false) => { let _ = self.user(&["disable", "--", &s]); Ok(()) } None => Ok(()) }
    }

    fn start(&self, label: &str) -> ApiResult<()> { self.user(&["restart", "--no-block", "--", &format!("{label}.service")]).map(|_| ()) }

    /// Starts a timer `forget` stopped: it waits for its next time from now, whatever ran before
    fn count(&self, label: &str, f: &File, login: bool, enable: bool) -> ApiResult<()> {
        let t = format!("{label}.timer");
        if login { self.at_login(label, Some(true))?; }
        if enable && f.section("Install").is_some() { self.user(&["enable", "--", &t])?; }
        self.user(&["start", "--", &t]).map(|_| ())
    }

    /// Disabled and stopped. systemd won't stop one that isn't there or whose file it couldn't use: neither ever ran
    fn stop_timer(&self, label: &str) -> ApiResult<()> {
        let t = format!("{label}.timer");
        match self.user(&["disable", "--now", "--", &t]) { Err(e) if !self.state(&t).is_ok_and(|u| !u.on()) => Err(e), _ => Ok(()) }
    }

    /// Stops a timer and has systemd forget when it was last started and when its service last ran, which a next time is
    /// counted from. Both stay for as long as the units are in memory, a target that wants one keeps it there and so does
    /// a failure, so both are disabled and the failure is cleared. With any of it left, a time that has passed today
    /// would run the job at once (systemd 255 does, after a stop, a clean and a start)
    fn forget(&self, label: &str, mine: bool) -> ApiResult<()> {
        self.stop_timer(label)?;
        if mine { self.at_login(label, Some(false))?; let _ = self.user(&["reset-failed", "--", &format!("{label}.service")]); }
        Ok(())
    }

    /// The other thing a next time is counted from: the stamp a Persistent timer leaves on disk
    fn unstamp(&self, label: &str) -> ApiResult<()> {
        let t = format!("{label}.timer");
        let Err(e) = self.user(&["clean", "--what=state", "--", &t]) else { return Ok(()) };
        if !self.user(&["show", "-p", "Persistent", "--", &t])?.stdout.contains("Persistent=yes") { return Ok(()); } // it has none
        // before systemd 243 there is no `clean`
        let env = self.user(&["show-environment"])?.stdout;
        let base = env.lines().find_map(|l| l.strip_prefix("XDG_DATA_HOME=")).map_or_else(|| self.home.join(".local/share"), PathBuf::from);
        let gone = if base.is_absolute() { gone_ok(std::fs::remove_file(base.join("systemd/timers").join(format!("stamp-{t}")))) } else { Err(ApiErr::bad("")) };
        gone.map_err(|_| ApiErr::new(500, format!("systemd couldn't forget when this job last ran, so a new time might run it at once: {}", e.msg)))
    }

    /// Off, and stopped if it was running. Turned on again in a month, it waits for its next time
    fn off(&self, label: &str, timer: bool, mine: bool) -> ApiResult<()> {
        if timer {
            self.stop_timer(label)?;
            let _ = self.unstamp(label); // tried again, and needed, when it's turned on
        }
        if !mine { return Ok(()); }
        self.at_login(label, Some(false))?;
        self.user(&["stop", "--", &format!("{label}.service")]).map(|_| ())
    }

    /// The files a new job or an edit makes. `j` and `now`: its row and its files as they are
    fn built(&self, label: &str, cmd: Option<&str>, p: &Value, j: &Value, now: Option<&Files>) -> ApiResult<(Files, Option<PathBuf>)> {
        let (mut service, timer) = now.cloned().unwrap_or_else(|| (File::new(&format!("# Made by Hunt\n[Unit]\nDescription={}\n\n[Service]\nType=oneshot", label_name(label).replace('%', "%%"))), None));
        let was = dict(&service);
        let mut d = was.clone();
        let timeout = p["advanced"]["timeout"].as_u64();
        if cmd.is_some() || timeout.is_some() {
            let old = was.get("ProgramArguments").and_then(|a| a.as_array()).and_then(|a| sh_cmd(a));
            if now.is_some() && old.is_none() { return Err(ApiErr::bad("Only a job running /bin/sh -c can have its command edited here")); }
            let (c, t) = old.unwrap_or_default();
            d.insert("ProgramArguments".into(), argv(cmd.unwrap_or(&c), timeout.unwrap_or(t)));
        }
        let mkdir = self.advanced(&mut d, &p["advanced"])?;
        // the form shows no variables when one line holds what only systemd can fill in: saving would lose them
        if was.get("EnvironmentVariables") != d.get("EnvironmentVariables") {
            if let Some(l) = service.all("Service", "Environment").iter().find(|l| words(l, false).is_none()) {
                return Err(ApiErr::bad(format!("Hunt can't change this job's variables: only systemd can fill in \u{201c}Environment={l}\u{201d}. Change them in the file itself")));
            }
        }
        let timer = if p["schedule"].is_null() { timer } else {
            let s = launchd_schedule(&p["schedule"]).map_err(|_| ApiErr::bad("That schedule doesn't fit systemd"))?;
            when(&s)?.map(|w| timer_file(timer, &label_name(label), &w))
        };
        let (keep, login) = turned(j, p);
        put(&mut service, &was, &d, keep, login);
        Ok(((service, timer), mkdir))
    }

    /// What create or save would write, for the form's preview
    pub(super) fn preview(&self, p: &Value) -> ApiResult<Value> {
        let j = if p["id"].is_null() { None } else { Some(self.job(p)?) };
        let label = j.as_ref().map_or(&p["label"], |j| &j["label"]).as_str().unwrap_or("").trim();
        let now = j.as_ref().map(|j| self.files(j)).transpose()?;
        let cmd = p["command"].as_str().map(str::trim).filter(|c| !c.is_empty());
        let row = j.as_ref().unwrap_or(&Value::Null);
        let (new, _) = self.built(label, cmd, p, row, now.as_ref())?;
        let mut notes = vec![];
        if let Some(old) = &now {
            let (keep, busy) = (turned(row, p).0, !row["pid"].is_null());
            if busy && stops(old, &new, keep) { notes.push("# Saving stops the one that is running now. It starts again on the new schedule\n".to_string()); }
            else if busy && new != *old && (keep == Some(true) || old.1.is_none() && !once(&old.0)) { notes.push("# Saving stops the one that is running now and starts it again\n".into()); }
            if let (Some(how), true) = (ended(row), row["loaded"] == true && new.1.is_some() && new.1 != old.1) { notes.push(format!("# Saving clears how its last run ended ({how})\n")); }
        }
        let (s, t) = new;
        let part = |ext: &str, f: &File| format!("# ~/.config/systemd/user/{label}.{ext}\n{}", f.text());
        Ok(json!({ "text": notes.into_iter().chain(t.iter().map(|t| part("timer", t))).chain([part("service", &s)]).collect::<Vec<_>>().join("\n") }))
    }

    pub(super) fn create_unit(&self, p: &Value, cmd: &str) -> ApiResult<Value> {
        let label = p["label"].as_str().unwrap_or("").trim();
        if !valid_label(label) || !label.starts_with(|c: char| c.is_ascii_alphanumeric()) { return Err(ApiErr::bad("A label takes letters, digits, dots, dashes and underscores, and starts with a letter or digit")); }
        // a package's unit of that name would be replaced by yours
        for ext in ["service", "timer"] {
            let name = format!("{label}.{ext}");
            let known = self.user(&["show", "-p", "LoadState", "--", &name])?.stdout;
            if self.own().join(&name).symlink_metadata().is_ok() || known.trim() != "LoadState=not-found" { return Err(ApiErr::bad("A job with that label exists")); }
        }
        let (files, mkdir) = self.built(label, Some(cmd), p, &Value::Null, None)?;
        let made = make_dir(mkdir)?;
        if let Err(e) = self.place(label, &files).and_then(|_| self.on(label, &files, true, p["schedule"]["RunAtLoad"] == true)) {
            let _ = self.off(label, files.1.is_some(), true);
            let _ = self.remove(label);
            if let Some(m) = &made { let _ = std::fs::remove_dir_all(m); }
            return Err(e);
        }
        Ok(json!({}))
    }

    fn remove(&self, label: &str) -> ApiResult<()> {
        for ext in ["timer", "service"] { gone_ok(std::fs::remove_file(self.own().join(format!("{label}.{ext}"))))?; }
        self.user(&["daemon-reload"])?;
        for ext in ["timer", "service"] { let _ = self.user(&["reset-failed", "--", &format!("{label}.{ext}")]); }
        Ok(())
    }

    fn keep(&self, data: &Path, label: &str, (service, timer): &Files) -> ApiResult<()> {
        backup(data, &format!("systemd.{label}.service"), service.text().as_bytes())?;
        match timer { Some(t) => backup(data, &format!("systemd.{label}.timer"), t.text().as_bytes()), None => Ok(()) }
    }

    pub(super) fn save_unit(&self, data: &Path, p: &Value, j: &Value) -> ApiResult<Value> {
        let old = self.files(j)?;
        let (label, _) = self.own_unit(j)?;
        let cmd = if p["command"].is_null() { None } else { Some(command(p)?) };
        let (new, mkdir) = self.built(&label, cmd.as_deref(), p, j, Some(&old))?;
        if new == old { return Ok(json!({ "message": "Nothing changed" })); }
        let (keep, login) = turned(j, p);
        let retimed = new.1 != old.1;
        let service = self.state(&format!("{label}.service"))?;
        let was = if old.1.is_some() { self.state(&format!("{label}.timer"))? } else { service.clone() };
        if retimed {
            if let Some(t) = &old.1 { self.not_hand_linked(&format!("{label}.timer"), t)?; }
            self.not_hand_linked(&format!("{label}.service"), &old.0)?;
        }
        self.keep(data, &label, &old)?;
        make_dir(mkdir)?;
        let on = was.on() || old.1.is_none() && was.enabled();
        // a one-shot that is running reads the new file the next time it starts
        let running = old.1.is_none() && was.on() && !once(&old.0);
        // `start`: whether the service itself is started, for one that always runs. `back`: these are the old files again
        let swap = |from: &Files, to: &Files, login: Option<bool>, start: bool, back: bool| {
            // before the files change: systemd reads a new time at once, and can't let go of a timer whose file is gone
            if retimed && from.1.is_some() && (on || to.1.is_none()) { self.stop_timer(&label)?; }
            if on && stops(from, to, keep) { self.user(&["stop", "--", &format!("{label}.service")])?; }
            self.place(&label, to)?;
            if !on { return Ok(()); }
            match to.1.as_ref().filter(|_| retimed) {
                Some(t) => {
                    self.forget(&label, true)?;
                    // the old time with the old stamp is what there was
                    if !back { self.unstamp(&label)?; }
                    self.count(&label, t, login.unwrap_or(service.enabled()), old.1.is_none() || was.enabled())?;
                }
                None => self.at_login(&label, login)?,
            }
            if start { self.start(&label) } else { Ok(()) }
        };
        if let Err(e) = swap(&old, &new, login, keep == Some(true) || running && !stops(&old, &new, keep), false) {
            // at login as it was, not as the form showed it: on the way here it may have been turned off to forget its last run
            let back = swap(&new, &old, Some(service.enabled()), running, true);
            let off = if !was.on() { "" } else { match self.state(was.get("Id")) {
                Ok(u) if matches!(u.get("ActiveState"), "inactive" | "failed") => ". The job is off now",
                Ok(_) => "",
                Err(_) => ". The job may be off now",
            } };
            return Err(match back {
                Ok(()) => ApiErr::new(e.status, format!("Nothing was saved: {}{off}", e.msg)),
                Err(b) => ApiErr::new(500, format!("{}. Putting it back as it was failed too: {}. The old files are in Hunt's jobs-backup folder{off}", e.msg, b.msg)),
            });
        }
        if !on && !p["schedule"].is_null() { self.keep_at_login(data, &label, new.1.is_some() && p["schedule"]["RunAtLoad"] == true)?; }
        Ok(json!({}))
    }

    pub(super) fn toggle_unit(&self, data: &Path, j: &Value, on: bool) -> ApiResult<Value> {
        let (label, _) = self.own_unit(j)?;
        let timer = !j["timer"].is_null();
        for name in [&j["timer"], &j["service"]].into_iter().filter_map(|n| n.as_str()) { self.not_a_link(name)?; }
        // a timer for a service with another name: only the timer is turned on and off
        let mine = j["service"] == json!(format!("{label}.service"));
        let (s, t) = (format!("{label}.service"), format!("{label}.timer"));
        let read = |name: &str| std::fs::read_to_string(self.own().join(name)).map(|t| File::new(&t)).map_err(io);
        let files = (if mine { read(&s)? } else { File::new("") }, if timer { Some(read(&t)?) } else { None });
        if let Some(f) = &files.1 { self.not_hand_linked(&t, f)?; }
        if mine { self.not_hand_linked(&s, &files.0)?; }
        let was = (if mine { self.state(&s)? } else { Unit::default() }, if timer { self.state(&t)? } else { Unit::default() });
        if !on {
            // one that is off already has said so before
            if timer && (was.1.on() || was.1.enabled()) { self.keep_at_login(data, &label, was.0.enabled())?; }
            return self.off(&label, timer, mine).map(|_| json!({}));
        }
        let login = was.0.enabled() || self.at_login_kept(data, &label).exists();
        if let Err(e) = self.on(&label, &files, mine, login) {
            let undo = || -> ApiResult<()> {
                if timer { self.stop_timer(&label)?; }
                if mine {
                    self.at_login(&label, Some(was.0.enabled()))?;
                    if !timer && !was.0.on() { self.user(&["stop", "--", &s])?; }
                }
                if was.1.enabled() { self.user(&["enable", "--", &t])?; }
                if was.1.on() { self.user(&["start", "--", &t])?; }
                Ok(())
            };
            return Err(match undo() {
                Ok(()) => ApiErr::new(e.status, format!("It wasn't turned on: {}", e.msg)),
                Err(b) => ApiErr::new(500, format!("It wasn't turned on: {}. Putting it back as it was failed too: {}", e.msg, b.msg)),
            });
        }
        let cleared = ended(j).filter(|_| timer && mine);
        Ok(cleared.map_or(json!({}), |how| json!({ "message": format!("How its last run ended ({how}) is cleared") })))
    }

    pub(super) fn delete_unit(&self, data: &Path, j: &Value) -> ApiResult<Value> {
        let files = self.files(j)?;
        let (label, _) = self.own_unit(j)?;
        self.keep(data, &label, &files)?;
        self.off(&label, files.1.is_some(), true)?;
        self.keep_at_login(data, &label, false)?;
        self.remove(&label).map(|_| json!({}))
    }

    pub(super) fn run_unit(&self, j: &Value) -> ApiResult<Value> {
        self.own_unit(j)?;
        let service = j["service"].as_str().unwrap_or("");
        let o = self.user(&["show", "-p", PROPS, "--", service])?;
        if parse_show(&o.stdout).get(service).is_some_and(|u| u.on()) { return Err(ApiErr::bad("Already running")); }
        self.user(&["start", "--no-block", "--", service]).map(|_| json!({}))
    }
}

fn gone_ok(r: std::io::Result<()>) -> ApiResult<()> { match r { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(e)), _ => Ok(()) } }

/// Left to run on its own: some desktops' xdg-open stays until what it opened is closed
async fn open(path: &str) -> ApiResult<Value> {
    let mut o = std::process::Command::new("xdg-open").arg(path).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
        .map_err(|e| ApiErr::new(500, format!("Couldn't open it with xdg-open: {e}")))?;
    std::thread::spawn(move || o.wait());
    Ok(json!({}))
}

// ── the folder clean ─────────────────────────────────────────────────
/// The one gate for a folder a clean job empties: inside your downloads folder, ~/.cache or a folder of /tmp that is
/// yours, links resolved first. Nothing else in a home is known to be safe to empty on a schedule
pub fn clean_dir(home: &Path, dir: &str) -> ApiResult<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let refuse = |why: &str| ApiErr::new(403, format!("Hunt won't schedule a clean of that folder: {why}"));
    let dir = dir.trim();
    if dir.is_empty() || dir.contains(['\n', '\r']) { return Err(refuse("pick a folder")); }
    let raw = expand(home, dir);
    if !raw.is_absolute() { return Err(refuse("give a full path")); }
    let real = raw.canonicalize().map_err(|_| refuse("it doesn't exist"))?;
    let meta = std::fs::metadata(&real).map_err(|_| refuse("it can't be read"))?;
    if !meta.is_dir() { return Err(refuse("it isn't a folder")); }
    if meta.uid() != unsafe { libc::getuid() } { return Err(refuse("it belongs to another user")); }
    let home = home.canonicalize().map_err(|_| refuse("your home folder can't be read"))?;
    let tmp = Path::new("/tmp").canonicalize().unwrap_or_else(|_| "/tmp".into());
    if !home.starts_with(&tmp) && real.starts_with(&tmp) { return if real == tmp { Err(refuse("only folders inside /tmp, not /tmp itself")) } else { repo_ok(&real, &tmp).map(|_| real).map_err(refuse) }; }
    // the downloads folder goes by the desktop's own name for it, which follows your language
    let named = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).ok()
        .and_then(|t| t.lines().find_map(|l| Some(home.join(l.trim().strip_prefix("XDG_DOWNLOAD_DIR=\"$HOME/")?.strip_suffix('"')?))));
    let ok = [named.unwrap_or_else(|| home.join("Downloads")), home.join(".cache")];
    if !ok.iter().filter_map(|d| d.canonicalize().ok()).any(|d| d != home && d.starts_with(&home) && real.starts_with(&d)) { return Err(refuse("only your downloads folder, ~/.cache or a folder in /tmp")); }
    repo_ok(&real, &home).map(|_| real).map_err(refuse)
}

/// As the Mac's in ../sources/jobs.rs, for GNU find: two passes, on the folder's own disk, never into a repository
pub(super) fn find_cmd(dir: &Path, days: u64) -> String {
    let (d, keep) = (shq(&dir.to_string_lossy()), r"-mindepth 1 -xdev -type d -exec /usr/bin/test -e {}/.git \; -prune -o");
    format!(r"/usr/bin/find {d} {keep} \( -type f -o -type l \) -ctime +{days} -exec /bin/rm -f {{}} + ; s=$?; /usr/bin/find {d} {keep} -type d -print0 | /usr/bin/sort -rz | /usr/bin/xargs -0 -r /bin/rmdir 2>/dev/null; [ $s -eq 0 ]")
}

/// The first of those passes, printing instead of removing
pub(super) fn dry_args(dir: &str, age: &str) -> Vec<String> {
    [dir, "-mindepth", "1", "-xdev", "-type", "d", "-exec", "/usr/bin/test", "-e", "{}/.git", ";", "-prune", "-o", "(", "-type", "f", "-o", "-type", "l", ")", "-ctime", age, "-print"].map(String::from).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn calendars_read_as_the_page_says_them() {
        let one = |s| calendar(s).unwrap_or(Value::Null);
        assert_eq!(one("*-*-* 09:05:00"), json!({ "calendar": [{ "Hour": 9, "Minute": 5 }] }));
        assert_eq!(one("Mon *-*-* 09:00:00"), json!({ "calendar": [{ "Weekday": 1, "Hour": 9, "Minute": 0 }] }));
        assert_eq!(one("Fri..Sun *-*-* 09:00:00")["calendar"].as_array().unwrap().iter().map(|c| c["Weekday"].as_u64().unwrap()).collect::<Vec<_>>(), [0, 5, 6]);
        assert_eq!(one("*-*-01 00:00:00"), json!({ "calendar": [{ "Day": 1, "Hour": 0, "Minute": 0 }] }));
        assert_eq!(one("*-*-* *:00:00"), json!({ "calendar": [{ "Minute": 0 }] }));
        assert_eq!(one("*-*-* *:00/15:00"), json!({ "interval": 900 }));
        assert_eq!(one("*-*-* 06,18:00:00")["calendar"].as_array().unwrap().len(), 2);
        for s in ["*-*-* *:*:0/10", "2026-*-* 00:00:00", "*-*-* 09:00:00 UTC", "*-*-~01 00:00:00", "nonsense"] { assert!(calendar(s).is_none(), "{s}"); }
    }

    #[test]
    fn a_unit_file_keeps_what_hunt_does_not_change() {
        let text = "# mine\n[Unit]\nDescription=x\n\n[Service]\nExecStart=/bin/sh -c \"a\" \\\n  \nNice=5\nEnvironment=A=1 \"B=two words\"\n\n[Install]\nWantedBy=default.target\n";
        let mut f = File::new(text);
        assert_eq!(f.text(), text);
        assert_eq!(dict(&f)["EnvironmentVariables"], json!({ "A": "1", "B": "two words" }));
        f.set("Service", "ExecStart", &["/bin/true".into()]);
        f.set("Service", "TimeoutStartSec", &["5".into()]);
        f.set("Service", "Environment", &[]);
        assert_eq!(f.text(), "# mine\n[Unit]\nDescription=x\n\n[Service]\nExecStart=/bin/true\nNice=5\nTimeoutStartSec=5\n\n[Install]\nWantedBy=default.target\n");
        // what a shell would trip over comes back as it was typed
        for s in [r#"echo "$HOME/a b" 100% \n 'x' $$"#, "a\\\"b", "date +%F"] { assert_eq!(words(&word(s, true), true).unwrap(), [s]); }
        assert!(words("/bin/echo %h", true).is_none() && words("/bin/echo $X", true).is_none(), "only systemd can fill those in");
    }

    #[test]
    fn a_timer_and_its_service_are_one_row() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("units");
        std::fs::create_dir(&own).unwrap();
        std::fs::write(own.join("b.service"), "[Service]\nType=oneshot\nExecStart=/bin/sh -c \"echo hi\"\nTimeoutStartSec=9\nStandardOutput=append:/tmp/b.log\n").unwrap();
        let o = own.display();
        let all = parse_show(&format!("Id=b.timer\nDescription=Backup\nLoadState=loaded\nActiveState=active\nUnitFileState=enabled\nFragmentPath={o}/b.timer\nUnit=b.service\nTimersCalendar={{ OnCalendar=*-*-* 02:00:00 ; next_elapse=Fri 2026-01-02 02:00:00 UTC }}\n\n\
            Id=b.service\nLoadState=loaded\nActiveState=inactive\nUnitFileState=static\nFragmentPath={o}/b.service\nMainPID=0\nExecMainCode=1\nExecMainStatus=3\nExecStart={{ path=/bin/sh ; argv[]=/bin/sh -c echo hi ; ignore_errors=no ; start_time=[n/a] }}\n\n\
            Id=ssh.service\nDescription=Shell server\nLoadState=loaded\nActiveState=active\nUnitFileState=enabled\nFragmentPath=/usr/lib/systemd/system/ssh.service\nMainPID=77\nExecMainCode=0\nExecMainStatus=0\nRestart=on-failure\n\n\
            Id=gone.service\nLoadState=not-found\n"));
        let r = rows(&all, true, &own);
        assert_eq!(r.len(), 2);
        assert_eq!((&r[0]["label"], &r[0]["name"], &r[0]["scope"], &r[0]["program"], &r[0]["lastExit"], &r[0]["loaded"], &r[0]["stdout"]), (&json!("b"), &json!("Backup"), &json!("user"), &json!("echo hi"), &json!(3), &json!(true), &json!("/tmp/b.log")));
        assert_eq!((&r[0]["schedule"], &r[0]["args"][3]), (&json!({ "calendar": { "Hour": 2, "Minute": 0 } }), &json!("9")));
        assert_eq!((&r[1]["scope"], &r[1]["pid"], &r[1]["lastExit"], &r[1]["schedule"]["runAtLoad"]), (&json!("system-agent"), &json!(77), &Value::Null, &json!(true)));
        assert_eq!(rows(&all, false, &own)[1]["scope"], "daemon");
    }

    type Calls = Arc<Mutex<Vec<String>>>;

    /// Jobs with a home of its own, and a systemctl that only looks at the files there
    fn fake() -> (tempfile::TempDir, Jobs, PathBuf, Calls) { faulty(Default::default()) }

    /// The same, where a command that starts like one of `fails` does nothing and fails, after "once " only the first time
    fn faulty(fails: Calls) -> (tempfile::TempDir, Jobs, PathBuf, Calls) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let (calls, own) = (Calls::default(), home.join(".config/systemd/user"));
        let c = calls.clone();
        let (active, enabled) = (Mutex::new(HashSet::new()), Mutex::new(HashSet::new()));
        let runner: Runner = Box::new(move |file, args, _| {
            assert_eq!((file, args[0]), (SYSTEMCTL, "--user"), "nothing but your own systemd");
            let (verb, name) = (args[2], args.last().unwrap().to_string());
            if verb != "show" { c.lock().unwrap().push(args[2..].join(" ")); }
            let text = std::fs::read_to_string(own.join(&name));
            let line = args[2..].join(" ");
            let mut f = fails.lock().unwrap();
            let hit = f.iter().position(|f| line.starts_with(f.strip_prefix("once ").unwrap_or(f)));
            if let Some(i) = hit.filter(|i| f[*i].starts_with("once ")) { f.remove(i); }
            if hit.is_some() || verb == "disable" && text.as_ref().map_or(true, |t| args[3] == "--now" && t.contains("BAD")) { return Out { code: 1, stdout: String::new(), stderr: format!("no {line}") }; }
            if verb == "show" && args[4] == "Persistent" { return Out { code: 0, stdout: format!("Persistent={}\n", if text.is_ok_and(|t| t.contains("Persistent=true")) { "yes" } else { "no" }), stderr: String::new() }; }
            let (mut on, mut wanted) = (active.lock().unwrap(), enabled.lock().unwrap());
            match verb { "enable" => { wanted.insert(name.clone()); } "disable" => { wanted.remove(&name); } _ => {} }
            match verb { "restart" | "start" => { on.insert(name.clone()); } "disable" if args[3] == "--now" => { on.remove(&name); } "stop" => { on.remove(&name); } _ => {} }
            let state = match &text { Err(_) => "not-found", Ok(t) if t.contains("BAD") => "bad-setting", Ok(_) => "loaded" };
            Out { code: 0, stdout: if verb == "show" { if args[4] == "LoadState" { format!("LoadState={state}\n") } else { format!("Id={name}\nLoadState={state}\nActiveState={}\nUnitFileState={}\n", if on.contains(&name) { "active" } else { "inactive" }, if wanted.contains(&name) { "enabled" } else { "disabled" }) } } else { String::new() }, stderr: String::new() }
        });
        let data = dir.path().join("data");
        (dir, Jobs { runner, home, ..Default::default() }, data, calls)
    }

    /// The row a scan would give for a job in the fake home
    fn row(j: &Jobs, label: &str) -> Value {
        let timer = j.own().join(format!("{label}.timer")).exists();
        let f = File::new(&std::fs::read_to_string(j.own().join(format!("{label}.service"))).unwrap_or_default());
        let mut s = json!({ "runAtLoad": j.state(&format!("{label}.service")).unwrap().enabled() });
        if !timer { s["keepAlive"] = json!(f.get("Service", "Restart").as_deref() == Some("always")); }
        let r = json!({ "schedule": s, "id": label, "kind": "systemd", "scope": "user", "label": label, "loaded": true, "path": j.own().join(format!("{label}.service")), "service": format!("{label}.service"), "timer": if timer { json!(format!("{label}.timer")) } else { Value::Null } });
        *j.last.lock().unwrap() = vec![r.clone()];
        r
    }

    #[test]
    fn a_job_is_made_changed_and_deleted_with_ten_backups() {
        let (_dir, j, data, calls) = fake();
        let file = |ext: &str| std::fs::read_to_string(j.own().join(format!("dev.hunt.x.{ext}"))).ok();
        let new = json!({ "scheduler": "systemd", "label": "dev.hunt.x", "command": "echo \"$HOME\" 5%", "schedule": { "StartCalendarInterval": { "Weekday": 1, "Hour": 9, "Minute": 0 } }, "advanced": { "timeout": 30, "env": { "A": "b c" }, "log": "~/logs/x.log" } });
        j.create(&data, &new).unwrap();
        assert_eq!(file("service").unwrap(), format!("# Made by Hunt\n[Unit]\nDescription=X\n\n[Service]\nType=oneshot\nExecStart=/bin/sh -c \"echo \\\"$$HOME\\\" 5%%\"\nTimeoutStartSec=30\nEnvironment=\"A=b c\"\nStandardOutput=append:{0}/logs/x.log\nStandardError=append:{0}/logs/x.log\n", j.home.display()));
        assert!(file("timer").unwrap().contains("[Timer]\nPersistent=true\nAccuracySec=1s\nOnCalendar=Mon *-*-* 09:00:00\n"));
        assert!(j.home.join("logs").is_dir());
        assert!(calls.lock().unwrap().iter().any(|c| c == "enable -- dev.hunt.x.timer"));
        assert!(j.create(&data, &new).is_err(), "one label, one job");
        // twelve edits keep the last ten of each file
        for n in 1..=12 {
            row(&j, "dev.hunt.x");
            j.save(&data, &json!({ "id": "dev.hunt.x", "schedule": { "StartInterval": n * 60 } })).unwrap();
        }
        assert!(file("timer").unwrap().contains("OnActiveSec=720\nOnUnitActiveSec=720\n") && !file("timer").unwrap().contains("OnCalendar"));
        assert_eq!(std::fs::read_dir(data.join("jobs-backup")).unwrap().count(), 20);
        // always running: a service of its own, with no timer
        row(&j, "dev.hunt.x");
        j.save(&data, &json!({ "id": "dev.hunt.x", "schedule": { "KeepAlive": true, "RunAtLoad": true } })).unwrap();
        let s = file("service").unwrap();
        assert!(s.contains("Type=exec\n") && s.contains("Restart=always\n") && s.contains("RuntimeMaxSec=30\n") && !s.contains("TimeoutStartSec") && s.contains("[Install]\nWantedBy=default.target\n"), "{s}");
        assert!(file("timer").is_none());
        // the command alone: the schedule stays
        row(&j, "dev.hunt.x");
        j.save(&data, &json!({ "id": "dev.hunt.x", "command": "echo two", "schedule": null })).unwrap();
        assert_eq!(file("service").unwrap(), s.replace("echo \\\"$$HOME\\\" 5%%", "echo two"));
        row(&j, "dev.hunt.x");
        j.delete(&data, &json!({ "id": "dev.hunt.x" })).unwrap();
        assert!(file("service").is_none());
    }

    /// A unit written by hand, and its timer turned on
    const MINE: &str = "[Unit]\nDescription=Mine\n\n[Service]\nType=notify\nTimeoutStartSec=300\nEnvironment=PATH=%h/bin:/usr/bin\nEnvironment=LANG=C\nExecStart=/bin/sh -c \"run it\"\n";
    fn by_hand(j: &Jobs, service: &str) -> Value {
        std::fs::create_dir_all(j.own()).unwrap();
        std::fs::write(j.own().join("m.service"), service).unwrap();
        std::fs::write(j.own().join("m.timer"), "[Timer]\n# why\nPersistent=true\nOnCalendar=Mon *-*-* 09:00:00\nRandomizedDelaySec=5\n\n[Install]\nWantedBy=timers.target\n").unwrap();
        j.at_login("m", Some(false)).unwrap();
        let r = row(j, "m");
        j.toggle(&j.home, &json!({ "id": "m", "enable": true })).unwrap();
        r
    }

    #[test]
    fn a_save_changes_only_what_was_changed() {
        let (_dir, j, data, calls) = fake();
        let file = |ext: &str| std::fs::read_to_string(j.own().join(format!("m.{ext}"))).unwrap();
        for text in [MINE.to_string(), format!("{MINE}Restart=always\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n")] {
            by_hand(&j, &text);
            let login = text.contains("[Install]");
            if login { j.at_login("m", Some(true)).unwrap(); row(&j, "m"); }
            let mut s = json!({ "StartCalendarInterval": { "Hour": 10, "Minute": 0 } });
            if login { s["RunAtLoad"] = json!(true); }
            j.save(&data, &json!({ "id": "m", "schedule": s })).unwrap();
            assert_eq!(file("service"), text);
            assert_eq!(file("timer"), "[Timer]\n# why\nPersistent=true\nOnCalendar=*-*-* 10:00:00\nRandomizedDelaySec=5\n\n[Install]\nWantedBy=timers.target\n");
        }
        // a variable Hunt can't read: none of them change, and both the preview and the save say which line
        by_hand(&j, MINE);
        let more = json!({ "id": "m", "schedule": null, "advanced": { "env": { "FOO": "1" } } });
        for r in [j.preview(&more), j.save(&data, &more)] { assert!(r.unwrap_err().msg.contains("Environment=PATH=%h/bin:/usr/bin")); }
        assert_eq!(file("service"), MINE);
        // all readable: the lines whose variables stay are left as written, and the limit stays with a new command
        by_hand(&j, &MINE.replace("%h", "/opt").replace("LANG=C", "LANG=C 'B=2 3'"));
        calls.lock().unwrap().clear();
        j.save(&data, &json!({ "id": "m", "schedule": null, "command": "two", "advanced": { "env": { "PATH": "/bin", "LANG": "C", "B": "2 3" } } })).unwrap();
        assert_eq!(file("service"), MINE.replace("Environment=PATH=%h/bin:/usr/bin\nEnvironment=LANG=C\n", "Environment=LANG=C 'B=2 3'\nEnvironment=\"PATH=/bin\"\n").replace("run it", "two"));
        assert_eq!(*calls.lock().unwrap(), ["daemon-reload"], "the timer goes on counting");
    }

    #[test]
    fn a_new_time_is_counted_from_now() {
        let (_dir, j, data, calls) = fake();
        by_hand(&j, MINE);
        calls.lock().unwrap().clear();
        j.save(&data, &json!({ "id": "m", "schedule": { "StartInterval": 60 } })).unwrap();
        let c = calls.lock().unwrap().clone();
        let at = |x: &str| c.iter().rposition(|l| l == x).unwrap_or_else(|| panic!("{x}: {c:?}"));
        assert!(c[0] == "disable --now -- m.timer" && at("clean --what=state -- m.timer") < at("enable -- m.timer") && at("enable -- m.timer") < at("start -- m.timer"), "{c:?}");
        assert!(!c.iter().any(|l| l.contains("start") && l.contains("m.service")), "{c:?}");
    }

    #[test]
    fn one_that_always_ran_is_stopped_for_its_timer() {
        let (_dir, j, data, calls) = fake();
        j.create(&data, &json!({ "scheduler": "systemd", "label": "k", "command": "serve", "schedule": { "KeepAlive": true, "RunAtLoad": true } })).unwrap();
        let daily = json!({ "id": "k", "schedule": { "StartCalendarInterval": { "Hour": 9, "Minute": 0 } } });
        let mut r = row(&j, "k");
        assert!(!j.preview(&daily).unwrap()["text"].as_str().unwrap().contains("stops the one"));
        r["pid"] = json!(7);
        *j.last.lock().unwrap() = vec![r];
        assert!(j.preview(&daily).unwrap()["text"].as_str().unwrap().starts_with("# Saving stops the one that is running now"));
        calls.lock().unwrap().clear();
        j.save(&data, &daily).unwrap();
        let c = calls.lock().unwrap().clone();
        let at = |x: &str| c.iter().position(|l| l == x).unwrap_or_else(|| panic!("{x}: {c:?}"));
        assert!(at("stop -- k.service") < at("start -- k.timer") && !c.iter().any(|l| l.starts_with("restart")), "{c:?}");
        assert!(!std::fs::read_to_string(j.own().join("k.service")).unwrap().contains("Restart=always"));
    }

    #[test]
    fn links_are_never_turned_on_or_off() {
        let (dir, j, data, calls) = fake();
        std::fs::create_dir_all(j.own()).unwrap();
        let theirs = dir.path().join("dotfiles");
        std::fs::create_dir(&theirs).unwrap();
        for (label, linked, ext) in [("a", "a.service", "service"), ("b", "b.timer", "timer"), ("c", "c.service", "timer")] {
            for e in ["service", "timer"] { if e == "service" || ext == "timer" { std::fs::write(j.own().join(format!("{label}.{e}")), "[Service]\nExecStart=/bin/true\n[Install]\nWantedBy=default.target\n").unwrap(); } }
            std::fs::rename(j.own().join(linked), theirs.join(linked)).unwrap();
            std::os::unix::fs::symlink(theirs.join(linked), j.own().join(linked)).unwrap();
            row(&j, label);
            calls.lock().unwrap().clear();
            for on in [true, false] { assert_eq!(j.toggle(&data, &json!({ "id": label, "enable": on })).unwrap_err().status, 403, "{label} {on}"); }
            assert!(j.own().join(linked).is_symlink());
        }
        assert!(calls.lock().unwrap().is_empty());
    }

    fn on(j: &Jobs, name: &str) -> (bool, bool) { let u = j.state(name).unwrap(); (u.on(), u.enabled()) }

    #[test]
    fn a_running_one_shot_is_left_running() {
        let fails = Calls::default();
        let (_dir, j, data, calls) = faulty(fails.clone());
        j.create(&data, &json!({ "scheduler": "systemd", "label": "b", "command": "backup", "schedule": { "RunAtLoad": true } })).unwrap();
        row(&j, "b");
        j.run_now(&data, &json!({ "id": "b" })).unwrap();
        let service = || std::fs::read_to_string(j.own().join("b.service")).unwrap();
        for (what, ok) in [(json!({ "id": "b", "schedule": null, "command": "backup two" }), true), (json!({ "id": "b", "schedule": { "StartInterval": 60 } }), false)] {
            let was = service();
            if !ok { fails.lock().unwrap().push("start -- b.timer".into()); }
            calls.lock().unwrap().clear();
            assert_eq!(j.save(&data, &what).is_ok(), ok);
            assert_eq!(was == service(), !ok);
            assert!(!calls.lock().unwrap().iter().any(|c| c.starts_with("restart") || c.starts_with("stop") || c == "start --no-block -- b.service"), "{:?}", calls.lock().unwrap());
            assert_eq!(on(&j, "b.service"), (true, true));
        }
        // made to run always, it does start again, and the preview says so
        let mut r = row(&j, "b");
        r["pid"] = json!(7);
        *j.last.lock().unwrap() = vec![r];
        let text = |p: Value| j.preview(&p).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text(json!({ "id": "b", "schedule": { "KeepAlive": true, "RunAtLoad": true } })).starts_with("# Saving stops the one that is running now and starts it again"));
        assert!(text(json!({ "id": "b", "schedule": null, "command": "three" })).starts_with("# ~/.config"));
    }

    #[test]
    fn one_too_slow_to_stop_stays_on() {
        let fails = Calls::default();
        let (_dir, j, data, _) = faulty(fails.clone());
        j.create(&data, &json!({ "scheduler": "systemd", "label": "k", "command": "serve", "schedule": { "KeepAlive": true, "RunAtLoad": true } })).unwrap();
        row(&j, "k");
        let was = std::fs::read(j.own().join("k.service")).unwrap();
        let daily = json!({ "id": "k", "schedule": { "StartCalendarInterval": { "Hour": 9, "Minute": 0 } } });
        fails.lock().unwrap().push("stop".into());
        let e = j.save(&data, &daily).unwrap_err().msg;
        assert!(e.starts_with("Nothing was saved") && !e.contains("off now"), "{e}");
        assert_eq!((on(&j, "k.service"), std::fs::read(j.own().join("k.service")).unwrap()), ((true, true), was));
        // it stops, but neither the new files nor the old ones start
        *fails.lock().unwrap() = vec!["start".into(), "restart".into()];
        let e = j.save(&data, &daily).unwrap_err().msg;
        assert!(e.contains("Putting it back") && e.ends_with("The job is off now"), "{e}");
    }

    #[test]
    fn turning_a_timer_on_leaves_login_as_it_is() {
        let (_dir, j, data, _) = fake();
        let toggle = |on: bool| j.toggle(&data, &json!({ "id": "m", "enable": on })).unwrap();
        by_hand(&j, &format!("{MINE}\n[Install]\nWantedBy=default.target\n"));
        assert_eq!((on(&j, "m.timer"), on(&j, "m.service")), ((true, true), (false, false)), "never turned on");
        for login in [false, true, false] {
            j.at_login("m", Some(login)).unwrap();
            toggle(false);
            assert_eq!((on(&j, "m.timer"), on(&j, "m.service")), ((false, false), (false, false)));
            toggle(false); // twice says nothing new
            toggle(true);
            assert_eq!((on(&j, "m.timer"), on(&j, "m.service")), ((true, true), (false, login)));
        }
        // off, and told to start at login as well: that comes with turning it on
        toggle(false);
        row(&j, "m");
        j.save(&data, &json!({ "id": "m", "schedule": { "StartInterval": 60, "RunAtLoad": true } })).unwrap();
        assert_eq!(on(&j, "m.service"), (false, false));
        toggle(true);
        assert_eq!(on(&j, "m.service"), (false, true));
    }

    #[test]
    fn a_link_made_by_hand_stays_when_it_is_turned_on() {
        let (_dir, j, data, calls) = fake();
        by_hand(&j, MINE);
        j.toggle(&data, &json!({ "id": "m", "enable": false })).unwrap();
        j.at_login("m", Some(true)).unwrap(); // enabled, with no [Install]
        calls.lock().unwrap().clear();
        for on in [true, false] { assert!(j.toggle(&data, &json!({ "id": "m", "enable": on })).unwrap_err().msg.contains("link made by hand")); }
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_stamp_that_stays_never_runs_the_job() {
        let fails = Calls::default();
        let (_dir, j, data, calls) = faulty(fails.clone());
        by_hand(&j, MINE);
        fails.lock().unwrap().push("clean".into());
        let stamps = j.home.join(".local/share/systemd/timers");
        let stamp = stamps.join("stamp-m.timer");
        std::fs::create_dir_all(&stamps).unwrap();
        std::fs::write(&stamp, "").unwrap();
        let to = |n: u64| json!({ "id": "m", "schedule": { "StartInterval": n } });
        // no `clean` in this systemd: the file goes by hand
        j.save(&data, &to(60)).unwrap();
        assert!(!stamp.exists() && on(&j, "m.timer").0);
        // that fails too: nothing is saved, and the old time goes on
        std::fs::create_dir(&stamp).unwrap();
        let (was, _) = (std::fs::read(j.own().join("m.timer")).unwrap(), calls.lock().unwrap().clear());
        let e = j.save(&data, &to(90)).unwrap_err().msg;
        assert!(e.starts_with("Nothing was saved: systemd couldn't forget when this job last ran") && !e.contains("off now"), "{e}");
        assert_eq!((std::fs::read(j.own().join("m.timer")).unwrap(), on(&j, "m.timer")), (was, (true, true)));
        // one without a stamp needs none of it
        let t = std::fs::read_to_string(j.own().join("m.timer")).unwrap();
        std::fs::write(j.own().join("m.timer"), t.replace("Persistent=true\n", "")).unwrap();
        j.save(&data, &to(90)).unwrap();
    }

    #[test]
    fn a_failed_save_leaves_the_start_at_login() {
        let fails = Calls::default();
        let (_dir, j, data, _) = faulty(fails.clone());
        j.create(&data, &json!({ "scheduler": "systemd", "label": "b", "command": "backup", "schedule": { "RunAtLoad": true } })).unwrap();
        let was = std::fs::read(j.own().join("b.service")).unwrap();
        // a stamp nothing can take away; then systemd refusing to enable the service, and the timer
        std::fs::create_dir_all(j.home.join(".local/share/systemd/timers/stamp-b.timer")).unwrap();
        for fail in ["clean", "once enable -- b.service", "once enable -- b.timer"] {
            row(&j, "b");
            *fails.lock().unwrap() = vec![fail.into()];
            let e = j.save(&data, &json!({ "id": "b", "schedule": { "StartCalendarInterval": { "Hour": 9, "Minute": 0 }, "RunAtLoad": true } })).unwrap_err().msg;
            assert!(e.starts_with("Nothing was saved"), "{fail}: {e}");
            assert_eq!((on(&j, "b.service").1, std::fs::read(j.own().join("b.service")).unwrap() == was, j.own().join("b.timer").exists()), (true, true, false), "{fail}");
        }
    }

    #[test]
    fn turning_on_is_all_or_nothing() {
        let fails = Calls::default();
        let (_dir, j, data, _) = faulty(fails.clone());
        let toggle = |on: bool| j.toggle(&data, &json!({ "id": "m", "enable": on }));
        by_hand(&j, &format!("{MINE}\n[Install]\nWantedBy=default.target\n"));
        j.at_login("m", Some(true)).unwrap();
        toggle(false).unwrap();
        fails.lock().unwrap().push("start -- m.timer".into());
        assert!(toggle(true).unwrap_err().msg.starts_with("It wasn't turned on"));
        assert_eq!((on(&j, "m.timer"), on(&j, "m.service")), ((false, false), (false, false)));
        fails.lock().unwrap().clear();
        let mut r = row(&j, "m");
        r["lastExit"] = json!(3);
        *j.last.lock().unwrap() = vec![r];
        assert_eq!(toggle(true).unwrap()["message"], "How its last run ended (exit 3) is cleared");
        assert_eq!((on(&j, "m.timer"), on(&j, "m.service")), ((true, true), (false, true)), "and it still knows about login");
        let text = |s: Value| j.preview(&json!({ "id": "m", "schedule": s })).unwrap()["text"].as_str().unwrap().to_string();
        assert!(text(json!({ "StartInterval": 60 })).starts_with("# Saving clears how its last run ended (exit 3)") && text(Value::Null).starts_with("# ~/.config"));
    }

    #[test]
    fn lines_no_cron_reads_are_on_but_idle() {
        let mut jobs = parse_crontab("0 3 * * * a\n#hunt-off# 0 3 * * * b\n");
        idle(&mut jobs);
        assert_eq!(jobs.iter().map(|j| (j["loaded"].clone(), j["idle"].clone())).collect::<Vec<_>>(), [(json!(true), json!(true)), (json!(false), json!(true))]);
        assert!(no_crontab("crontab: can't open 'root': No such file or directory\n") && !no_crontab("crontab: can't change directory to '/var/spool/cron/crontabs': No such file or directory") && !no_crontab("crontab: can't open 'me': Permission denied"));
    }

    #[test]
    fn a_file_systemd_refuses_is_put_back() {
        let (_dir, j, data, _) = fake();
        j.create(&data, &json!({ "scheduler": "systemd", "label": "a", "command": "true", "schedule": { "StartInterval": 60 } })).unwrap();
        let was = (std::fs::read(j.own().join("a.service")).unwrap(), std::fs::read(j.own().join("a.timer")).unwrap());
        row(&j, "a");
        assert!(j.save(&data, &json!({ "id": "a", "command": "BAD", "schedule": { "RunAtLoad": true } })).unwrap_err().msg.starts_with("Nothing was saved"));
        assert_eq!((std::fs::read(j.own().join("a.service")).unwrap(), std::fs::read(j.own().join("a.timer")).unwrap()), was);
        assert!(j.create(&data, &json!({ "scheduler": "systemd", "label": "b", "command": "BAD", "schedule": { "StartInterval": 60 } })).is_err());
        assert!(!j.own().join("b.service").exists() && !j.own().join("b.timer").exists());
        // a timer systemd refuses can't be stopped either: from its label, this one's description has BAD in it
        let s = format!("{MINE}\n[Install]\nWantedBy=default.target\n");
        std::fs::write(j.own().join("oBAD.service"), &s).unwrap();
        j.at_login("oBAD", Some(true)).unwrap();
        row(&j, "oBAD");
        let e = j.save(&data, &json!({ "id": "oBAD", "schedule": { "StartInterval": 60 } })).unwrap_err().msg;
        assert!(e.starts_with("Nothing was saved: systemd can't use oBAD.timer"), "{e}");
        assert_eq!((std::fs::read_to_string(j.own().join("oBAD.service")).unwrap(), j.own().join("oBAD.timer").exists(), on(&j, "oBAD.service").1), (s, false, true));
    }

    #[test]
    fn only_plain_files_of_your_own_are_changed() {
        let (dir, j, data, calls) = fake();
        std::fs::create_dir_all(j.own()).unwrap();
        let theirs = dir.path().join("theirs.service");
        std::fs::write(&theirs, "[Service]\nExecStart=/bin/true\n").unwrap();
        std::os::unix::fs::symlink(&theirs, j.own().join("l.service")).unwrap();
        row(&j, "l");
        for r in [j.save(&data, &json!({ "id": "l", "schedule": { "RunAtLoad": true } })), j.delete(&data, &json!({ "id": "l" }))] { assert_eq!(r.unwrap_err().status, 403); }
        for (k, v) in [("scope", "daemon"), ("scope", "system-agent"), ("label", "--now"), ("label", "a/b")] {
            let mut r = row(&j, "x");
            r[k] = json!(v);
            *j.last.lock().unwrap() = vec![r];
            let id = json!({ "id": "x", "enable": false, "command": "true" });
            for r in [j.save(&data, &id), j.toggle(&data, &id), j.delete(&data, &id), j.run_now(&data, &id), j.bulk(&data, &json!({ "op": "delete", "ids": ["x"] }))] { assert!(r.is_err(), "{k}={v}"); }
        }
        assert!(calls.lock().unwrap().is_empty() && theirs.exists());
    }

    #[test]
    fn a_folder_clean_stays_in_downloads_the_cache_and_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        for d in ["Downloads/old", "Documents", ".cache/x", ".ssh", "Downloads/repo/.git", "T\u{e9}l\u{e9}chargements"] { std::fs::create_dir_all(home.join(d)).unwrap(); }
        std::os::unix::fs::symlink(home.join("Documents"), home.join("Downloads/link")).unwrap();
        for ok in ["~/Downloads", "~/Downloads/old", "~/.cache/x"] { assert!(clean_dir(&home, ok).is_ok(), "{ok}"); }
        for no in ["", "~", "~/", "/", "/usr", "~/Documents", "~/.ssh", "~/Downloads/link", "~/Downloads/../Documents", "~/Downloads/repo", "/tmp", "/etc"] { assert!(clean_dir(&home, no).is_err(), "{no}"); }
        std::fs::create_dir(home.join(".config")).unwrap();
        std::fs::write(home.join(".config/user-dirs.dirs"), "XDG_DOWNLOAD_DIR=\"$HOME/T\u{e9}l\u{e9}chargements\"\n").unwrap();
        assert!(clean_dir(&home, "~/T\u{e9}l\u{e9}chargements").is_ok() && clean_dir(&home, "~/Downloads").is_err());
        std::fs::write(home.join(".config/user-dirs.dirs"), "XDG_DOWNLOAD_DIR=\"$HOME/\"\n").unwrap();
        assert!(clean_dir(&home, "~/Documents").is_err(), "a downloads folder that is the whole home");
    }
}
