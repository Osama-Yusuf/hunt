//! The Jobs tab on Windows: Task Scheduler, through its own COM interface, with nothing spawned.
//! Every task Hunt may read is listed. Only tasks that run as you are changed, never Windows' own
//! under \Microsoft, and each edit or delete first keeps the task's XML in <data>/jobs-backup/.
//!
//! A schedule goes to the page in the Mac's shape (launchd's keys). One that shape can't hold goes as
//! words, and an edit leaves it as it is.
use crate::state::Ctx;
use crate::util::{find_bin, home, ApiErr, ApiResult, Get};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::Mutex;
use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME, VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
use windows::Win32::System::Variant::{VariantTimeToSystemTime, VARIANT};

/// Where new jobs go
const FOLDER: &str = r"\Hunt";
const KEEP: usize = 10;

#[derive(Default)]
pub struct Jobs { last: Mutex<Vec<Value>> }

impl From<windows::core::Error> for ApiErr {
    fn from(e: windows::core::Error) -> Self {
        if e.code().0 as u32 == 0x8007_0005 { return ApiErr::new(403, "Windows didn't allow that: changing this task takes an administrator"); }
        ApiErr::new(500, e.message())
    }
}

/// A property that comes back through a pointer; its empty value when there's none
macro_rules! get { ($o:expr, $m:ident) => {{ let mut v = Default::default(); if unsafe { $o.$m(&mut v) }.is_err() { v = Default::default(); } v }}; }
macro_rules! text { ($o:expr, $m:ident) => {{ let v: BSTR = get!($o, $m); v.to_string() }}; }

/// Who tasks run as when they are yours
struct Me { name: String, domain: String, sid: String }
impl Me {
    fn is(&self, who: &str) -> bool {
        let (domain, name) = who.rsplit_once('\\').unwrap_or(("", who));
        who == self.sid || name.eq_ignore_ascii_case(&self.name) && (domain.is_empty() || domain == "." || domain.eq_ignore_ascii_case(&self.domain))
    }
}

/// Task Scheduler, on a thread that may block
fn scheduler<T>(f: impl FnOnce(&ITaskService, &Me) -> ApiResult<T>) -> ApiResult<T> {
    struct Com(bool);
    impl Drop for Com { fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } } }
    tokio::task::block_in_place(|| {
        let _com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
        let none = VARIANT::default();
        let s: ITaskService = unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }?;
        unsafe { s.Connect(&none, &none, &none, &none) }?;
        let me = Me { name: unsafe { s.ConnectedUser() }?.to_string(), domain: unsafe { s.ConnectedDomain() }?.to_string(), sid: crate::procs::my_sid() };
        f(&s, &me)
    })
}

// ── time ─────────────────────────────────────────────────────────────
/// "2026-01-31T09:05:00", local time, the way Task Scheduler and the page both write it
fn iso(t: &SYSTEMTIME) -> String { format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond) }
fn now(plus: u64) -> SYSTEMTIME {
    let (mut t, mut f) = (unsafe { GetLocalTime() }, FILETIME::default());
    if unsafe { SystemTimeToFileTime(&t, &mut f) }.is_err() { return t; }
    let n = ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) + plus * 10_000_000;
    let _ = unsafe { FileTimeToSystemTime(&FILETIME { dwLowDateTime: n as u32, dwHighDateTime: (n >> 32) as u32 }, &mut t) };
    t
}
/// The next HH:MM. Never one that has passed: a task set to catch up could start as it's saved
fn next(h: u64, m: u64) -> String {
    let t = now(0);
    let t = if (t.wHour as u64, t.wMinute as u64) < (h, m) { t } else { now(86_400) };
    format!("{}T{h:02}:{m:02}:00", &iso(&t)[..10])
}
/// A run time as Task Scheduler gives it; it says 1899 or 1999 when there is none
fn ran(days: windows::core::Result<f64>) -> Option<String> {
    let mut t = SYSTEMTIME::default();
    (unsafe { VariantTimeToSystemTime(days.ok()?, &mut t) } != 0 && t.wYear > 2000).then(|| iso(&t))
}
/// "P1DT2H3M4S" in seconds; None for years and months, which have no one length
fn seconds(d: &str) -> Option<u64> {
    let (mut total, mut n, mut time) = (0, String::new(), false);
    for c in d.strip_prefix('P')?.chars() {
        if c.is_ascii_digit() { n.push(c); continue; }
        if c == 'T' { time = true; continue; }
        let unit = match (c, time) { ('D', _) => 86_400, ('H', true) => 3600, ('M', true) => 60, ('S', true) => 1, _ => return None };
        total += n.parse::<u64>().ok()? * unit;
        n.clear();
    }
    Some(total)
}

// ── command lines ────────────────────────────────────────────────────
/// A program and its arguments as one line, and back. No shell reads it
fn line(program: &str, args: &str) -> String {
    let p = if program.contains(' ') && !program.starts_with('"') { format!("\"{program}\"") } else { program.into() };
    format!("{p} {args}").trim().into()
}
fn split(line: &str) -> (String, String) {
    let l = line.trim();
    let (p, rest) = match l.strip_prefix('"') { Some(q) => q.split_once('"').unwrap_or((q, "")), None => l.split_once(char::is_whitespace).unwrap_or((l, "")) };
    (p.trim().into(), rest.trim().into())
}
/// %NAME% and ~/ filled in
fn expand(p: &str) -> String {
    let mut out = if let Some(r) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) { format!("{}\\{r}", home().display()).replace('/', "\\") } else { p.to_string() };
    for (k, v) in std::env::vars().filter(|(k, _)| !k.is_empty()) {
        let name = format!("%{k}%");
        while let Some(i) = out.to_lowercase().find(&name.to_lowercase()).filter(|_| !v.contains(&name) && out.is_ascii()) { out.replace_range(i..i + name.len(), &v); }
    }
    out
}
/// Where a program is: a full path that exists, or a name found on PATH
fn program(p: &str) -> Option<String> {
    let full = expand(p);
    if full.contains(['\\', '/']) { return Path::new(&full).is_file().then_some(full); }
    let bare = full.rsplit_once('.').filter(|(_, e)| ["exe", "cmd", "bat"].iter().any(|x| e.eq_ignore_ascii_case(x))).map_or(full.as_str(), |(n, _)| n);
    find_bin(bare)
}

// ── reading ──────────────────────────────────────────────────────────
/// A trigger in launchd's keys, or in words
enum When { Keys(Map<String, Value>), Words(String) }

fn when(t: &ITrigger, me: &Me) -> When {
    let start = text!(t, StartBoundary);
    let (h, m) = (start.get(11..13).and_then(|x| x.parse::<u64>().ok()), start.get(14..16).and_then(|x| x.parse::<u64>().ok()));
    // one with an offset keeps to that zone wherever the computer is, so its clock time says which
    let at = format!("{}{}", start.get(11..16).unwrap_or(""), match start.get(19..).filter(|z| !z.is_empty()) { Some("Z") => " UTC".into(), Some(z) => format!(" ({z})"), None => String::new() });
    let rep = unsafe { t.Repetition() }.ok();
    let every = rep.as_ref().and_then(|r| seconds(&text!(r, Interval))).filter(|n| *n > 0);
    let lasts = rep.as_ref().and_then(|r| seconds(&text!(r, Duration))).filter(|n| *n > 0);
    let keys = |k: &str, v: Value| When::Keys([(k.to_string(), v)].into_iter().collect());
    // plain: on, no end, in local time and already begun, so the words the page has for it are the whole truth
    let on: windows::Win32::Foundation::VARIANT_BOOL = get!(t, Enabled);
    let plain = on.as_bool() && text!(t, EndBoundary).is_empty() && (start.is_empty() || start.len() == 19 && start[..10] <= iso(&now(86_400))[..10]);
    let kind: TASK_TRIGGER_TYPE2 = get!(t, Type);
    let more = match every { Some(n) => format!(", then every {} min", n / 60), None => String::new() };
    let off = if on.as_bool() { "" } else { " (off)" };
    let words = |w: String| When::Words(format!("{w}{more}{off}"));
    match kind {
        TASK_TRIGGER_TIME => match every { Some(n) if plain && lasts.is_none() => keys("interval", json!(n)), _ => words(format!("Once on {} at {at}", start.get(..10).unwrap_or("?"))) },
        TASK_TRIGGER_DAILY => {
            let Ok(d) = t.cast::<IDailyTrigger>() else { return words("Daily".into()) };
            let n: i16 = get!(d, DaysInterval);
            let exact = plain && n == 1 && seconds(&text!(d, RandomDelay)).unwrap_or(0) == 0;
            match (h, m, every) {
                (Some(h), Some(m), None) if exact => keys("calendar", json!({ "Hour": h, "Minute": m })),
                (Some(0), Some(m), Some(3600)) if exact && lasts == Some(86_400) => keys("calendar", json!({ "Minute": m })),
                (Some(0), Some(m), Some(e)) if exact && lasts == Some(86_400) && e % 3600 == 0 && 24 % (e / 3600) == 0 =>
                    keys("calendar", (0..86_400 / e).map(|i| json!({ "Hour": i * e / 3600, "Minute": m })).collect()),
                _ => words(if n == 1 { format!("Daily at {at}") } else { format!("Every {n} days at {at}") }),
            }
        }
        TASK_TRIGGER_WEEKLY => {
            let Ok(w) = t.cast::<IWeeklyTrigger>() else { return words("Weekly".into()) };
            let (mask, n): (i16, i16) = (get!(w, DaysOfWeek), get!(w, WeeksInterval));
            let days: Vec<u64> = (0..7).filter(|d| mask >> d & 1 == 1).collect();
            match (h, m) {
                (Some(h), Some(m)) if plain && n == 1 && every.is_none() && !days.is_empty() && seconds(&text!(w, RandomDelay)).unwrap_or(0) == 0 => {
                    let mut all: Vec<Value> = days.iter().map(|d| json!({ "Weekday": d, "Hour": h, "Minute": m })).collect();
                    keys("calendar", if all.len() == 1 { all.remove(0) } else { all.into() })
                }
                _ => words(if n == 1 { format!("Weekly at {at}") } else { format!("Every {n} weeks at {at}") }),
            }
        }
        TASK_TRIGGER_MONTHLY => {
            let Ok(x) = t.cast::<IMonthlyTrigger>() else { return words("Monthly".into()) };
            let (days, months): (i32, i16) = (get!(x, DaysOfMonth), get!(x, MonthsOfYear));
            let last: windows::Win32::Foundation::VARIANT_BOOL = get!(x, RunOnLastDayOfMonth);
            match (h, m) {
                (Some(h), Some(m)) if plain && every.is_none() && days.count_ones() == 1 && months & 0xfff == 0xfff && !last.as_bool() => keys("calendar", json!({ "Day": days.trailing_zeros() + 1, "Hour": h, "Minute": m })),
                _ => words(format!("On days of the month at {at}")),
            }
        }
        TASK_TRIGGER_LOGON => {
            let Ok(l) = t.cast::<ILogonTrigger>() else { return words("At login".into()) };
            let (who, wait) = (text!(l, UserId), text!(l, Delay));
            if plain && every.is_none() && wait.is_empty() && (who.is_empty() || me.is(&who)) { keys("runAtLoad", json!(true)) }
            else if who.is_empty() || me.is(&who) { words("At login".into()) } else { words(format!("When {who} signs in")) }
        }
        TASK_TRIGGER_EVENT => words("On an event in Windows' log".into()),
        TASK_TRIGGER_MONTHLYDOW => words(format!("On weekdays of the month at {at}")),
        TASK_TRIGGER_IDLE => words("When the computer is idle".into()),
        TASK_TRIGGER_REGISTRATION => words("Once it was registered".into()),
        TASK_TRIGGER_BOOT => words("At startup".into()),
        TASK_TRIGGER_SESSION_STATE_CHANGE => words("When a session locks, unlocks or connects".into()),
        _ => words("On a trigger of Windows' own".into()),
    }
}

/// All of a task's triggers: keys when the page has words for the lot, at most one time and a login
fn schedule(d: &ITaskDefinition, me: &Me) -> Value {
    let Ok(all) = (unsafe { d.Triggers() }) else { return json!({}) };
    let n: i32 = get!(all, Count);
    let list: Vec<When> = (1..=n).filter_map(|i| unsafe { all.get_Item(i) }.ok()).map(|t| when(&t, me)).collect();
    let mut out = Map::new();
    for w in &list { if let When::Keys(k) = w { for (k, v) in k { out.insert(k.clone(), v.clone()); } } }
    let times = out.keys().filter(|k| *k != "runAtLoad").count();
    if out.len() == list.len() && times <= 1 { return out.into(); }
    if list.len() > 3 { return json!({ "text": format!("{} triggers", list.len()) }); }
    let words: Vec<String> = list.into_iter().map(|w| match w {
        When::Words(w) => w,
        When::Keys(k) => match (&k.get("calendar"), k.get("interval").and_then(Value::as_u64)) {
            (_, Some(s)) => format!("Every {} min", s / 60),
            (Some(c), _) => match (c["Hour"].as_u64(), c["Minute"].as_u64()) { (Some(h), Some(m)) => format!("{} at {h:02}:{m:02}", if c["Day"].is_u64() { "Monthly" } else if c["Weekday"].is_u64() { "Weekly" } else { "Daily" }), _ => "Several times".into() },
            _ => "At login".into(),
        },
    }).collect();
    json!({ "text": words.join(" · ") })
}

/// The one program a task runs, when that's all it does
fn exec(d: &ITaskDefinition) -> Option<IExecAction> {
    let all = unsafe { d.Actions() }.ok()?;
    let n: i32 = get!(all, Count);
    if n != 1 { return None; }
    let a = unsafe { all.get_Item(1) }.ok()?;
    let kind: TASK_ACTION_TYPE = get!(a, Type);
    if kind == TASK_ACTION_EXEC { a.cast().ok() } else { None }
}

/// "GoogleUpdater{8B0A..}" and "OneDrive Task-S-1-5-21-.." without the part no one reads
fn pretty(name: &str) -> String {
    let n = name.split("-S-1-5-").next().unwrap_or(name);
    let n = n.split('{').next().filter(|x| !x.trim().is_empty()).unwrap_or(n);
    n.trim().trim_end_matches(['-', '_']).into()
}
fn words_of(label: &str) -> String {
    let w = label.replace(['-', '_'], " ");
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn row(t: &IRegisteredTask, me: &Me) -> ApiResult<Value> {
    let (path, name, d) = unsafe { (t.Path()?.to_string(), t.Name()?.to_string(), t.Definition()?) };
    let (state, enabled) = unsafe { (t.State()?, t.Enabled()?.as_bool()) };
    let (author, who, group) = (unsafe { d.RegistrationInfo() }.map(|r| text!(r, Author)).unwrap_or_default(),
        unsafe { d.Principal() }.map(|p| text!(p, UserId)).unwrap_or_default(), unsafe { d.Principal() }.map(|p| text!(p, GroupId)).unwrap_or_default());
    let hunts = path.starts_with(&format!("{FOLDER}\\"));
    let scope = if path.starts_with(r"\Microsoft\") { "daemon" } else if group.is_empty() && me.is(&who) { "user" } else { "system-agent" };
    let e = exec(&d);
    let program = match &e { Some(e) => line(&text!(e, Path), &text!(e, Arguments)), None => String::new() };
    // 0x413xx says where a task stands ("has not run yet", "running", "stopped by you"), not how it ended
    let result = unsafe { t.LastTaskResult() }.unwrap_or(0) as u32;
    let last = ran(unsafe { t.LastRunTime() });
    let limit = unsafe { d.Settings() }.ok().and_then(|s| seconds(&text!(s, ExecutionTimeLimit))).unwrap_or(0);
    Ok(json!({
        "id": path, "kind": "task", "scope": scope, "app": scope == "user" && !hunts && !me.is(&author), "label": name, "path": path,
        "name": if hunts { words_of(&name) } else { pretty(&name) },
        "origin": if hunts { "Hunt".into() } else if me.is(&author) { "You".into() } else if author.starts_with("$(") { String::new() } else { author },
        "program": program, "oneCommand": e.is_some(), "schedule": schedule(&d, me), "loaded": enabled, "running": state == TASK_STATE_RUNNING,
        "lastExit": (last.is_some() && result >> 8 != 0x413).then_some(result), "lastRun": last, "nextRun": if enabled { ran(unsafe { t.NextRunTime() }) } else { None },
        "cwd": e.as_ref().map(|e| text!(e, WorkingDirectory)).filter(|c| !c.is_empty()), "timeout": limit, "user": if group.is_empty() { who } else { group },
    }))
}

fn walk(f: &ITaskFolder, me: &Me, out: &mut Vec<Value>) {
    if let Ok(ts) = unsafe { f.GetTasks(TASK_ENUM_HIDDEN.0) } {
        for i in 1..=unsafe { ts.Count() }.unwrap_or(0) {
            // one task Windows can't read doesn't take the list with it
            if let Ok(r) = unsafe { ts.get_Item(&VARIANT::from(i)) }.map_err(ApiErr::from).and_then(|t| row(&t, me)) { out.push(r); }
        }
    }
    if let Ok(fs) = unsafe { f.GetFolders(0) } {
        for i in 1..=unsafe { fs.Count() }.unwrap_or(0) { if let Ok(f) = unsafe { fs.get_Item(&VARIANT::from(i)) } { walk(&f, me, out); } }
    }
}

// ── writing ──────────────────────────────────────────────────────────
/// Replaces a task's triggers with the form's schedule
fn set_schedule(d: &ITaskDefinition, s: &Value, me: &Me) -> ApiResult<()> {
    let bad = || ApiErr::bad("That schedule doesn't fit Task Scheduler");
    let all = unsafe { d.Triggers() }?;
    unsafe { all.Clear() }?;
    let add = |kind, start: &str| -> ApiResult<ITrigger> { let t = unsafe { all.Create(kind) }?; if !start.is_empty() { unsafe { t.SetStartBoundary(&start.into()) }?; } Ok(t) };
    let n = |c: &Value, k: &str, max: u64| -> ApiResult<Option<u64>> { if c[k].is_null() { Ok(None) } else { c[k].as_u64().filter(|x| *x <= max).map(Some).ok_or_else(bad) } };
    for (k, v) in s.as_object().filter(|o| !o.is_empty()).ok_or_else(bad)? {
        match k.as_str() {
            "RunAtLoad" if *v == json!(true) => { add(TASK_TRIGGER_LOGON, "")?.cast::<ILogonTrigger>().and_then(|l| unsafe { l.SetUserId(&format!("{}\\{}", me.domain, me.name).into()) })?; }
            "StartInterval" => {
                let secs = v.as_u64().filter(|x| (60..=31 * 86_400).contains(x)).ok_or_else(|| ApiErr::bad("Task Scheduler repeats every minute to every 31 days"))?;
                unsafe { add(TASK_TRIGGER_TIME, &iso(&now(secs)))?.Repetition()?.SetInterval(&format!("PT{}M", secs / 60).into()) }?;
            }
            "StartCalendarInterval" => {
                let list = match v { Value::Array(a) if !a.is_empty() && a.len() <= 64 => a.clone(), Value::Object(_) => vec![v.clone()], _ => return Err(bad()) };
                let c = &list[0];
                let m = n(c, "Minute", 59)?.ok_or_else(bad)?;
                // every N hours: one a day that repeats, from midnight
                let step = if n(c, "Hour", 23)?.is_none() { Some(1) } else if list.len() > 1 && c["Weekday"].is_null() {
                    let step = 24 / list.len() as u64;
                    if list.len() as u64 * step != 24 || !list.iter().enumerate().all(|(i, x)| x["Hour"].as_u64() == Some(i as u64 * step) && x["Minute"] == c["Minute"]) { return Err(bad()); }
                    Some(step)
                } else { None };
                if let Some(step) = step {
                    let r = unsafe { add(TASK_TRIGGER_DAILY, &format!("{}T00:{m:02}:00", &iso(&now(0))[..10]))?.Repetition() }?;
                    unsafe { r.SetInterval(&format!("PT{step}H").into()).and_then(|_| r.SetDuration(&"P1D".into())) }?;
                    continue;
                }
                let start = next(n(c, "Hour", 23)?.ok_or_else(bad)?, m);
                if !c["Weekday"].is_null() {
                    let mut mask = 0i16;
                    for x in &list { if x["Hour"] != c["Hour"] || x["Minute"] != c["Minute"] { return Err(bad()); } mask |= 1 << (n(x, "Weekday", 7)?.ok_or_else(bad)? % 7); }
                    let w: IWeeklyTrigger = add(TASK_TRIGGER_WEEKLY, &start)?.cast()?;
                    unsafe { w.SetDaysOfWeek(mask).and_then(|_| w.SetWeeksInterval(1)) }?;
                } else if let Some(day) = n(c, "Day", 31)? {
                    if day == 0 { return Err(bad()); }
                    let x: IMonthlyTrigger = add(TASK_TRIGGER_MONTHLY, &start)?.cast()?;
                    unsafe { x.SetDaysOfMonth(1 << (day - 1)).and_then(|_| x.SetMonthsOfYear(0xfff)) }?;
                } else { unsafe { add(TASK_TRIGGER_DAILY, &start)?.cast::<IDailyTrigger>()?.SetDaysInterval(1) }?; }
            }
            _ => return Err(bad()),
        }
    }
    Ok(())
}

fn set_command(e: &IExecAction, p: &Value) -> ApiResult<()> {
    let c = p.str_of("command");
    if c.trim().is_empty() || c.chars().any(char::is_control) { return Err(ApiErr::bad("Give it a one-line command")); }
    let (file, args) = split(c);
    if file.to_lowercase().ends_with(".ps1") { return Err(ApiErr::bad(format!("Windows opens a .ps1 as text. Start it with: powershell -File \"{file}\""))); }
    // Task Scheduler doesn't look for npm.cmd when it's told npm, so what PATH finds is written out
    let Some(full) = program(&file) else { return Err(ApiErr::bad(format!("Can't find {file}. Give its full path, with quotes around one that has spaces: \"C:\\Program Files\\App\\app.exe\" --option"))) };
    unsafe { e.SetPath(&full.into()).and_then(|_| e.SetArguments(&args.into())) }.map_err(Into::into)
}

fn set_advanced(d: &ITaskDefinition, a: &Value) -> ApiResult<()> {
    if let (Some(cwd), Some(e)) = (a["cwd"].as_str(), exec(d)) {
        let dir = expand(cwd.trim());
        if !dir.is_empty() && !Path::new(&dir).is_dir() { return Err(ApiErr::bad("That working folder doesn't exist")); }
        unsafe { e.SetWorkingDirectory(&dir.into()) }?;
    }
    if let Some(t) = a["timeout"].as_u64() { unsafe { d.Settings()?.SetExecutionTimeLimit(&format!("PT{}S", t.min(31_536_000)).into()) }?; }
    Ok(())
}

fn io(e: std::io::Error) -> ApiErr { ApiErr::new(500, format!("Couldn't keep a backup, so nothing was changed: {e}")) }

/// The task as it is, in <data>/jobs-backup/, as Task Scheduler's own Import reads it. The newest 10 a task stay
fn backup(data: &Path, t: &IRegisteredTask) -> ApiResult<()> {
    use sha2::{Digest, Sha256};
    let (path, xml) = unsafe { (t.Path()?.to_string(), t.Xml()?.to_string()) };
    let name: String = path.trim_start_matches('\\').chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).take(80).collect();
    let key = format!("task.{name}.{}", Sha256::digest(path.to_lowercase().as_bytes())[..4].iter().map(|b| format!("{b:02x}")).collect::<String>());
    let dir = data.join("jobs-backup");
    std::fs::create_dir_all(&dir).map_err(io)?;
    let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let bytes: Vec<u8> = std::iter::once(0xfeff).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    crate::util::save_whole(&dir.join(format!("{key}.{ns:020}.xml")), &bytes).map_err(io)?;
    let mut old: Vec<_> = std::fs::read_dir(&dir).map_err(io)?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&format!("{key}.")) && n.ends_with(".xml"))).collect();
    old.sort();
    for p in &old[..old.len().saturating_sub(KEEP)] { let _ = std::fs::remove_file(p); }
    Ok(())
}

impl Jobs {
    pub fn quiet(name: &str) -> bool { matches!(name, "detail" | "probe" | "which" | "complete" | "name") }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        let jobs = if c.demo {
            let mut all = c.demo_data.get("jobs")["jobs"].as_array().cloned().unwrap_or_default();
            all.retain(|j| j["kind"] == "launchd" && j["scope"] == "user");
            for j in &mut all { j["kind"] = json!("task"); j["path"] = Value::Null; j["running"] = json!(!j["pid"].is_null()); }
            all
        } else { scheduler(|s, me| { let mut out = vec![]; walk(&unsafe { s.GetFolder(&r"\".into()) }?, me, &mut out); Ok(out) })? };
        *self.last.lock().unwrap() = jobs.clone();
        Ok(json!({ "jobs": jobs, "schedulers": ["task"] }))
    }

    /// A task from the last scan, and only one that is yours to change
    fn job(&self, id: &Value) -> ApiResult<Value> {
        self.last.lock().unwrap().iter().find(|j| j["id"] == *id && id.is_string()).cloned().ok_or_else(|| crate::sources::gone("That job is gone"))
    }
    fn change<T>(&self, id: &Value, f: impl FnOnce(&ITaskService, &IRegisteredTask, &Me) -> ApiResult<T>) -> ApiResult<T> {
        let j = self.job(id)?;
        scheduler(|s, me| {
            let t = unsafe { s.GetFolder(&r"\".into())?.GetTask(&j.str_of("path").into()) }.map_err(|_| crate::sources::gone("That job is gone"))?;
            // read again: it may have been given to another account since the scan
            if row(&t, me)?["scope"] != "user" { return Err(ApiErr::new(403, "Hunt only changes tasks that run as you")); }
            f(s, &t, me)
        })
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        match name {
            "probe" => return Ok(json!({ "tools": {}, "cleaners": {}, "home": home().to_string_lossy() })),
            "complete" => return Ok(json!({ "items": [] })),
            "name" => return Ok(json!({ "name": words_of(p.str_of("label")) })),
            "which" => { let (file, _) = split(p.str_of("command")); let path = program(&file); return Ok(json!({ "found": path.is_some(), "path": path, "name": file })); }
            _ if c.demo => return Err(ApiErr::new(403, "Disabled in demo mode")),
            "detail" => { let j = self.job(&p["id"])?; return scheduler(|s, _| Ok(json!({ "print": unsafe { s.GetFolder(&r"\".into())?.GetTask(&j.str_of("path").into())?.Xml() }?.to_string(), "result": meaning(&j["lastExit"]) }))); }
            "create" => self.create(p),
            "save" => self.save(&c.data, p),
            "run" => self.change(&p["id"], |_, t, _| {
                if unsafe { t.State() }? == TASK_STATE_RUNNING { return Err(ApiErr::bad("Already running")); }
                unsafe { t.Run(&VARIANT::default()) }?;
                // the next look is a minute away, so a short job gets the time to end before this one
                for _ in 0..20 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if !matches!(unsafe { t.State() }?, TASK_STATE_RUNNING | TASK_STATE_QUEUED) { break; }
                }
                Ok(())
            }),
            "toggle" => { let on = p["enable"].as_bool().ok_or_else(|| ApiErr::bad("Say enable true or false"))?; self.toggle(&p["id"], on) }
            "delete" => self.delete(&c.data, &p["id"]),
            "bulk" => {
                let op = p.str_of("op");
                let ids = p["ids"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| ApiErr::bad("Nothing selected"))?;
                if !matches!(op, "enable" | "disable" | "delete") { return Err(ApiErr::bad("Say enable, disable or delete")); }
                for id in ids { if self.job(id)?["scope"] != "user" { return Err(ApiErr::new(403, "Hunt only changes tasks that run as you")); } }
                let failed: Vec<Value> = ids.iter().filter_map(|id| if op == "delete" { self.delete(&c.data, id) } else { self.toggle(id, op == "enable") }.err().map(|e| json!({ "id": id, "error": e.msg }))).collect();
                return Ok(json!({ "done": ids.len() - failed.len(), "failed": failed }));
            }
            _ => return Err(crate::sources::unknown()),
        }.map(|_| json!({}))
    }

    fn toggle(&self, id: &Value, on: bool) -> ApiResult<()> {
        self.change(id, |_, t, _| unsafe { t.SetEnabled(if on { VARIANT_TRUE } else { VARIANT_FALSE }) }.map_err(Into::into))
    }

    fn delete(&self, data: &Path, id: &Value) -> ApiResult<()> {
        self.change(id, |s, t, _| {
            backup(data, t)?;
            let root = unsafe { s.GetFolder(&r"\".into()) }?;
            unsafe { root.DeleteTask(&t.Path()?, 0) }?;
            if id.as_str().is_some_and(|p| p.starts_with(&format!("{FOLDER}\\"))) { let _ = unsafe { root.DeleteFolder(&FOLDER.into(), 0) }; } // Windows keeps one that still holds tasks
            Ok(())
        })
    }

    fn create(&self, p: &Value) -> ApiResult<()> {
        let label = p.str_of("label").trim();
        if label.is_empty() || label.len() > 100 || !label.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) { return Err(ApiErr::bad("A label takes letters, digits, dots, dashes and underscores")); }
        scheduler(|s, me| {
            let path = format!("{FOLDER}\\{label}");
            let root = unsafe { s.GetFolder(&r"\".into()) }?;
            if unsafe { root.GetTask(&path.as_str().into()) }.is_ok() { return Err(ApiErr::bad("A job with that label exists")); }
            let d = unsafe { s.NewTask(0) }?;
            set_command(&unsafe { d.Actions()?.Create(TASK_ACTION_EXEC) }?.cast()?, p)?;
            set_schedule(&d, &p["schedule"], me)?;
            unsafe {
                d.RegistrationInfo()?.SetAuthor(&format!("{}\\{}", me.domain, me.name).into())?;
                let set = d.Settings()?;
                // Task Scheduler's own defaults skip a laptop on battery and end a run after 3 days
                set.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
                set.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
                set.SetStartWhenAvailable(VARIANT_TRUE)?; // a run missed while the computer was off or asleep
                set.SetExecutionTimeLimit(&"PT0S".into())?;
            }
            set_advanced(&d, &p["advanced"])?;
            // runs as you, without administrator rights, while you're signed in: no password is asked or kept
            let none = VARIANT::default();
            unsafe { root.RegisterTaskDefinition(&path.as_str().into(), &d, TASK_CREATE.0, &none, &none, TASK_LOGON_INTERACTIVE_TOKEN, &none) }?;
            Ok(())
        })
    }

    /// Changes what was sent and nothing else: the task's own conditions and settings stay
    fn save(&self, data: &Path, p: &Value) -> ApiResult<()> {
        if p["command"].is_null() && p["schedule"].is_null() && p["advanced"].is_null() { return Ok(()); }
        self.change(&p["id"], |s, t, me| {
            let d = unsafe { t.Definition() }?;
            let logon: TASK_LOGON_TYPE = unsafe { d.Principal() }.map(|x| get!(x, LogonType))?;
            if logon == TASK_LOGON_PASSWORD || logon == TASK_LOGON_INTERACTIVE_TOKEN_OR_PASSWORD { return Err(ApiErr::bad("This task runs with a password Windows keeps, and asks for it again on every change. Edit it in Task Scheduler")); }
            if !p["command"].is_null() { set_command(&exec(&d).ok_or_else(|| ApiErr::bad("This task runs something other than one program, so its command can't be edited here"))?, p)?; }
            if !p["schedule"].is_null() { set_schedule(&d, &p["schedule"], me)?; }
            set_advanced(&d, &p["advanced"])?;
            backup(data, t)?;
            let none = VARIANT::default();
            unsafe { s.GetFolder(&r"\".into())?.RegisterTaskDefinition(&t.Path()?, &d, TASK_UPDATE.0, &none, &none, logon, &none) }?;
            Ok(())
        })
    }
}

/// Windows' words for a result it made itself (0x8007....); a program's own exit code means what the program says
fn meaning(code: &Value) -> Option<String> {
    let c = code.as_u64().filter(|c| c >> 16 == 0x8007)?;
    let s = std::io::Error::from_raw_os_error((c & 0xffff) as i32).to_string();
    Some(s.split(" (os error").next().unwrap_or("").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_durations_and_names() {
        for (l, p, a) in [(r#""C:\Program Files\x\y.exe" --a "b c""#, r"C:\Program Files\x\y.exe", r#"--a "b c""#), ("npm run x", "npm", "run x"), ("notepad", "notepad", "")] {
            assert_eq!(split(l), (p.to_string(), a.to_string()));
            assert_eq!(line(p, a), l);
        }
        assert_eq!(line(r#""C:\a b.exe""#, "x"), r#""C:\a b.exe" x"#);
        assert_eq!([seconds("PT72H"), seconds("P3D"), seconds("P1DT2H3M4S"), seconds("PT0S"), seconds("P1M"), seconds("")], [Some(259200), Some(259200), Some(93784), Some(0), None, None]);
        assert_eq!(pretty("MicrosoftEdgeUpdateTaskMachineCore{8B0A}"), "MicrosoftEdgeUpdateTaskMachineCore");
        assert_eq!(pretty("OneDrive Reporting Task-S-1-5-21-1-2-3-500"), "OneDrive Reporting Task");
        assert_eq!(pretty("{8B0A}"), "{8B0A}");
        assert_eq!(meaning(&json!(3)), None);
        assert!(meaning(&json!(0x8007_0002u32)).unwrap().contains("cannot find the file"));
        assert!(program("cmd").unwrap().to_lowercase().ends_with(r"\cmd.exe") && program("cmd.exe").is_some() && program(r"%SystemRoot%\System32\cmd.exe").is_some() && program("nope-nope").is_none());
    }

    #[test]
    fn a_path_with_spaces_needs_its_quotes() {
        let dir = std::env::temp_dir().join(format!("hunt jobs {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("a b.exe").to_string_lossy().to_string();
        std::fs::write(&exe, "").unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let (plain, quoted) = (json!({ "command": format!("{exe} --x") }), json!({ "command": format!("\"{exe}\" --x") }));
        let path = exe.clone();
        rt.block_on(rt.spawn(async move {
            scheduler(|s, _| {
                let e: IExecAction = unsafe { s.NewTask(0)?.Actions()?.Create(TASK_ACTION_EXEC) }?.cast()?;
                let err = set_command(&e, &plain).unwrap_err();
                assert!(err.status == 400 && err.msg.contains("quotes") && text!(e, Path).is_empty(), "{}", err.msg);
                set_command(&e, &quoted)?;
                assert_eq!((text!(e, Path), text!(e, Arguments)), (path, "--x".into()));
                Ok(())
            })
        })).unwrap().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every schedule the form can make, through a definition that is never registered
    #[test]
    fn schedules_come_back_as_they_were_sent() {
        let rt = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        rt.block_on(rt.spawn(async {
            scheduler(|s, me| {
                let hours = |n: u64| (0..24 / n).map(|i| json!({ "Hour": i * n, "Minute": 5 })).collect::<Value>();
                let days = |d: &[u64]| d.iter().map(|d| json!({ "Weekday": d, "Hour": 9, "Minute": 30 })).collect::<Value>();
                let cal = |v: Value| (json!({ "StartCalendarInterval": v }), json!({ "calendar": v }));
                for (sent, got) in [
                    (json!({ "StartInterval": 900 }), json!({ "interval": 900 })), (json!({ "RunAtLoad": true }), json!({ "runAtLoad": true })),
                    (json!({ "StartInterval": 18000, "RunAtLoad": true }), json!({ "interval": 18000, "runAtLoad": true })),
                    cal(json!({ "Minute": 7 })), cal(hours(3)), cal(hours(12)), cal(json!({ "Hour": 9, "Minute": 0 })), cal(json!({ "Hour": 23, "Minute": 59 })),
                    cal(days(&[1, 2, 3, 4, 5])), cal(days(&[0])[0].clone()), cal(json!({ "Day": 31, "Hour": 8, "Minute": 0 })),
                ] {
                    let d = unsafe { s.NewTask(0) }?;
                    set_schedule(&d, &sent, me)?;
                    assert_eq!(schedule(&d, me), got, "{sent}");
                }
                for bad in [json!({}), json!({ "KeepAlive": true }), json!({ "StartInterval": 5 }), json!({ "StartCalendarInterval": { "Hour": 25, "Minute": 0 } }), json!({ "StartCalendarInterval": [{ "Hour": 1, "Minute": 0 }, { "Hour": 5, "Minute": 0 }] })] {
                    assert!(set_schedule(&unsafe { s.NewTask(0) }?, &bad, me).is_err(), "{bad}");
                }
                assert!(me.is(&me.sid) && me.is(&me.name.to_uppercase()) && !me.is("SYSTEM") && !me.is("S-1-5-18") && !me.is(&format!(r"ELSEWHERE\{}", me.name)));
                Ok(())
            }).unwrap();
        })).unwrap();
    }
}
