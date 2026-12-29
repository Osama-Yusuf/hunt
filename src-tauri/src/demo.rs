//! Seeded data for README screenshots (HUNT_DEMO=1). demo.json is the seeded data frozen with the
//! clock at T0 and home at /HOME; each read shifts the times to now and the paths to your home.
//! Every row still goes through the real UI; only the scans are replaced.
#[cfg(not(target_os = "macos"))]
use crate::other::libc;
use crate::ports::Snapshot;
use crate::sources::TermSpec;
use crate::table::Table;
use crate::util::{home, now_ms, ApiErr, ApiResult, Get};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

const T0: f64 = 4e12;
const SPAN: f64 = 1e11; // ~3 years either side of T0 is a time; nothing else in the data comes close

const DEMO_UPDATE: &str = r#"echo 'Demo: nothing runs here. Type any word, not a real password.'; printf '%s\n' "$ $1"; printf '[sudo] password for demo: '; stty -echo; IFS= read -r p; stty echo; echo
[ -n "$p" ] || { echo 'sudo: a password is required'; exit 1; }
echo 'Updated.'"#;

fn data() -> &'static Value {
    static D: OnceLock<Value> = OnceLock::new();
    D.get_or_init(|| serde_json::from_str(include_str!("demo.json")).expect("demo.json"))
}

fn shift(v: &Value, now: f64, home: &str) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(x) if (x - T0).abs() < SPAN => json!((now + (x - T0)) as i64),
            _ => v.clone(),
        },
        Value::String(s) if s.starts_with("/HOME") => json!(format!("{home}{}", &s[5..])),
        Value::String(s) if s.contains("/HOME/") => json!(s.replace("/HOME/", &format!("{home}/"))),
        Value::Array(a) => Value::Array(a.iter().map(|x| shift(x, now, home)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| {
            let seconds = x.as_f64().filter(|s| matches!(k.as_str(), "start" | "finishedAt") && (s * 1000.0 - T0).abs() < SPAN);
            (k.clone(), seconds.map(|s| json!((s + (now - T0) / 1000.0) as i64)).unwrap_or_else(|| shift(x, now, home)))
        }).collect()),
        _ => v.clone(),
    }
}

pub fn get(key: &str) -> Value { shift(&data()[key], now_ms() as f64, &home().to_string_lossy()) }

/// Like get(), with the clock frozen at the first read: Storage reloads its map whenever the
/// scan time changes, so its times must hold still
pub fn get_frozen(key: &str) -> Value {
    static AT: OnceLock<f64> = OnceLock::new();
    static DONE: OnceLock<std::sync::Mutex<HashMap<String, Value>>> = OnceLock::new();
    let at = *AT.get_or_init(|| now_ms() as f64);
    DONE.get_or_init(Default::default).lock().unwrap().entry(key.to_string())
        .or_insert_with(|| shift(&data()[key], at, &home().to_string_lossy())).clone()
}

pub fn table() -> Arc<Table> { Arc::new(Table::new()) }

/// The demo servers, with their runtime's name and colour, and their health
pub fn ports(rows: Value) -> (Snapshot, HashMap<u16, String>) {
    let mut health = HashMap::new();
    let ports = rows.as_array().cloned().unwrap_or_default().into_iter().map(|mut p| {
        if let Some(rt) = p["runtime"].as_str().map(crate::settings::runtime) {
            p["runtimeName"] = json!(rt.name);
            p["runtimeColor"] = json!(rt.color);
            p["runtimeIcon"] = json!(rt.icon);
        }
        if let (Some(port), Some(h)) = (p["port"].as_u64(), p["_health"].as_str()) { health.insert(port as u16, h.to_string()); p["health"] = json!(h); }
        p.as_object_mut().unwrap().remove("_health");
        p
    }).collect();
    (Snapshot { timestamp: crate::ports::iso(now_ms()), ports, hidden: Default::default() }, health)
}



/// One private copy of the fixture per demo instance, allocated on first use.
#[derive(Default)]
pub struct DemoData(OnceLock<std::sync::Mutex<Value>>);

impl DemoData {
    fn lock(&self) -> std::sync::MutexGuard<'_, Value> {
        self.0.get_or_init(|| {
            let mut seed = data().clone();
            for k in ["storage", "storageClean"] { seed[k] = get_frozen(k); }
            // HUNT_DEMO_AGENT=offline: the first machine is away. stuck: its agent never updates.
            let first = &mut seed["machines"]["machines"][0];
            match std::env::var("HUNT_DEMO_AGENT").as_deref() {
                Ok("offline") => { first["status"] = json!("offline"); first["error"] = json!("timed out"); }
                Ok("stuck") => first["stuck"] = json!(true),
                _ => {}
            }
            std::sync::Mutex::new(seed)
        }).lock().unwrap()
    }

    pub fn get(&self, key: &str) -> Value {
        let mut d = self.lock();
        if key == "machines" {
            let latest = d[key]["latestAgentVersion"].clone();
            for m in rows(&mut d[key]["machines"]).iter_mut().filter(|m| m["updateAt"].as_i64().is_some_and(|t| t <= now_ms())) {
                m["snap"]["version"] = latest.clone();
                m["snap"]["huntAgent"] = json!(true);
                m["snap"]["legacyInstall"] = json!(false);
                for k in ["updateAt", "reinstallCommand"] { m.as_object_mut().unwrap().remove(k); }
            }
        }
        let raw = d[key].clone();
        drop(d);
        if matches!(key, "storage" | "storageClean") { raw }
        else { shift(&raw, now_ms() as f64, &home().to_string_lossy()) }
    }

    /// A pretend agent update for Hunt's terminal: fixed text and a password prompt that goes nowhere
    pub fn terminal(&self, source: &str, p: &Value) -> Option<TermSpec> {
        if source != "machines" || p["kind"] != "agent-update" { return None; }
        let mut d = self.lock();
        let machines = rows(&mut d["machines"]["machines"]);
        let m = &machines[index(machines, "id", &p["id"]).ok()?];
        let command = m["reinstallCommand"].as_str().unwrap_or("sudo /usr/local/bin/hunt-agent update");
        Some(TermSpec { file: "/bin/sh".into(), args: vec!["-c".into(), DEMO_UPDATE.into(), "hunt".into(), command.into()], keep: true, ..Default::default() })
    }

    /// The new version reports in a few seconds after the update, like a real agent
    pub fn agent_updated(&self, id: &Value) {
        let mut d = self.lock();
        let machines = rows(&mut d["machines"]["machines"]);
        if let Ok(i) = index(machines, "id", id) { if machines[i]["stuck"] != true { machines[i]["updateAt"] = json!(now_ms() + 4000); } }
    }

    pub fn signal(&self, pid: &str, sig: i32) -> ApiResult<()> {
        let mut d = self.lock();
        let ports = rows(&mut d["ports"]);
        let i = index(ports, "pid", &json!(pid))?;
        if sig == libc::SIGHUP {
            ports[i]["startedAt"] = json!(T0 as i64);
        } else {
            let gone = ports.remove(i);
            let port = gone["port"].clone();
            for r in rows(&mut d["servers"]["runs"]).iter_mut().filter(|r| r["id"] == gone["run"]) { r["status"] = json!("stopped"); }
            for (source, list) in [("sessions", "sessions"), ("coding", "agents")] {
                for row in rows(&mut d[source][list]) {
                    if let Some(a) = row["ports"].as_array_mut() { a.retain(|v| v != &port); }
                }
            }
            clear_alerts(&mut d["home"]["items"], "pid", &json!(pid));
        }
        Ok(())
    }

    /// Servers started from Ports, made up: rows change and nothing runs
    fn servers(&self, name: &str, p: &Value) -> ApiResult {
        let full = |v: &Value| shift(v, 0.0, &home().to_string_lossy());
        let mut d = self.lock();
        if name == "folders" { return Ok(json!({ "folders": full(&d["servers"]["folders"]) })); }
        let find = |d: &Value, id: &Value| index(d["servers"]["runs"].as_array().unwrap(), "id", id);
        let (mut dir, mut command) = (p["dir"].clone(), p["command"].clone());
        if !p["id"].is_null() {
            let r = &d["servers"]["runs"][find(&d, &p["id"])?];
            (dir, command) = (full(&r["dir"]), r["command"].clone());
        }
        let place = dir.as_str().unwrap_or("").replacen("~", &home().to_string_lossy(), 1);
        let place = place.trim_end_matches('/');
        let project = d["servers"]["projects"].as_array().unwrap().iter().find(|x| full(&x["dir"]) == place).cloned();
        match name {
            "inspect" => {
                let mut out = full(&project.ok_or_else(|| ApiErr::gone("The demo only has its own made-up projects"))?);
                let last = d["servers"]["runs"].as_array().unwrap().iter().find(|r| full(&r["dir"]) == place);
                out["last"] = json!(last.map(|r| json!({ "command": r["command"], "restart": r["restart"] })));
                return Ok(out);
            }
            "log" => { let i = find(&d, &p["id"])?; return Ok(json!({ "file": "Made-up output", "text": d["servers"]["runs"][i]["log"] })); }
            "keep" => { let i = find(&d, &p["id"])?; d["servers"]["runs"][i]["restart"] = json!(p["on"] == true); }
            "remove" => remove(&mut d["servers"]["runs"], "id", &p["id"])?,
            "stop" => {
                let i = find(&d, &p["id"])?;
                d["servers"]["runs"][i]["status"] = json!("stopped");
                rows(&mut d["ports"]).retain(|r| r["run"] != p["id"]);
            }
            "start" | "restart" => {
                let port = project.as_ref().and_then(|x| x["commands"].as_array()?.iter().find(|c| c["command"] == command)?["port"].as_u64());
                let known = d["servers"]["runs"].as_array().unwrap().iter().position(|r| full(&r["dir"]) == place && r["command"] == command);
                let id = known.map(|i| d["servers"]["runs"][i]["id"].clone()).unwrap_or_else(|| json!(format!("{:016x}", now_ms())));
                let held = d["ports"].as_array().unwrap().iter().find(|r| port.is_some() && r["port"].as_u64() == port && r["run"] != id).cloned();
                if let Some(h) = held.filter(|_| p["anyway"] != true) {
                    if p["stop"]["pid"] != h["pid"] {
                        return Ok(json!({ "conflict": { "port": port, "pid": h["pid"], "started": 0, "name": h["procName"], "dir": full(&h["scriptPath"]), "canStop": true } }));
                    }
                    rows(&mut d["ports"]).retain(|r| r["pid"] != h["pid"]);
                }
                let log = format!("[Hunt] Started: {}\n\nThis is the demo: nothing runs here.\n", command.as_str().unwrap_or(""));
                let run = json!({ "id": id, "name": crate::util::basename(place), "dir": place, "command": command, "restart": p["restart"] == true || known.is_some_and(|i| d["servers"]["runs"][i]["restart"] == true),
                    "ports": port.map(|p| vec![p]), "status": "running", "since": T0 as i64, "log": log });
                let list = rows(&mut d["servers"]["runs"]);
                match known { Some(i) => list[i] = run, None => list.insert(0, run) }
                rows(&mut d["ports"]).retain(|r| r["run"] != id);
                if let Some(port) = port {
                    let seed = data()["ports"].as_array().unwrap();
                    let mut row = seed.iter().find(|r| r["port"].as_u64() == Some(port)).or_else(|| seed.iter().find(|r| r["run"].is_string())).ok_or_else(missing)?.clone();
                    for k in ["launcher", "tmux"] { row[k] = Value::Null; }
                    for k in ["orphan", "idle"] { row[k] = json!(false); }
                    for (k, v) in [("port", json!(port)), ("pid", json!((60000 + port).to_string())), ("scriptPath", json!(place)), ("startedAt", json!(T0 as i64)), ("run", id.clone())] { row[k] = v; }
                    rows(&mut d["ports"]).push(row);
                }
                return Ok(json!({ "id": id }));
            }
            _ => return Err(crate::sources::unknown()),
        }
        Ok(json!({}))
    }

    /// A container a pretend install started
    pub fn add_container(&self, row: Value) { rows(&mut self.lock()["containers"]["containers"]).push(row); }

    pub fn action(&self, source: &str, name: &str, p: &Value) -> ApiResult {
        if source == "servers" { return self.servers(name, p); }
        if (source, name) == ("home", "kill") {
            let pid = crate::util::pid_of(&p["pid"]).ok_or_else(|| ApiErr::bad("Invalid PID"))?;
            self.signal(&pid.to_string(), libc::SIGTERM)?;
            return Ok(json!({}));
        }
        if (source, name, p.str_of("action")) == ("machines", "act", "agent-update") {
            let target = &p["target"];
            let allowed = self.lock()["machines"]["machines"].as_array().unwrap().iter()
                .any(|m| m["id"] == p["id"] && m["scope"]["actions"] == true && m["status"] == "online");
            if !allowed || !(target.is_null() || target == "") { return Err(disabled()); }
            self.agent_updated(&p["id"]);
            return Ok(json!({}));
        }
        let mut d = self.lock();
        let id = &p["id"];
        match (source, name) {
            ("sessions", "kill" | "rename") => {
                let sessions = rows(&mut d["sessions"]["sessions"]);
                let i = sessions.iter().position(|s| s["mux"] == p["mux"] && &s["id"] == id)
                    .ok_or_else(missing)?;
                if name == "kill" { sessions.remove(i); }
                else {
                    let new = p.str_of("name").trim();
                    if new.is_empty() { return Err(ApiErr::bad("Missing session name")); }
                    sessions[i]["name"] = json!(new);
                    sessions[i]["id"] = json!(new);
                    sessions[i]["key"] = json!(format!("{}:{new}", p.str_of("mux")));
                }
            }
            ("coding", "stop") => {
                remove(&mut d["coding"]["agents"], "pid", &p["pid"])?;
                clear_alerts(&mut d["home"]["items"], "pid", &p["pid"]);
            }
            ("apps", "quit" | "forceQuit" | "kill" | "restart") => {
                let apps = rows(&mut d["apps"]["apps"]);
                if let Ok(i) = index(apps, "pid", &p["pid"]) {
                    if name == "restart" { apps[i]["launchedAt"] = json!(T0 as i64); }
                    else { apps.remove(i); }
                } else if name == "kill" {
                    let app = apps.iter_mut().find(|a| a["processes"].as_array().is_some_and(|v| index(v, "pid", &p["pid"]).is_ok())).ok_or_else(missing)?;
                    remove(&mut app["processes"], "pid", &p["pid"])?;
                } else { return Err(missing()); }
            }
            ("containers", "start" | "stop" | "restart" | "stack") => {
                let list = rows(&mut d["containers"]["containers"]);
                if name == "stack" {
                    change_stack(list, p.str_of("stack"), p.str_of("op"))?;
                } else if let Ok(i) = index(list, "id", id) {
                    container_state(&mut list[i], name);
                } else if name != "stop" || !rows(&mut d["home"]["items"]).iter().any(|a| &a["subject"]["id"] == id) {
                    return Err(missing());
                }
                clear_alerts(&mut d["home"]["items"], "id", id);
            }
            ("containers", "removeContainer") => { remove(&mut d["containers"]["containers"], "id", id)?; }
            ("containers", "removeImage") => { remove(&mut d["containers"]["images"], "id", id)?; }
            ("containers", "removeVolume") => { remove(&mut d["containers"]["volumes"], "name", &p["name"])?; }
            ("containers", "prune") => {
                let d = &mut d["containers"];
                let kinds = p["kinds"].as_array().ok_or_else(|| ApiErr::bad("Nothing to clean"))?;
                let mut reclaimed = 0;
                for kind in ["containers", "dangling", "images", "volumes", "build"] {
                    if !kinds.contains(&json!(kind)) { continue; }
                    let table = if kind == "dangling" { "images" } else { kind };
                    if kind == "build" {
                        let cache = &mut d["buildCache"];
                        reclaimed += cache["reclaimable"].as_u64().unwrap_or(0);
                        cache["reclaimable"] = json!(0);
                    } else {
                        rows(&mut d[table]).retain(|r| {
                            let unused = match kind {
                                "containers" => r["state"] == "exited",
                                "dangling" => r["containers"] == 0 && r["tags"].as_array().is_some_and(Vec::is_empty),
                                _ => r["containers"] == 0,
                            };
                            if unused { reclaimed += r["unique"].as_u64().or(r["size"].as_u64()).unwrap_or(0); }
                            !unused
                        });
                    }
                    d["reclaimable"][kind] = json!({"count":0,"size":0});
                }
                return Ok(json!({ "reclaimed": reclaimed }));
            }
            ("machines", "sshTarget") => {
                let machines = rows(&mut d["machines"]["machines"]);
                return Ok(json!({ "target": machines[index(machines, "id", id)?]["host"] }));
            }
            ("machines", "customize") if p["ssh"].is_string() => {
                let machines = rows(&mut d["machines"]["machines"]);
                let i = index(machines, "id", id)?;
                machines[i]["ssh"] = p["ssh"].clone();
            }
            ("machines", "act") => {
                let machines = rows(&mut d["machines"]["machines"]);
                let i = index(machines, "id", id)?;
                let m = &mut machines[i];
                if m["scope"]["actions"] != true || m["status"] != "online" { return Err(disabled()); }
                let target = &p["target"];
                match p.str_of("action") {
                    "container-start" | "container-stop" | "container-restart" => {
                        let list = rows(&mut m["snap"]["containers"]);
                        let i = index(list, "id", target)?;
                        container_state(&mut list[i], &p.str_of("action")[10..]);
                        clear_alerts(&mut m["items"], "id", target);
                    }
                    "stack-start" | "stack-stop" | "stack-restart" => {
                        change_stack(rows(&mut m["snap"]["containers"]), p.str_of("target"), &p.str_of("action")[6..])?;
                    }
                    "process-stop" | "process-kill" | "process-hup" => {
                        let pid = json!(crate::util::pid_of(target).ok_or_else(|| ApiErr::bad("Invalid PID"))?);
                        let list = rows(&mut m["snap"]["processes"]);
                        let i = index(list, "pid", &pid)?;
                        if p["action"] == "process-hup" { list[i]["cpu"] = json!(0); }
                        else {
                            list.remove(i);
                            rows(&mut m["agents"]).retain(|a| a["pid"] != pid);
                            rows(&mut m["snap"]["ports"]).retain(|a| a["pid"] != pid);
                        }
                        clear_alerts(&mut m["items"], "pid", &pid);
                    }
                    op @ ("docker-prune-images" | "docker-prune-dangling" | "docker-prune-containers" | "docker-prune-build") => {
                        let kind = match op { "docker-prune-build" => "buildCache", "docker-prune-containers" => "containers", _ => "images" };
                        if kind == "containers" { rows(&mut m["snap"]["containers"]).retain(|r| r["state"] != "exited"); }
                        let disk = &mut m["snap"]["dockerDisk"][kind];
                        let freed = disk["reclaimable"].as_u64().unwrap_or(0);
                        disk["total"] = json!(disk["total"].as_u64().unwrap_or(0).saturating_sub(freed));
                        disk["reclaimable"] = json!(0);
                        return Ok(json!({ "spaceReclaimed": freed }));
                    }
                    _ => return Err(disabled()),
                }
            }
            ("storage", "run") => {
                let items = rows(&mut d["storageClean"]);
                let i = index(items, "id", id)?;
                if !items[i]["blocked"].is_null() { return Err(ApiErr::bad("Item is in use")); }
                let item = items.remove(i);
                let size = item["size"].as_u64().unwrap_or_default();
                let path = data()["storageClean"].as_array().unwrap().iter().find(|r| &r["id"] == id).and_then(|r| r["path"].as_str());
                if let Some(path) = path { trim_tree(&mut d["storageTree"], path, size); }
                let scanned = d["storageTree"]["s"].clone();
                let s = &mut d["storage"];
                s["scan"]["scanned"] = scanned;
                for key in ["found", "clean"] {
                    if key == "found" || item["pick"] == true { s[key] = json!(s[key].as_u64().unwrap_or(0).saturating_sub(size)); }
                }
                s["disk"]["free"] = json!(s["disk"]["free"].as_u64().unwrap_or(0) + size);
                s["disk"]["data"] = json!(s["disk"]["data"].as_u64().unwrap_or(0).saturating_sub(size));
                return Ok(json!({ "freed": size, "size": size }));
            }
            ("storage", "stopClean") => return Ok(json!({ "active": false })),
            ("jobs", "bulk") => {
                let ids = p["ids"].as_array().ok_or_else(|| ApiErr::bad("Nothing selected"))?;
                let jobs = rows(&mut d["jobs"]["jobs"]);
                for id in ids { index(jobs, "id", id)?; }
                match p.str_of("op") {
                    "delete" => jobs.retain(|j| !ids.contains(&j["id"])),
                    op @ ("enable" | "disable") => for j in jobs.iter_mut().filter(|j| ids.contains(&j["id"])) {
                        j["loaded"] = json!(op == "enable");
                        j["pid"] = Value::Null;
                    },
                    _ => return Err(disabled()),
                }
                return Ok(json!({ "done": ids.len(), "failed": [] }));
            }
            ("jobs", "run" | "toggle" | "delete") => {
                let jobs = rows(&mut d["jobs"]["jobs"]);
                let i = index(jobs, "id", id)?;
                match name {
                    "delete" => { jobs.remove(i); }
                    "toggle" => {
                        jobs[i]["loaded"] = json!(p["enable"].as_bool().ok_or_else(|| ApiErr::bad("Missing enable flag"))?);
                        jobs[i]["pid"] = Value::Null;
                    }
                    _ => {
                        if jobs[i]["loaded"] != true || !jobs[i]["pid"].is_null() { return Err(ApiErr::bad("Job cannot run")); }
                        jobs[i]["pid"] = json!(60000 + i);
                    }
                }
            }
            _ => return Err(disabled()),
        }
        Ok(json!({}))
    }
}

fn rows(v: &mut Value) -> &mut Vec<Value> { v.as_array_mut().expect("demo fixture list") }
fn missing() -> ApiErr { ApiErr::gone("Demo row is gone") }
fn disabled() -> ApiErr { ApiErr::new(403, "Disabled in demo mode") }
fn index(list: &[Value], key: &str, id: &Value) -> ApiResult<usize> {
    list.iter().position(|r| !id.is_null() && &r[key] == id).ok_or_else(missing)
}
fn remove(v: &mut Value, key: &str, id: &Value) -> ApiResult<()> {
    let list = rows(v);
    let i = index(list, key, id)?;
    list.remove(i);
    Ok(())
}
// Fixture folder names can themselves contain slashes (including /HOME).
fn trim_tree(node: &mut Value, path: &str, size: u64) -> bool {
    let Some(kids) = node["kids"].as_array_mut() else { return false };
    let Some(i) = kids.iter().position(|k| path == k.str_of("n") ||
        path.strip_prefix(k.str_of("n")).is_some_and(|rest| rest.starts_with('/'))) else { return false };
    let name = kids[i].str_of("n").to_owned();
    if path == name { kids.remove(i); }
    else if !trim_tree(&mut kids[i], &path[name.len() + 1..], size) { return false; }
    node["s"] = json!(node["s"].as_u64().unwrap_or(0).saturating_sub(size));
    true
}
fn clear_alerts(items: &mut Value, key: &str, id: &Value) {
    if id.is_null() { return; }
    rows(items).retain(|a| &a["subject"][key] != id && !a["subjects"].as_array().is_some_and(|v| v.iter().any(|s| &s[key] == id)));
}
fn container_state(c: &mut Value, op: &str) {
    let stop = op == "stop";
    c["state"] = json!(if stop { "exited" } else { "running" });
    c["status"] = json!(if stop { "Exited (0) just now" } else { "Up just now" });
    c["lastUsed"] = json!(T0 as i64);
    if stop { c["stats"] = Value::Null; }
}
fn change_stack(list: &mut Vec<Value>, stack: &str, op: &str) -> ApiResult<()> {
    if !matches!(op, "start" | "stop" | "restart" | "down") { return Err(disabled()); }
    if stack.is_empty() || !list.iter().any(|c| c["project"] == stack) { return Err(missing()); }
    if op == "down" { list.retain(|c| c["project"] != stack); }
    else { for c in list.iter_mut().filter(|c| c["project"] == stack) { container_state(c, op); } }
    Ok(())
}

pub fn read_action(source: &str, name: &str) -> bool {
    matches!((source, name),
        ("home", "top" | "usage" | "usageInfo" | "usageClear" | "usageReveal" | "netKeep")
        | ("containers", "apps" | "appPlan" | "appFolder" | "appInstall" | "appProgress" | "appCancel" | "appSecrets" | "appUninstall")
        | ("jobs", "detail" | "probe" | "which" | "complete" | "dryrun" | "name" | "recipes" | "recipeCheck" | "recipeTry")
        | ("machines", "usage" | "portPhone" | "portHealth" | "disk" | "diskScan" | "diskStop")
        | ("storage", "tree" | "large" | "clean")
        | ("k8s", "fetch" | "object" | "namespaces" | "probe" | "clusters" | "clusterPlan"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn times_follow_the_clock_and_paths_follow_home() {
        let v = shift(&json!({ "at": T0 - 60_000.0, "size": 2.4e9, "cwd": "/HOME/code/x", "cmd": "cd /HOME/a && ls" }), 1_000_000.0, "/Users/me");
        assert_eq!(v, json!({ "at": 940_000, "size": 2.4e9, "cwd": "/Users/me/code/x", "cmd": "cd /Users/me/a && ls" }));
        assert_eq!(shift(&json!({"start":3999999990_i64,"finishedAt":3999999999_i64,"mem":4000000000_i64}), 100000.0, ""), json!({"start":90,"finishedAt":99,"mem":4000000000_i64}));
        let (snap, health) = ports(get("ports"));
        assert_eq!(snap.ports.len(), 9);
        assert!(snap.ports.iter().all(|p| p["runtimeName"].is_string() && p.get("_health").is_none()));
        assert_eq!(health[&5432], "unreachable");
        let s = get("sessions");
        assert!(s["sessions"][0]["lastActive"].as_i64().unwrap() > now_ms() - 60_000);
    }
}

#[cfg(test)]
#[test]
fn pretend_actions_change_only_this_demo_instance() {
    let d = DemoData::default();
    let act = |src, op, params| d.action(src, op, &params).unwrap();
    let container = d.get("containers")["containers"][0]["id"].clone();
    act("containers", "stop", json!({"id":container}));
    assert_eq!(d.get("containers")["containers"][0]["state"], "exited");
    act("containers", "restart", json!({"id":container}));
    assert_eq!(d.get("containers")["containers"][0]["state"], "running");
    for (src, op, params, key, list) in [
        ("sessions", "kill", json!({"id":"docs","mux":"tmux"}), "sessions", "sessions"),
        ("coding", "stop", json!({"pid":"41200"}), "coding", "agents"),
        ("apps", "quit", json!({"pid":"1118"}), "apps", "apps"),
    ] {
        let before = d.get(key)[list].as_array().unwrap().len();
        act(src, op, params.clone());
        assert_eq!(d.get(key)[list].as_array().unwrap().len(), before - 1);
        assert!(d.action(src, op, &params).is_err());
    }
    let edge = json!({"id":"c3d4e5f6a1b2"});
    let version = |d: &DemoData| d.get("machines")["machines"][2]["snap"]["version"].clone();
    d.agent_updated(&edge["id"]);
    assert_eq!(version(&d), "0.1.0");
    d.lock()["machines"]["machines"][2]["updateAt"] = json!(1);
    assert_eq!(version(&d), d.get("machines")["latestAgentVersion"]);
    assert_eq!(d.action("machines", "act", &json!({"id":edge["id"],"action":"agent-update"})).unwrap_err().status, 403);
    let p = json!({"id":"build:1"});
    let size = act("storage", "run", p.clone())["freed"].as_u64().unwrap();
    assert_eq!(d.get("storage")["scan"]["scanned"].as_u64(), Some(data()["storageTree"]["s"].as_u64().unwrap() - size));
    assert!(d.action("storage", "run", &p).is_err());
    assert_eq!(DemoData::default().get("storageClean"), get_frozen("storageClean"));
    act("jobs", "run", json!({"id":"d1"}));
    assert!(d.get("jobs")["jobs"][0]["pid"].is_number());
    // a server: its port is taken, the one in the way goes, it runs, it stops
    let web = format!("{}/code/storefront/apps/web", home().display()); // "/" on Windows too, like the demo's own
    let mut start = json!({"dir":web, "command":"pnpm run dev"});
    let held = act("servers", "start", start.clone())["conflict"].clone();
    assert_eq!((held["port"].as_u64(), held["pid"].as_str()), (Some(3000), Some("41388")));
    start["stop"] = held;
    let id = act("servers", "start", start)["id"].clone();
    let port = |d: &DemoData| d.get("ports").as_array().unwrap().iter().filter(|p| p["port"] == 3000).map(|p| p["run"].clone()).collect::<Vec<_>>();
    assert_eq!(port(&d), [id.clone()]);
    act("servers", "stop", json!({"id":id}));
    assert!(port(&d).is_empty());
    act("servers", "remove", json!({"id":id}));
    assert!(d.action("servers", "log", &json!({"id":id})).is_err());
    assert_eq!(d.action("newSource", "execute", &json!({})).unwrap_err().status, 403);
}
