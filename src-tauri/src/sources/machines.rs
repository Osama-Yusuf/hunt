//! Machines tab: your servers running hunt-agent (agent/ in this repo).
//!
//! Trust: Hunt has its own P-256 key (made once with the system's openssl). The install
//! command carries its fingerprint and a one-time token. At pairing, the agent proves it
//! holds that token, bound to its own certificate (see agent/identity.go); Hunt keeps
//! that certificate and from then on talks only to it. No passwords, no certificate authority.
//!
//! Everything lives outside the app bundle, so updates keep it (the same files the Node app wrote):
//!   ~/Library/Application Support/Hunt/master-key.pem   (0600)
//!   ~/Library/Application Support/Hunt/machines.json    (0600)
use crate::sources::home::{leak, runaway, Sample, MIN};
use crate::sources::TermSpec;
use crate::state::Ctx;
use crate::util::{find_bin, home, now_ms, run, secs, ApiErr, ApiResult, Get};
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::webview::cookie::time::{format_description::well_known::Rfc3339, OffsetDateTime};

pub mod pin;
mod disk;
mod history;
#[cfg(not(target_os = "macos"))]
#[path = "../other/machines.rs"]
mod elsewhere;
#[cfg(not(target_os = "macos"))]
use elsewhere::{hostname, ssh};
#[cfg(target_os = "macos")]
fn ssh() -> &'static str { "/usr/bin/ssh" }
pub(crate) use history::{Answer, Reading};

// call doubles this to 300 s, beyond the agent’s 240 s prune plus 10 s to write the reply.
const PRUNE_REQUEST_TIMEOUT: Duration = Duration::from_secs(150);
const KEEP: i64 = 15 * 60 * 1000;
// what people compare by eye: the agent prints the same groups when it installs (agent keyCode)
const INSTALLER_RESOURCE: &str = "agent/migration/v2/install-agent.sh";
const READY: &str = "hunt-install";
/// {key} is the paired agent's key: a login that reaches another machine must not update that one instead.
const UPDATE_COMMAND: &str = concat!(r#"sh -c 'if [ "$(id -u)" = 0 ]; then set --; elif command -v sudo >/dev/null; then set -- sudo; elif command -v doas >/dev/null; then set -- doas; "#,
    r#"else echo "Updating needs root: connect as root, or install sudo or doas, then try again" >&2; exit 1; fi; "#,
    // Root must not run a binary that another account could swap. Like the agent's checkUpdaterBinary, except that
    // the folders may also belong to the login itself (Homebrew on Intel Macs): it is the one typing the sudo password.
    r#"b=/usr/local/bin/hunt-agent; if [ "$(uname)" = Darwin ]; then g=80; else g=50; fi; if [ -z "$(find "$b" -prune -type f -user root ! -perm -020 ! -perm -002 2>/dev/null)" ] || "#,
    r#"[ -n "$(find / /usr /usr/local /usr/local/bin -prune \( -type l -o ! -user root ! -user "$(id -u)" -o -perm -002 -o -perm -020 ! -group 0 ! -group "$g" \) 2>&1)" ]; then "#,
    r#"echo "$b is missing or can be changed by someone other than root, so Hunt did not run it as root. Check it on this machine first." >&2; exit 1; fi; "#,
    r#"echo "$ $* $b update"; exec "$@" sh -c "s=\$(\$0 status) || exit 1; case \$s in *\"\$1\"*) exec \$0 update;; esac; "#,
    r#"echo This login reaches a different machine than the one paired with Hunt. Check who to connect as. >&2; exit 1" "$b" "{key}"'"#);
static PORT_CHECKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
const SCOPES: [&str; 5] = ["system", "processes", "ports", "containers", "actions"];
const COLORS: [&str; 6] = ["#60a5fa", "#a78bfa", "#34d399", "#f472b6", "#fbbf24", "#22d3ee"];
// Coding agents on a machine: CPU is the only signal, a remote agent has no hooks
const AGENTS: [&str; 7] = ["claude", "codex", "gemini", "aider", "opencode", "amp", "cursor-agent"];

fn action_label(a: &str) -> Option<&'static str> {
    Some(match a {
        "process-stop" | "container-stop" | "stack-stop" => "Stop",
        "process-hup" => "Send reload signal (SIGHUP) to",
        "docker-prune-images" => "Remove unused images",
        "docker-prune-dangling" => "Remove dangling images",
        "docker-prune-build" => "Remove unused build cache",
        "docker-prune-containers" => "Remove stopped containers",
        "agent-update" => "Update agent",
        "process-kill" => "Force quit",
        "container-start" | "stack-start" => "Start",
        "container-restart" | "stack-restart" => "Restart",
        _ => return None,
    })
}

fn bad(msg: impl Into<String>) -> ApiErr { ApiErr::bad(msg) }
fn re(p: &str) -> regex_lite::Regex { regex_lite::Regex::new(p).unwrap() }

/// A process action's target. The page sends `pid:start`, so a pid that went to another process
/// since is refused. Agents from before `pidStart` only know the pid: for them this look is the check.
fn process_target<'a>(target: &'a str, snap: &Value) -> ApiResult<&'a str> {
    let Some((pid, start)) = target.split_once(':') else { return Ok(target) };
    let start: i64 = start.parse().map_err(|_| bad("Invalid process"))?;
    let now = ["processes", "ports"].iter().flat_map(|k| snap[*k].as_array().into_iter().flatten())
        .find(|p| p["pid"].as_i64().is_some_and(|n| n.to_string() == pid)).and_then(|p| p["start"].as_i64()).filter(|s| *s > 0);
    // the agent works it out from its clock, so two readings can be a second or two apart
    if now.is_some_and(|s| (s - start).abs() > 2) { return Err(ApiErr::gone("That process has ended, and its PID now belongs to another one")); }
    Ok(if snap["pidStart"] == true { target } else { pid })
}

pub fn key_code(fp: &str) -> String {
    let s: String = fp.chars().take(16).collect::<String>().to_uppercase();
    s.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ")
}

pub fn sha256_hex(b: &[u8]) -> String { Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect() }
fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 { return None; }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}
pub(crate) fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    #[cfg(target_os = "macos")]
    unsafe { libc::arc4random_buf(b.as_mut_ptr() as *mut _, n) };
    #[cfg(not(target_os = "macos"))]
    elsewhere::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ── clean: an agent's snapshot rebuilt from the schema ───────────────
// An agent is only as trustworthy as the server it runs on: numbers become numbers, strings
// become short strings, lists are capped, so nothing a hostile server sends reaches the UI or
// the rules in a shape we didn't expect.

/// Coerce numbers, booleans, trimmed decimal or hex strings, and single-scalar arrays.
/// Other inputs and non-finite results become zero.
fn finite_number(x: &Value) -> f64 {
    let v = match x {
        Value::Number(v) => v.as_f64().unwrap_or(0.0),
        Value::Bool(b) => *b as u8 as f64,
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { 0.0 }
            else if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                if h.bytes().all(|b| b.is_ascii_hexdigit()) { i64::from_str_radix(h, 16).map(|v| v as f64).unwrap_or(f64::NAN) } else { f64::NAN }
            }
            else if t.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b)) { t.parse().unwrap_or(f64::NAN) }
            else { f64::NAN }
        }
        Value::Array(a) if a.is_empty() => 0.0,
        Value::Array(a) if a.len() == 1 && !a[0].is_object() && !a[0].is_array() => finite_number(&a[0]),
        _ => f64::NAN,
    };
    if v.is_finite() { v } else { 0.0 }
}
/// A number as JS writes it: 12, not 12.0
fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9e15 { json!(x as i64) } else { json!(x) }
}
/// Encode the coerced number using the same integer representation as the snapshot.
fn json_number(x: &Value) -> Value { num(finite_number(x)) }
fn int(x: &Value) -> f64 { finite_number(x).trunc() }
/// Keep at most `max` Unicode scalar values. Non-strings become empty strings.
fn bounded_text(x: &Value, max: usize) -> Value { json!(x.as_str().map(|s| s.chars().take(max).collect::<String>()).unwrap_or_default()) }
/// Inspect the first `max` array entries and convert only objects and arrays.
/// A non-array input produces an empty list.
fn bounded_records(x: &Value, max: usize, f: impl Fn(&Value) -> Value) -> Value {
    json!(x.as_array().map(|a| a.iter().take(max).filter(|o| o.is_object() || o.is_array()).map(&f).collect::<Vec<_>>()).unwrap_or_default())
}
fn obj(x: &Value) -> Option<&Value> { x.is_object().then_some(x) }

pub fn clean(b: &Value) -> Option<Value> {
    let b = obj(b)?;
    let mut o = Map::new();
    o.insert("updater".into(), json!(b["updater"] == json!(true)));
    o.insert("pidStart".into(), json!(b["pidStart"] == json!(true)));
    o.insert("huntAgent".into(), json!(b["binary"] == "hunt-agent"));
    o.insert("legacyInstall".into(), json!(b["legacyInstall"] == true || b["binary"] == crate::migration::OLD_AGENT || b["binary"].is_null()));
    o.insert("version".into(), bounded_text(&b["version"], 32));
    o.insert("at".into(), json_number(&b["at"]));
    o.insert("uptime".into(), json_number(&b["uptime"]));
    o.insert("scope".into(), json!(obj(&b["scope"]).map(|x| ["processes", "ports", "containers", "actions", "terminal"].iter()
        .map(|k| (k.to_string(), json!(x[*k] == json!(true)))).collect::<Map<_, _>>()).unwrap_or_default()));
    if let Some(h) = obj(&b["host"]) {
        o.insert("host".into(), json!({ "hostname": bounded_text(&h["hostname"], 64), "os": bounded_text(&h["os"], 16), "distro": bounded_text(&h["distro"], 64), "distroId": bounded_text(&h["distroId"], 16),
            "kernel": bounded_text(&h["kernel"], 64), "arch": bounded_text(&h["arch"], 16), "cpuModel": bounded_text(&h["cpuModel"], 96), "cores": json_number(&h["cores"]), "memTotal": json_number(&h["memTotal"]),
            "bootTime": json_number(&h["bootTime"]), "virt": bounded_text(&h["virt"], 16), "model": bounded_text(&h["model"], 96), "machineId": bounded_text(&h["machineId"], 64) }));
    }
    if let Some(c) = obj(&b["cpu"]) {
        let load: Vec<Value> = c["load"].as_array().map(|a| a.iter().take(3).map(json_number).collect()).unwrap_or_default();
        o.insert("cpu".into(), json!({ "usage": json_number(&c["usage"]), "load": load }));
    }
    if let Some(m) = obj(&b["mem"]) {
        let mut mem = json!({ "total": json_number(&m["total"]), "used": json_number(&m["used"]), "available": json_number(&m["available"]), "swapTotal": json_number(&m["swapTotal"]), "swapUsed": json_number(&m["swapUsed"]) });
        if !m["cache"].is_null() { mem["cache"] = json_number(&m["cache"]); }
        o.insert("mem".into(), mem);
    }
    let bounded = |x: &Value, cap: f64| num(finite_number(x).clamp(0.0, cap));
    let bytes = |x: &Value| bounded(x, 9_007_199_254_740_991.0);
    let stamp = |x: &Value| bounded(x, 253_402_300_799.0);
    o.insert("services".into(), bounded_records(&b["services"], 40, |v| json!({ "name": bounded_text(&v["name"], 256), "mem": bytes(&v["mem"]),
        "cpu": bounded(&v["cpu"], 6_553_600.0), "pids": bounded(&v["pids"], i32::MAX as f64) })));
    o.insert("diskIO".into(), obj(&b["diskIO"]).map(|v| json!({"read": bytes(&v["read"]), "write": bytes(&v["write"])})).unwrap_or(Value::Null));
    o.insert("dockerDisk".into(), obj(&b["dockerDisk"]).map(|v| Value::Object(["images","containers","buildCache"].into_iter()
        .map(|k| (k.into(), json!({"total": bytes(&v[k]["total"]), "reclaimable": bytes(&v[k]["reclaimable"])}))).collect())).unwrap_or(Value::Null));
    o.insert("disks".into(), bounded_records(&b["disks"], 32, |d| json!({ "mount": bounded_text(&d["mount"], 128), "fs": bounded_text(&d["fs"], 32), "total": json_number(&d["total"]), "used": json_number(&d["used"]) })));
    o.insert("net".into(), bounded_records(&b["net"], 32, |i| json!({ "name": bounded_text(&i["name"], 32), "rx": json_number(&i["rx"]), "tx": json_number(&i["tx"]), "virtual": i["virtual"] == true,
        "addrs": i["addrs"].as_array().map(|a| a.iter().take(16).map(|x| bounded_text(x, 64)).collect::<Vec<_>>()).unwrap_or_default() })));
    o.insert("processes".into(), bounded_records(&b["processes"], 64, |p| json!({ "pid": num(int(&p["pid"])), "ppid": bounded(&p["ppid"], i32::MAX as f64), "start": stamp(&p["start"]), "name": bounded_text(&p["name"], 64), "user": bounded_text(&p["user"], 32), "cpu": json_number(&p["cpu"]), "mem": json_number(&p["mem"]) })));
    o.insert("ports".into(), bounded_records(&b["ports"], 256, |p| {
        let mut v = json!({ "port": num(int(&p["port"])), "proto": bounded_text(&p["proto"], 8), "addr": bounded_text(&p["addr"], 64), "user": bounded_text(&p["user"], 32), "name": bounded_text(&p["name"], 64) });
        v["unit"] = bounded_text(&p["unit"], 128);
        let pid = int(&p["pid"]);
        if pid != 0.0 {
            v["pid"] = num(pid);
            v["start"] = stamp(&p["start"]);
            v["cpu"] = bounded(&p["cpu"], 6_553_600.0);
            v["mem"] = bytes(&p["mem"]);
        }
        v
    }));
    o.insert("containers".into(), bounded_records(&b["containers"], 256, |c| json!({ "id": bounded_text(&c["id"], 128), "name": bounded_text(&c["name"], 128), "image": bounded_text(&c["image"], 200),
        "state": json!(bounded_text(&c["state"], 16).as_str().unwrap().chars().filter(|x| x.is_ascii_lowercase()).collect::<String>()), "status": bounded_text(&c["status"], 64),
        "ports": bounded_records(&c["ports"], 256, |p| json!({ "publicPort": num(int(&p["publicPort"])), "type": bounded_text(&p["type"], 8), "ip": bounded_text(&p["ip"], 64) })),
        "created": json_number(&c["created"]), "finishedAt": stamp(&c["finishedAt"]), "project": bounded_text(&c["project"], 64), "service": bounded_text(&c["service"], 64), "dir": bounded_text(&c["dir"], 256),
        "cpu": json_number(&c["cpu"]), "mem": json_number(&c["mem"]), "limit": json_number(&c["limit"]), "rx": json_number(&c["rx"]), "tx": json_number(&c["tx"]) })));
    o.insert("errors".into(), json!(b["errors"].as_array().map(|a| a.iter().take(16).map(|e| bounded_text(e, 200)).collect::<Vec<_>>()).unwrap_or_default()));
    Some(Value::Object(o))
}

// ── Docker over your SSH ─────────────────────────────────────────────
// A shell in a container, or `compose pull && up -d` for a stack. Names and paths come from
// the agent's snapshot, so each is checked against a strict pattern and single-quoted before
// it reaches the remote shell. Plain docker first, sudo docker if this user can't reach the
// daemon (the prompt shows in the terminal).
const DOCKER: &str = r#"D=docker; $D info >/dev/null 2>&1 || D="sudo docker"; if $D compose version >/dev/null 2>&1; then C="$D compose"; else C="${D%docker}docker-compose"; fi;"#;
fn sq(v: &str) -> String { format!("'{}'", v.replace('\'', "'\\''")) }

pub fn docker_command(containers: &[Value], kind: &str, target: &str) -> ApiResult<String> {
    match kind {
        "container-shell" => {
            let c = containers.iter().find(|x| x.str_of("id") == target).filter(|c| re("^[0-9a-f]{12,64}$").is_match(c.str_of("id"))).ok_or_else(|| bad("That container is gone"))?;
            if c.str_of("state") != "running" { return Err(bad(format!("{} isn't running", c.str_of("name")))); }
            let id = c.str_of("id");
            Ok(format!("{DOCKER} $D exec {id} sh -c 'exit 0' >/dev/null 2>&1 || {{ echo \"{} has no shell: its image ships without one.\"; exit 1; }}; exec $D exec -it {id} sh -c 'command -v bash >/dev/null 2>&1 && exec bash || exec sh'", &id[..12]))
        }
        "stack-update" => {
            let c = containers.iter().find(|x| x.str_of("project") == target && !x.str_of("dir").is_empty())
                .filter(|c| re("^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,63}$").is_match(c.str_of("project"))).ok_or_else(|| bad("That stack is gone"))?;
            let (dir, project) = (c.str_of("dir"), c.str_of("project"));
            if !re(r"^/[A-Za-z0-9_./@+ -]{0,255}$").is_match(dir) { return Err(bad(format!("Can't update from {dir}: unusual folder name"))); }
            Ok(format!("{DOCKER} cd {} && $C -p {} pull && $C -p {} up -d && echo && echo \"Updated {project}.\"", sq(dir), sq(project), sq(project)))
        }
        _ => Err(bad("Unknown terminal")),
    }
}

/// The first character as people see it: an emoji with its skin tone, flag pair or ZWJ parts
/// (Intl.Segmenter's grapheme in the JS), cut to 16 UTF-16 units like `.slice(0, 16)`.
/// ponytail: the emoji rules only, not all of UAX #29; enough for one emoji or one letter.
pub fn first_grapheme(s: &str) -> String {
    let mut it = s.chars().peekable();
    let Some(first) = it.next() else { return String::new() };
    let mut g = vec![first];
    let regional = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
    let extend = |c: char| matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{20E3}' | '\u{E0020}'..='\u{E007F}' | '\u{0300}'..='\u{036F}');
    if regional(first) { if let Some(&c) = it.peek() { if regional(c) { g.push(c); it.next(); } } }
    while let Some(&c) = it.peek() {
        if extend(c) { g.push(c); it.next(); }
        else if c == '\u{200D}' { g.push(c); it.next(); if let Some(x) = it.next() { g.push(x); } }
        else { break; }
    }
    let mut out = String::new();
    let mut units = 0;
    for c in g { units += c.len_utf16(); if units > 16 { break; } out.push(c); }
    out
}

// ── state ────────────────────────────────────────────────────────────
pub struct Master { pub key: String, pub cert: String, pub fp: String, pub action_key: Option<String> }

#[derive(Clone, Copy, Default)]
struct Hist { t: i64, cpu: f64, mem: f64, rx: f64, tx: f64 }

#[derive(Default, Clone, Copy)]
struct AgentSt { first_seen: i64, busy_since: Option<i64>, idle_since: Option<i64>, finished_at: Option<i64> }

#[derive(Default)]
struct Live {
    minute_at: Option<i64>,
    pruned: (i64, u64),
    snap: Option<Value>,
    at: Option<i64>,
    error: Option<String>,
    hist: Vec<Hist>,
    procs: HashMap<String, Vec<Sample>>,
    agents: HashMap<i64, AgentSt>,
    client: Option<reqwest::Client>,
    /// the last minute's answer, kept only while alerts want it
    reading: Option<Reading>,
}

impl Live {
    /// (untrusted, online): a different key on that address is never "online", however recent the last good answer
    fn trust(&self, now: i64) -> (bool, bool) {
        let untrusted = self.error.as_deref().is_some_and(|e| e.contains("key changed"));
        (untrusted, !untrusted && self.at.is_some_and(|a| now - a < 15_000))
    }
}

// Public half of the agent release key (agent/install-agent.sh RELEASE_KEY, raw Ed25519).
const AGENT_RELEASE_KEY: &str = "8OsF35ZXs2TgwqZ/YYrV+qP9IsJgQrTOUc6DjwwpSBs=";
static MANIFEST_LOGGED: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

#[derive(Debug)]
enum ManifestErr {
    Transient(String), // network, 5xx: keep the cached release
    Rejected(String),  // a release every agent would refuse: drop the badge
}
use ManifestErr::{Rejected, Transient};

fn status_err(code: u16) -> ManifestErr {
    if matches!(code, 404 | 410) { Rejected(format!("http {code}")) } else { Transient(format!("http {code}")) }
}

// GET with a body cap, like the agent's fetch.
async fn get_capped(http: &reqwest::Client, url: &str, cap: usize) -> Result<Vec<u8>, ManifestErr> {
    let net = |_| Transient("network".into());
    let mut res = http.get(url).send().await.map_err(net)?;
    if !res.status().is_success() { return Err(status_err(res.status().as_u16())); }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(net)? {
        body.extend_from_slice(&chunk);
        if body.len() > cap { return Err(Rejected("too large".into())); }
    }
    Ok(body)
}

// Verified signature plus a parseable, unexpired `expires`.
fn check_manifest(body: &[u8], sig: &[u8], now: i64) -> Result<Value, ManifestErr> {
    let m = verified_manifest(body, sig, AGENT_RELEASE_KEY).ok_or_else(|| Rejected(format!("bad sig {}", sha256_hex(body))))?;
    let expires = m["expires"].as_str().and_then(|e| OffsetDateTime::parse(e, &Rfc3339).ok());
    match expires {
        Some(d) if (d.unix_timestamp_nanos() / 1_000_000) as i64 > now => Ok(m),
        _ => Err(Rejected("missing or expired expires".into())),
    }
}

async fn fetch_agent_manifest(http: &reqwest::Client) -> Result<Value, ManifestErr> {
    const REPO: &str = "https://github.com/Osama-Yusuf/hunt/releases";
    // Resolve the tag once so the manifest and its .sig come from the same release.
    let latest = http.get(format!("{REPO}/latest")).send().await.map_err(|_| Transient("network".into()))?;
    if !latest.status().is_success() { return Err(status_err(latest.status().as_u16())); }
    let tag = latest.url().path().rsplit_once("/tag/").map(|(_, t)| t.to_owned()).ok_or_else(|| Transient("no release tag".into()))?;
    let url = format!("{REPO}/download/{tag}/agent-manifest.json");
    let sig_url = format!("{url}.sig");
    let (body, sig) = tokio::join!(get_capped(http, &url, 1 << 20), get_capped(http, &sig_url, 4096));
    check_manifest(&body?, &sig?, now_ms())
}

/// Signature check only (check_manifest adds expiry), same as the agent's verifyManifest: base64 Ed25519 over the exact manifest bytes.
fn verified_manifest(body: &[u8], sig: &[u8], key_b64: &str) -> Option<Value> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let key = b64.decode(key_b64).ok()?;
    let sig = b64.decode(String::from_utf8_lossy(sig).trim()).ok()?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(body, &sig).ok()?;
    serde_json::from_slice(body).ok()
}

#[derive(Default)]
struct AgentReleaseCache {
    release: Option<(String, i64)>, // version and manifest expiry in Unix milliseconds
    refresh_at: i64,
    refreshing: bool,
}

impl AgentReleaseCache {
    fn poll(&mut self, now: i64) -> (Option<String>, bool) {
        if self.release.as_ref().is_some_and(|(_, expires)| now >= *expires) { self.release = None; }
        let version = self.release.as_ref().map(|(v, _)| v.clone());
        let refresh = !self.refreshing && now >= self.refresh_at;
        if refresh { self.refreshing = true; }
        (version, refresh)
    }

    fn apply(&mut self, res: Result<Value, ManifestErr>, now: i64) {
        let mut logged = MANIFEST_LOGGED.lock().unwrap();
        match res {
            Ok(m) => { logged.clear(); return self.store(Some(m), now); }
            Err(Transient(r)) => if logged.insert(r.clone()) { eprintln!("agent-manifest.json: {r}: keeping cached agent release"); },
            Err(Rejected(r)) => {
                self.release = None;
                if logged.insert(r.clone()) { eprintln!("agent-manifest.json: {r}: hiding agent updates"); }
            }
        }
        self.store(None, now);
    }

    fn store(&mut self, manifest: Option<Value>, now: i64) {
        if let Some((version, expires)) = manifest.and_then(|m| {
            let date = OffsetDateTime::parse(m["expires"].as_str()?, &Rfc3339).ok()?;
            let expires = (date.unix_timestamp_nanos() / 1_000_000) as i64;
            (now < expires).then_some((m["version"].as_str()?.to_owned(), expires))
        }) {
            self.release = Some((version, expires));
            self.refresh_at = expires.min(now + 6 * 3_600_000);
        } else {
            self.refresh_at = now + 300_000;
        }
        self.refreshing = false;
    }
}

#[derive(Default)]
pub struct Machines {
    paired: Arc<Mutex<Option<Arc<[Value]>>>>,
    /// machines waiting to pair, by id: the attempt under way, and what the last one said
    pairing: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    notes: Arc<Mutex<HashMap<String, String>>>,
    master: Mutex<Option<Arc<Master>>>,
    live: Mutex<HashMap<String, Live>>,
    agent_release: Arc<Mutex<AgentReleaseCache>>,
    disk: Mutex<Option<disk::Kept>>,
}

struct Paths { dir: PathBuf, key: PathBuf, cert: PathBuf, file: PathBuf, pics: PathBuf, action_key: PathBuf }
fn paths(data: &Path) -> Paths {
    Paths { dir: data.into(), key: data.join("master-key.pem"), cert: data.join("master-cert.pem"), file: data.join("machines.json"),
        pics: data.join("pictures"), action_key: data.join("action-key.blob") }
}

#[cfg(windows)] // the user's own folder is closed to others already
pub(crate) fn mkdir(d: &Path) -> std::io::Result<()> { std::fs::create_dir_all(d) }
#[cfg(not(windows))]
pub(crate) fn mkdir(d: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)
}
pub(crate) use crate::util::write_private;

fn load(data: &Path) -> Vec<Value> { read_list(&paths(data).file).unwrap_or_default() }
fn read_list(file: &Path) -> Option<Vec<Value>> { serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok() }
fn save(c: &Ctx, list: &[Value]) -> ApiResult<()> {
    if c.demo { return Ok(()); } // the demo never touches your real machines
    save_locked(&c.data, list, &mut c.sources.machines.paired.lock().unwrap())
}
fn save_locked(dir: &Path, list: &[Value], paired: &mut Option<Arc<[Value]>>) -> ApiResult<()> {
    let p = paths(dir);
    let tmp = p.file.with_extension("json.tmp");
    if p.file.exists() && read_list(&p.file).is_none() { crate::settings::keep_unreadable(&p.file); } // the pairings in it may be worth saving
    mkdir(&p.dir).and_then(|_| write_private(&tmp, serde_json::to_string_pretty(list).unwrap().as_bytes())).and_then(|_| std::fs::rename(&tmp, &p.file))
        .and_then(|_| if cfg!(windows) { Ok(()) } else { std::fs::File::open(&p.dir)?.sync_all() }) // Windows opens no folders
        .map_err(|e| ApiErr::new(500, format!("Could not save your machines: {e}")))?;
    *paired = Some(history::paired(list));
    Ok(())
}
fn merge_pairings(list: &mut [Value], results: Vec<(Value, Value)>) {
    for (before, paired) in results {
        let Some(m) = list.iter_mut().find(|m| ["id", "host", "port", "token", "agentFp"]
            .iter().all(|key| m[*key] == before[*key])) else { continue };
        for key in ["agentFp", "agentCert", "pairedAt", "confirmed", "token"] {
            if let Some(value) = paired.get(key) { m[key] = value.clone(); }
            else { m.as_object_mut().unwrap().remove(key); }
        }
    }
}

fn find<'a>(list: &'a mut [Value], id: &str) -> ApiResult<&'a mut Value> {
    list.iter_mut().find(|m| m.str_of("id") == id).ok_or_else(|| ApiErr::gone("That machine is gone"))
}
fn default_name(host: &str) -> &str {
    let addr = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
    if addr.parse::<std::net::IpAddr>().is_ok() { host } else { host.split('.').next().unwrap_or(host) }
}
fn ssh_target(m: &Value, config: impl FnOnce() -> String) -> String {
    let (ssh, host) = (m.str_of("ssh"), m.str_of("host"));
    if !ssh.is_empty() { return ssh.into(); }
    let mut matches = ssh_config_hosts(&config()).into_iter().filter(|(h, _)| h.eq_ignore_ascii_case(host));
    match (matches.next(), matches.next()) { (Some((_, alias)), None) => alias, _ => host.into() }
}

fn ssh_config() -> String { std::fs::read_to_string(home().join(".ssh/config")).unwrap_or_default() }

fn has(m: &Value, k: &str) -> bool { m.get(k).is_some_and(|v| !v.is_null() && v != &json!("") && v != &json!(false)) }

#[cfg(target_os = "macos")]
fn hostname() -> String {
    let mut b = [0u8; 256];
    unsafe { libc::gethostname(b.as_mut_ptr() as *mut _, b.len()) };
    String::from_utf8_lossy(&b[..b.iter().position(|x| *x == 0).unwrap_or(0)]).into_owned()
}

/// The Touch ID key in the Secure Enclave (native/hunt-key.swift); signs every action.
/// 45 s for the finger: the signed action itself expires 60 s after it's made.
async fn keytool(c: &Ctx, args: &[&str], input: Option<&str>) -> ApiResult<String> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = tokio::process::Command::new(c.res.join("native/hunt-key"));
    cmd.args(args).kill_on_drop(true).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| ApiErr::new(500, format!("Touch ID key: {e}")))?;
    let mut stdin = child.stdin.take().unwrap();
    if let Some(i) = input { let _ = stdin.write_all(i.as_bytes()).await; }
    drop(stdin);
    match tokio::time::timeout(secs(45), child.wait_with_output()).await {
        Err(_) => Err(ApiErr::new(409, "Touch ID wasn't confirmed in time")),
        Ok(Err(e)) => Err(ApiErr::new(500, format!("Touch ID key: {e}"))),
        Ok(Ok(o)) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Ok(Ok(o)) if o.status.code() == Some(2) => Err(ApiErr::new(409, "Cancelled")),
        Ok(Ok(o)) => {
            let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err(ApiErr::new(500, format!("Touch ID key: {}", if e.is_empty() { format!("exit {}", o.status.code().unwrap_or(-1)) } else { e })))
        }
    }
}

/// What a call to an agent answered
struct Resp { status: u16, body: Option<Value>, peer: Option<Vec<u8>> }

fn url(m: &Value, path: &str) -> String {
    let host = m.str_of("host");
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    format!("https://{host}:{}{path}", m["port"].as_u64().unwrap_or(7337))
}

/// One HTTPS call to an agent. After pairing, only the certificate it paired with is
/// accepted: its fingerprint is checked during the handshake, before a single byte is sent.
async fn call(client: &reqwest::Client, m: &Value, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Resp, String> {
    let mut req = client.request(method.parse().unwrap(), url(m, path)).timeout(timeout * 2); // a hard deadline, so a dripping server can't hold the poll
    if let Some(b) = body { req = req.header("Content-Type", "application/json").body(b.to_string()); }
    let mut res = req.send().await.map_err(|e| pin::describe(&e))?;
    let status = res.status().as_u16();
    let peer = res.extensions().get::<reqwest::tls::TlsInfo>().and_then(|i| i.peer_certificate()).map(<[u8]>::to_vec);
    let mut raw = vec![];
    while let Some(chunk) = res.chunk().await.map_err(|e| pin::describe(&e))? {
        raw.extend_from_slice(&chunk);
        if raw.len() > 4_000_000 { return Err("Answer too large".into()); }
    }
    Ok(Resp { status, body: serde_json::from_slice(&raw).ok(), peer })
}

/// A certificate's name holds 64 characters; openssl refuses a longer one, and some networks give long hostnames
fn subject(host: &str) -> String { format!("/CN={}", format!("hunt-master {host}").chars().take(64).collect::<String>()) }

const SSH: &str = r"^[a-zA-Z0-9_][a-zA-Z0-9_.@:-]{0,127}$";
const SESSION: &str = r"^[a-zA-Z0-9_][a-zA-Z0-9_.:-]{0,63}$";
const HOST: &str = r"^[a-zA-Z0-9]([a-zA-Z0-9.-]{0,251}[a-zA-Z0-9])?$|^\[?[0-9a-fA-F:.]+\]?$";

/// series for the page: up to 40 points, one decimal
fn series(h: &[f64]) -> Vec<f64> {
    let step = (h.len() / 40).max(1);
    h.iter().enumerate().filter(|(i, _)| i % step == 0 || *i == h.len() - 1).map(|(_, x)| (x * 10.0).round() / 10.0).collect()
}
fn last24(v: Vec<f64>) -> Vec<f64> { let s = v.len().saturating_sub(24); v[s..].to_vec() }

impl Machines {
    async fn master(&self, c: &Ctx) -> ApiResult<Arc<Master>> {
        if let Some(m) = self.master.lock().unwrap().clone() { return Ok(m); }
        let p = paths(&c.data);
        mkdir(&p.dir).map_err(|e| ApiErr::new(500, e.to_string()))?;
        let (new_key, new_cert) = (p.key.with_extension("pem.new"), p.cert.with_extension("pem.new"));
        // Hunt ended between the two moves below: finish them
        if p.key.exists() && !p.cert.exists() && !new_key.exists() && new_cert.exists() { let _ = std::fs::rename(&new_cert, &p.cert); }
        let exists = |path: &Path| path.try_exists().map_err(|e| ApiErr::new(500, format!("Could not access machine identity: {e}")));
        let (key_exists, cert_exists) = (exists(&p.key)?, exists(&p.cert)?);
        if key_exists != cert_exists { return Err(ApiErr::new(409, "Machine identity is incomplete. Restore the matching master key and certificate from backup.")); }
        if !key_exists {
            // made aside, then moved in together: half an identity would lock Machines for good
            #[cfg(not(target_os = "macos"))]
            elsewhere::identity(subject(&hostname()).trim_start_matches("/CN=")).map_err(|e| e.to_string())
                .and_then(|(k, ce)| write_private(&new_key, k.as_bytes()).and_then(|_| write_private(&new_cert, ce.as_bytes())).map_err(|e| e.to_string()))
                .map_err(|e| ApiErr::new(500, format!("Could not create Hunt's key: {e}")))?;
            #[cfg(target_os = "macos")]
            {
            let (k, ce) = (new_key.to_string_lossy().into_owned(), new_cert.to_string_lossy().into_owned());
            let r = run("/usr/bin/openssl", &["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
                "-pkeyopt", "ec_param_enc:named_curve", "-nodes", // LibreSSL's default spells the curve out, which Go rejects
                "-keyout", &k, "-out", &ce, "-days", "7300", "-subj", &subject(&hostname())], secs(10)).await;
            if r.code != 0 { return Err(ApiErr::new(500, format!("Could not create Hunt's key: {}", r.stderr))); }
            }
            let sync = |f: &Path| if cfg!(windows) { Ok(()) } else { std::fs::File::open(f)?.sync_all() }; // write_private did it there
            sync(&new_key).and_then(|_| sync(&new_cert)).and_then(|_| std::fs::rename(&new_key, &p.key))
                .and_then(|_| std::fs::rename(&new_cert, &p.cert).inspect_err(|_| { let _ = std::fs::remove_file(&p.key); }))
                .map_err(|e| ApiErr::new(500, format!("Could not save Hunt's key: {e}")))?;
        }
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        #[cfg(unix)]
        let _ = std::fs::set_permissions(&p.key, std::fs::Permissions::from_mode(0o600));
        let read = |f: &Path| std::fs::read_to_string(f).map_err(|e| ApiErr::new(500, e.to_string()));
        let (key, cert) = (read(&p.key)?, read(&p.cert)?);
        let fp = pin::pem_fingerprint(&cert).ok_or_else(|| ApiErr::new(500, "Hunt's certificate is unreadable"))?;
        let action_key = keytool(c, &["pubkey", &p.action_key.to_string_lossy()], None).await.ok();
        let m = Arc::new(Master { key, cert, fp, action_key });
        *self.master.lock().unwrap() = Some(m.clone());
        Ok(m)
    }

    /// The connection pinned to this machine's certificate, made once and kept alive
    fn client(&self, master: &Master, m: &Value) -> Result<reqwest::Client, String> {
        let id = m.str_of("id").to_string();
        if let Some(c) = self.live.lock().unwrap().get(&id).and_then(|l| l.client.clone()) { return Ok(c); }
        let c = pin::client(master, Some(m.str_of("agentFp")))?;
        self.live.lock().unwrap().entry(id).or_default().client = Some(c.clone());
        Ok(c)
    }

    /// The token never lands in a command line, where any user on that machine could read it
    /// from /proc: the shell keeps it in a variable and pipes it to the installer. Over SSH,
    /// Hunt types it into the terminal instead, so it's not in the remote command either.
    fn install_command(c: &Ctx, master: &Master, m: &Value, via_ssh: bool) -> ApiResult<String> {
        let scope: Vec<&str> = SCOPES.iter().copied().filter(|k| m["scope"][*k] == json!(true)).collect();
        let scope = if scope.is_empty() { "system".to_string() } else { scope.join(",") };
        let mut args = format!("--master {} --scope {scope} --port {}", master.fp, m["port"]);
        if m.str_of("networks") == "any" { args.push_str(" --networks any"); }
        if m["scope"]["actions"] == json!(true) { args.push_str(&format!(" --action-key {}", master.action_key.as_deref().unwrap_or("null"))); }
        Self::installer(c, &args, m.str_of("token"), via_ssh)
    }

    /// Moves an agent installed under the old name to Hunt's, keeping its key and settings
    fn reinstall_command(c: &Ctx, master: &Master, m: &Value, via_ssh: bool) -> ApiResult<String> {
        Self::installer(c, &format!("--reinstall {} --master {}", m.str_of("agentFp"), master.fp), "", via_ssh)
    }

    fn installer(c: &Ctx, args: &str, token: &str, via_ssh: bool) -> ApiResult<String> {
        let url = crate::migration::var("HUNT_INSTALL_URL").unwrap_or_else(|_| format!("https://github.com/Osama-Yusuf/hunt/releases/download/v{}/install-agent.sh", c.version));
        // the installer must hash to the copy we ship: a swapped file on GitHub, or anyone in between, fails before sudo runs anything
        Ok(Self::install_shell(&url, &installer_sha(&c.res)?, args, token, via_ssh))
    }

    fn install_shell(url: &str, sha: &str, args: &str, token: &str, via_ssh: bool) -> String {
        let run = format!(concat!(r#"d=$(mktemp -d) || exit 1; {{ curl -fsSLo "$d/i.sh" {url} || wget -qO "$d/i.sh" {url}; }} 2>/dev/null; "#,
            r#"if (sha256sum "$d/i.sh" 2>/dev/null || shasum -a 256 "$d/i.sh") | grep -q "^{sha} "; then "#,
            r#"if [ "$(id -u)" = 0 ]; then set -- sh; "#,
            r#"elif command -v sudo >/dev/null; then set -- sudo sh; elif command -v doas >/dev/null; then set -- doas sh; "#,
            r#"else echo "Installing needs root: log in as root, or install sudo or doas, then run this again" >&2; false; fi && "#,
            r#"printf "%s\n" "$t" | "$@" "$d/i.sh" {args}; "#,
            r#"else echo "Installer does not match the copy bundled with Hunt. Installation stopped." >&2; false; fi; "#,
            r#"rc=$?; rm -rf "$d"; exit "$rc""#), url=url, sha=sha, args=args);
        // Keep exits and positional parameters local, including when pasted interactively.
        if via_ssh && token.is_empty() { format!("sh -c 't=; {run}'") } // nothing secret to type in
        else if via_ssh { format!("sh -c 'stty -echo; printf \"\\033]0;{READY}\\007\"; IFS= read -r t; stty echo; {run}'") } else { format!("(t={token}; {run})") }
    }

    /// A pending machine: try to pair. Succeeds once the agent is installed and reachable.
    /// Ok(None) = paired; Ok(Some(note)) = not yet.
    async fn try_pair(master: &Master, m: &mut Value) -> ApiResult<Option<String>> {
        let token = m.str_of("token").to_string();
        let client = pin::client(master, None).map_err(|e| ApiErr::new(500, e))?;
        let hint: String = token.chars().take(8).collect();
        let r = match call(&client, m, "POST", "/v1/pair", Some(&json!({ "tokenHint": hint })), secs(3)).await {
            Ok(r) => r,
            Err(e) => return Ok(Some(if e == pin::REFUSED { "Waiting for the agent…".into() } else { e })),
        };
        if r.status != 200 {
            return Ok(Some(r.body.as_ref().and_then(|b| b["error"].as_str()).map(String::from).unwrap_or_else(|| format!("The agent answered {}", r.status))));
        }
        let Some(der) = r.peer else { return Ok(Some("The agent sent no certificate".into())) };
        let seen = sha256_hex(&der);
        // the agent must prove the token for the key we actually saw, or it's not our agent
        let body = r.body.unwrap_or(json!({}));
        if body.str_of("agentFp") != seen || !pair_proof_ok(&token, &seen, &master.fp, body.str_of("proof")) {
            return Ok(Some("Pairing proof is wrong: this may not be your machine. Nothing was saved.".into()));
        }
        // the token proves the agent read the command, not that nobody else did: you check its key too
        let o = m.as_object_mut().unwrap();
        o.insert("agentFp".into(), json!(seen));
        o.insert("agentCert".into(), json!(pin::pem_of(&der)));
        o.insert("pairedAt".into(), json!(now_ms()));
        o.remove("token");
        o.insert("confirmed".into(), json!(false));
        Ok(None)
    }

    fn latest_agent_version(&self, c: &Ctx) -> Option<String> {
        let (version, refresh) = self.agent_release.lock().unwrap().poll(now_ms());
        if refresh {
            let cache = self.agent_release.clone();
            let http = c.http.clone();
            tokio::spawn(async move {
                // A release mid-upload can serve a new manifest with an old sig: one retry.
                let mut res = fetch_agent_manifest(&http).await;
                if matches!(res, Err(Rejected(_))) {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    res = fetch_agent_manifest(&http).await;
                }
                cache.lock().unwrap().apply(res, now_ms());
            });
        }
        version
    }

    /// One attempt at a time for each machine that isn't paired yet, apart from the scan: a host that
    /// doesn't answer holds up nothing, and an attempt saves its own result, as the token works once.
    fn pair_pending(&self, c: &Ctx, master: &Arc<Master>, list: &[Value]) {
        let waiting: Vec<&Value> = list.iter().filter(|m| !has(m, "agentFp")).collect();
        let known = |id: &String| waiting.iter().any(|m| m.str_of("id") == id);
        self.notes.lock().unwrap().retain(|id, _| known(id));
        let mut tasks = self.pairing.lock().unwrap();
        tasks.retain(|_, t| !t.is_finished());
        for m in waiting {
            let id = m.str_of("id").to_string();
            if tasks.contains_key(&id) { continue; }
            let (before, mut m) = (m.clone(), m.clone());
            let (master, data, paired, notes) = (master.clone(), c.data.clone(), self.paired.clone(), self.notes.clone());
            tasks.insert(id.clone(), tokio::spawn(async move {
                let note = match Self::try_pair(&master, &mut m).await {
                    Ok(None) => {
                        let mut paired = paired.lock().unwrap();
                        let mut list = load(&data);
                        merge_pairings(&mut list, vec![(before, m)]);
                        save_locked(&data, &list, &mut paired).err().map(|e| e.msg)
                    }
                    Ok(note) => note,
                    Err(e) => Some(e.msg),
                };
                let mut notes = notes.lock().unwrap();
                match note { Some(n) => { notes.insert(id, n); } None => { notes.remove(&id); } }
            }));
        }
    }

    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { let mut d = c.demo_data.get("machines"); d["demo"] = json!(true); return Ok(d); }
        let master = self.master(c).await?;
        let mut list = load(&c.data);
        let now = now_ms();
        self.pair_pending(c, &master, &list);
        let polls: Vec<_> = list.iter().filter(|m| has(m, "agentFp") && m["confirmed"] != json!(false)).map(|m| self.poll(&master, m, now)).collect();
        if polls.is_empty() {
            let tasks: Vec<_> = self.pairing.lock().unwrap().drain().map(|(_, t)| t).collect();
            futures_util::future::join_all(tasks).await; // nobody else is waiting for this scan
        }
        futures_util::future::join_all(polls).await;
        let saved = load(&c.data); // what paired, or was pinned, meanwhile
        for m in &mut list {
            let Some(s) = saved.iter().find(|s| s["id"] == m["id"]) else { continue };
            if has(m, "agentFp") { m["portPins"] = s["portPins"].clone(); } else { *m = s.clone(); }
        }
        let pending = self.notes.lock().unwrap().clone();
        let out: Vec<Value> = list.iter().map(|m| self.entry(c, &master, m, pending.get(m.str_of("id")), now)).collect();
        let latest = if out.iter().any(|m| m["snap"]["version"].is_string()) { self.latest_agent_version(c) } else { None };
        Ok(json!({ "masterFp": master.fp, "machines": out, "latestAgentVersion": latest }))
    }

    async fn snapshot(client: &reqwest::Client, m: &Value) -> Result<Value, String> {
        let r = call(client, m, "GET", "/v1/snapshot", None, secs(4)).await?;
        if r.status != 200 {
            return Err(r.body.as_ref().and_then(|b| b["error"].as_str()).map(String::from).unwrap_or_else(|| format!("answered {}", r.status)));
        }
        let body = r.body.as_ref().ok_or("Missing snapshot")?;
        clean(body).ok_or_else(|| "Invalid snapshot".into())
    }

    /// Read the machine's snapshot and keep its history
    async fn poll(&self, master: &Master, m: &Value, now: i64) {
        let id = m.str_of("id").to_string();
        let got = match self.client(master, m) {
            Ok(cl) => Self::snapshot(&cl, m).await,
            Err(e) => Err(e),
        };
        let mut live = self.live.lock().unwrap();
        let st = live.entry(id).or_default();
        match got {
            Ok(snap) => {
                record(st, &snap, now);
                watch_procs(st, &snap, now);
                st.snap = Some(snap);
                st.at = Some(now);
                st.error = None;
            }
            Err(e) => {
                st.error = Some(if e.to_lowercase().contains("key changed") { "This machine's key changed: it may have been reinstalled, or someone is impersonating it".into() } else { e });
                st.client = None; // a fresh connection next time
            }
        }
    }

    fn entry(&self, c: &Ctx, master: &Master, m: &Value, pending: Option<&String>, now: i64) -> Value {
        let mut base = Map::new();
        for k in ["id", "name", "emoji", "color", "host", "port", "scope", "networks", "addedAt", "portPins"] { if let Some(v) = m.get(k) { base.insert(k.into(), v.clone()); } }
        let or_null = |k: &str| m.get(k).filter(|v| has(m, k) && **v != json!(0)).cloned().unwrap_or(Value::Null);
        base.insert("icon".into(), or_null("icon"));
        base.insert("picture".into(), or_null("picture"));
        base.insert("pairedAt".into(), or_null("pairedAt"));
        base.insert("ssh".into(), json!(m.str_of("ssh")));
        if !has(m, "agentFp") {
            let mut v = Value::Object(base.clone());
            v["status"] = json!("pending");
            v["note"] = json!(pending.map(String::as_str).unwrap_or("Waiting for the agent…"));
            v["expires"] = json!(m["addedAt"].as_i64().unwrap_or(0) + 3_600_000);
            match Self::install_command(c, master, m, false) {
                Ok(command) => v["command"] = json!(command),
                Err(e) => { v["command"] = json!(""); v["note"] = json!(e.msg); }
            }
            return v;
        }
        // nothing is read from it until you've matched its key with what the install printed
        if m["confirmed"] == json!(false) {
            let mut v = Value::Object(base.clone());
            v["status"] = json!("confirm");
            v["keyCode"] = json!(key_code(m.str_of("agentFp")));
            return v;
        }
        let mut live = self.live.lock().unwrap();
        let st = live.entry(m.str_of("id").to_string()).or_default();
        let (untrusted, online) = st.trust(now);
        let status = if untrusted { "untrusted" } else if online { "online" } else { "offline" };
        if online && st.snap.as_ref().is_some_and(|s| s["legacyInstall"] == true) {
            base.insert("reinstallCommand".into(), json!(Self::reinstall_command(c, master, m, false).unwrap_or_default()));
        }
        let items = attention(m, st, status, now); // also refreshes st.agents
        let empty = vec![];
        let list = |k: &str| -> &Vec<Value> { if online { st.snap.as_ref().and_then(|s| s[k].as_array()).unwrap_or(&empty) } else { &empty } };
        let proc_series = |key: &str, f: fn(&Sample) -> f64| -> Vec<f64> { last24(series(&st.procs.get(key).map(|l| l.iter().map(f).collect::<Vec<_>>()).unwrap_or_default())) };
        let pkey = |p: &Value| format!("{}:{}", p["pid"], p.str_of("name"));
        let proc_spark: Map<String, Value> = list("processes").iter().map(|p| (p["pid"].to_string(), json!(proc_series(&pkey(p), |s| s.cpu)))).collect();
        let ctr_spark: Map<String, Value> = list("containers").iter().map(|x| {
            let k = format!("c:{}", x.str_of("id"));
            (x.str_of("id").to_string(), json!({ "cpu": proc_series(&k, |s| s.cpu), "mem": proc_series(&k, |s| s.mem) }))
        }).collect();
        // coding agents, with a state read from CPU alone (a remote agent has no hooks to say "needs you")
        let agents: Vec<Value> = list("processes").iter().filter(|p| AGENTS.contains(&p.str_of("name"))).map(|p| {
            let a = st.agents.get(&p["pid"].as_i64().unwrap_or(0)).copied().unwrap_or_default();
            let mut v = p.clone();
            v["state"] = match a.busy_since {
                Some(b) => json!({ "status": "working", "since": b }),
                None => json!({ "status": "idle", "since": a.finished_at.or(a.idle_since).unwrap_or(a.first_seen) }),
            };
            v
        }).collect();
        let h = |f: fn(&Hist) -> f64| json!(series(&st.hist.iter().map(f).collect::<Vec<_>>()));
        let with = |mut extra: Value| { for (k, v) in &base { if extra.get(k).is_none() { extra[k] = v.clone(); } } extra };
        with(json!({
            "items": items, "agents": agents, "procSpark": proc_spark, "ctrSpark": ctr_spark,
            "clockAhead": clock_ahead(st),
            "status": status, "error": if online { Value::Null } else { json!(st.error) }, "lastSeen": st.at,
            "snap": if untrusted { Value::Null } else { st.snap.clone().unwrap_or(Value::Null) },
            "spark": { "cpu": h(|x| x.cpu), "mem": h(|x| x.mem), "rx": h(|x| x.rx), "tx": h(|x| x.tx) },
        }))
    }

    pub(super) fn quiet(name: &str) -> bool {
        matches!(name, "usage" | "portHealth" | "portPhone" | "disk" | "diskScan" | "diskStop")
    }

    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        source_action! { name;
            "sshTarget" => {
                let mut list = load(&c.data);
                let m = find(&mut list, p.str_of("id"))?;
                Ok(json!({ "target": ssh_target(&json!({ "host": m["host"] }), ssh_config) }))
            }
            "pinPort" => {
                let key = p.str_of("key");
                if !re(r"^[0-9]{1,5}/(tcp|udp)$").is_match(key) { return Err(bad("Invalid port")); }
                let mut cache = self.paired.lock().unwrap();
                let mut list = load(&c.data);
                let m = find(&mut list, p.str_of("id"))?;
                let mut pins = m["portPins"].as_array().cloned().unwrap_or_default();
                pins.retain(|v| v != key);
                if p["pinned"] == true { pins.push(json!(key)); }
                m["portPins"] = json!(pins);
                save_locked(&c.data, &list, &mut cache)?;
                Ok(json!({"portPins":pins}))
            }
            "portHealth" | "portPhone" => {
                let id = p.str_of("id");
                let port = p["port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0).ok_or_else(|| bad("Invalid port"))?;
                let host = if c.demo {
                    if name == "portHealth" { return Ok(json!({"up":null})); }
                    c.demo_data.get("machines")["machines"].as_array().and_then(|a| a.iter().find(|m| m["id"] == id)).map(|m| m.str_of("host").to_owned())
                } else {
                    let listening = self.live.lock().unwrap().get(id).filter(|s| s.error.is_none()).and_then(|s| s.snap.as_ref()).and_then(|s| s["ports"].as_array())
                        .is_some_and(|a| a.iter().any(|r| r["proto"] == "tcp" && r["port"].as_u64() == Some(port.into())));
                    if !listening { return Ok(json!({"up":null})); }
                    let mut cache = self.paired.lock().unwrap();
                    let paired = cache.get_or_insert_with(|| history::paired(&load(&c.data)));
                    let m = paired.iter().find(|m| m["id"] == id).ok_or_else(|| bad("Unknown machine"))?;
                    if name == "portHealth" && !m["portPins"].as_array().is_some_and(|pins| pins.contains(&json!(format!("{port}/tcp")))) {
                        return Ok(json!({"up":null}));
                    }
                    Some(m.str_of("host").to_owned())
                }.ok_or_else(|| bad("Unknown machine"))?;
                let host = host.trim_matches(['[', ']']);
                if name == "portPhone" { return Ok(crate::phone::info(&json!({"port":port,"boundIp":host}), || None)); }
                let Ok(_slot) = PORT_CHECKS.try_acquire() else { return Ok(json!({"up":null})); };
                let up = tokio::time::timeout(Duration::from_secs(1), connect_any(host, port, Duration::from_secs(1))).await.is_ok_and(|r| r.is_ok());
                Ok(json!({"up":up}))
            }
            "usage" => self.usage(c, p).await,
            "nearby" => self.nearby(c).await,
            "add" => self.add(c, p).await,
            "act" => self.act(c, p).await,
            "sessions" => remote_sessions(c, p).await,
            "sshCheck" => ssh_check(c, p).await,
            "diskScan" => self.disk_scan(c, p),
            "disk" => Ok(self.disk(p)),
            "diskStop" => Ok(self.disk_stop(p)),
            "customize" => customize(c, p),
            "picture" => picture(c, p),
            "repair" => {
                let mut list = load(&c.data);
                let id = p.str_of("id");
                let m = find(&mut list, id)?;
                let token = p.str_of("token").trim();
                if !re("^[0-9a-f]{64}$").is_match(token) { return Err(bad("Paste the 64-character code printed by the installed agent’s pair command")); }
                let o = m.as_object_mut().unwrap();
                o.insert("token".into(), json!(token));
                for k in ["agentFp", "agentCert", "pairedAt"] { o.remove(k); }
                o.insert("addedAt".into(), json!(now_ms()));
                self.live.lock().unwrap().remove(id);
                save(c, &list)?;
                Ok(json!({}))
            }
            // you compared the key Hunt shows with the one the install printed
            "confirm" => {
                if c.demo { return Ok(json!({})); }
                let mut paired = self.paired.lock().unwrap();
                let mut list = load(&c.data);
                let id = p.str_of("id");
                let m = find(&mut list, id)?;
                if m["confirmed"] != false { return Ok(json!({})); }
                if let Some(shown) = p["keyCode"].as_str() {
                    if shown != key_code(m.str_of("agentFp")) { return Err(bad("The pairing key changed. Compare it again.")); }
                }
                if p["matches"] != true {
                    drop(paired);
                    return self.forget(c, list, id);
                }
                m["confirmed"] = json!(true);
                save_locked(&c.data, &list, &mut paired)?;
                Ok(json!({}))
            }
            "remove" => {
                let mut list = load(&c.data);
                let id = p.str_of("id").to_string();
                find(&mut list, &id)?;
                self.forget(c, list, &id)
            }
        }
    }

    fn forget(&self, c: &Ctx, list: Vec<Value>, id: &str) -> ApiResult<Value> {
        save(c, &list.into_iter().filter(|m| m.str_of("id") != id).collect::<Vec<_>>())?;
        self.live.lock().unwrap().remove(id);
        self.disk.lock().unwrap().take_if(|k| k.of(id));
        let _ = std::fs::remove_file(paths(&c.data).pics.join(format!("{id}.png")));
        history::remove(&c.data, id).map_err(|e| ApiErr::new(500, e.to_string()))?;
        Ok(json!({}))
    }

    /// Machines this Mac already knows: ~/.ssh/config hosts, OrbStack VMs, Tailscale peers.
    /// Hints for the add sheet, nothing is contacted.
    async fn nearby(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo {
            return Ok(json!({ "found": [{ "host": "nas.local", "name": "nas", "from": "SSH config" }, { "host": "pi.tail1234.ts.net", "name": "pi", "from": "Tailscale" }, { "host": "dev.orb.local", "name": "dev", "from": "OrbStack" }] }));
        }
        let ok = re(r"^[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,252}$");
        let mut found: Vec<Value> = vec![];
        let mut add = |host: &str, name: &str, from: &str| {
            if !host.is_empty() && ok.is_match(host) && !found.iter().any(|f| f.str_of("host") == host) {
                let name = if name.is_empty() { default_name(host) } else { name };
                found.push(json!({ "host": host, "name": name, "from": from }));
            }
        };
        if let Ok(cfg) = std::fs::read_to_string(home().join(".ssh/config")) { for (h, a) in ssh_config_hosts(&cfg) { add(&h, &a, "SSH config"); } }
        if let Some(orb) = find_bin("orb").filter(|_| cfg!(target_os = "macos")) {
            let r = run(&orb, &["list", "-f", "json"], secs(4)).await;
            if let Ok(Value::Array(a)) = serde_json::from_str(&r.stdout) {
                for m in a.iter().filter(|m| m.str_of("state") == "running") { add(&format!("{}.orb.local", m.str_of("name")), m.str_of("name"), "OrbStack"); }
            }
        }
        let ts = find_bin("tailscale").or_else(|| Path::new("/Applications/Tailscale.app/Contents/MacOS/Tailscale").exists().then(|| "/Applications/Tailscale.app/Contents/MacOS/Tailscale".to_string()));
        if let Some(ts) = ts {
            let r = run(&ts, &["status", "--json"], secs(4)).await;
            if let Ok(v) = serde_json::from_str::<Value>(&r.stdout) {
                let phone = re("(?i)^(macOS|iOS|android)$");
                for p in v["Peer"].as_object().into_iter().flat_map(|o| o.values()) {
                    if p["Online"] == json!(true) && !phone.is_match(p.str_of("OS")) { add(p.str_of("DNSName").trim_end_matches('.'), p.str_of("HostName"), "Tailscale"); }
                }
            }
        }
        found.truncate(12);
        Ok(json!({ "found": found }))
    }

    /// Start adding a machine: a token and the install command that carries it
    async fn add(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let master = self.master(c).await?;
        let host = match &p["host"] { Value::String(s) => s.trim().to_string(), Value::Null => String::new(), v => v.to_string() };
        if !re(HOST).is_match(&host) { return Err(bad("Type the machine's hostname or IP, like nas.local or 192.168.1.20")); }
        let port = match p.get("port") { None | Some(Value::Null) => 7337.0, Some(v) => finite_number(v) };
        if !(port > 0.0 && port < 65536.0) || port.fract() != 0.0 { return Err(bad("Port must be 1 to 65535")); }
        let scope = p.get("scope").filter(|s| s.is_object()).cloned().unwrap_or(json!({}));
        let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v != &json!(0) && v != &json!("");
        if truthy(&scope["actions"]) && master.action_key.is_none() { return Err(bad(if cfg!(not(target_os = "macos")) { "Hunt can't sign actions on this system yet" } else { "Hunt could not access its Secure Enclave action key. Unlock your Mac and retry. If access has changed, preserve action-key.blob in a backup before setting up a replacement key and pairing your machines again." })); }
        let mut list = load(&c.data);
        if list.iter().any(|m| m.str_of("host") == host && m["port"].as_f64() == Some(port)) { return Err(bad(format!("{host}:{port} is already in your machines"))); }
        let name = match &p["name"] { Value::String(s) if !s.is_empty() => s.clone(), _ => default_name(&host).to_string() };
        let mut sc = Map::new();
        for k in SCOPES { sc.insert(k.into(), json!(truthy(&scope[k]))); }
        let m = json!({
            "id": random_hex(6), "host": host, "port": port as u64, "name": name.chars().take(40).collect::<String>(),
            "emoji": "", "color": COLORS[list.len() % 6], "scope": sc, "networks": if p.str_of("networks") == "any" { "any" } else { "private" },
            "token": random_hex(32), "addedAt": now_ms(),
        });
        let command = Self::install_command(c, &master, &m, false)?;
        let id = m["id"].clone();
        list.push(m);
        save(c, &list)?;
        Ok(json!({ "id": id, "command": command }))
    }

    /// One action on one machine: Touch ID signs it here, the agent checks the signature there
    async fn act(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        if p.str_of("action") == "agent-update" {
            if !p["target"].is_null() && p["target"].as_str() != Some("") { return Err(bad("Update requires an empty target")); }
            if c.demo { return Ok(json!({"ok": true})); }
        } else if c.demo { return Err(ApiErr::new(403, "Disabled in demo mode")); }
        let master = self.master(c).await?;
        let mut list = load(&c.data);
        let m = find(&mut list, p.str_of("id"))?.clone();
        let action = p.str_of("action");
        let label = action_label(action).ok_or_else(|| bad("Unknown action"))?;
        if !has(&m, "agentFp") || m["scope"]["actions"] != json!(true) { return Err(ApiErr::new(403, format!("{} doesn't allow actions", m.str_of("name")))); }
        let target = match &p["target"] { Value::Null => String::new(), Value::String(s) => s.clone(), v => v.to_string() };
        let snap = self.live.lock().unwrap().get(m.str_of("id")).and_then(|l| l.snap.clone()).unwrap_or(Value::Null);
        let target = if action.starts_with("process") { process_target(&target, &snap)?.to_string() } else { target };
        let prune = action.starts_with("docker-prune-");
        if prune && (!target.is_empty() || m["scope"]["containers"] != json!(true)) { return Err(bad("Cleanup requires shared containers and an empty target")); }
        let nonce = random_hex(16);
        let expires = now_ms() / 1000 + 60;
        let text = format!("{}\n{}\n{action}\n{target}\n{nonce}\n{expires}", crate::migration::ACTION_DOMAIN, m.str_of("agentFp"));
        // the Touch ID prompt describes what is actually signed: the caller's label never reaches it
        let what = {
            let s = &snap;
            let empty = vec![];
            if prune || action == "agent-update" { String::new() } else if action.starts_with("process") {
                let target = target.split(':').next().unwrap_or("");
                let name = s["processes"].as_array().unwrap_or(&empty).iter().find(|x| x["pid"].as_i64().is_some_and(|pid| pid.to_string() == target)).map(|x| x.str_of("name").to_string()).filter(|x| !x.is_empty());
                format!("{} (pid {target})", name.unwrap_or("process".into()))
            } else if action.starts_with("stack") { format!("stack {target}") } else {
                let name = s["containers"].as_array().unwrap_or(&empty).iter().find(|x| x.str_of("id") == target || x.str_of("name") == target).map(|x| x.str_of("name").to_string()).filter(|x| !x.is_empty());
                format!("container {}", name.unwrap_or(target.clone()))
            }
        };
        let safe: String = what.chars().filter(|ch| ch.is_ascii_alphanumeric() || " _.()/:@-".contains(*ch)).take(80).collect();
        let reason = format!("{} on {}", format!("{}{} {safe}", label[..1].to_ascii_lowercase(), &label[1..]).trim_end(), m.str_of("name"));
        let sig = keytool(c, &["sign", &paths(&c.data).action_key.to_string_lossy(), &reason], Some(&text)).await?;
        let req = json!({ "action": action, "target": target, "nonce": nonce, "expires": expires, "sig": sig });
        let client = self.client(&master, &m).map_err(|e| ApiErr::new(500, e))?;
        let r = call(&client, &m, "POST", "/v1/action", Some(&req), if prune { PRUNE_REQUEST_TIMEOUT } else { secs(35) }).await.map_err(|e| ApiErr::new(500, e))?;
        if r.status != 200 { return Err(bad(r.body.as_ref().and_then(|b| b["error"].as_str()).map(String::from).unwrap_or_else(|| format!("The agent answered {}", r.status)))); }
        if prune {
            let freed = r.body.as_ref().and_then(|b| b["spaceReclaimed"].as_u64()).ok_or_else(|| bad("Missing cleanup result"))?;
            return Ok(json!({"spaceReclaimed": freed}));
        }
        Ok(json!({}))
    }

    /// Terminals go through your own SSH, never the agent: it can't start a shell, so it can't
    /// be turned into one. Pending machines: the install command. Paired: a shell, attach, or the
    /// agent's update, where sudo asks for the password in the terminal and Hunt never keeps it.
    pub fn terminal(&self, c: &Ctx, p: &Value) -> ApiResult<Option<TermSpec>> {
        let list = load(&c.data);
        let Some(m) = list.iter().find(|x| x.str_of("id") == p.str_of("id")) else { return Ok(None) };
        let ssh = |args: Vec<String>| TermSpec { file: ssh().into(), args, ..Default::default() };
        let mut base = vec!["-t".to_string(), "--".into(), ssh_target(m, ssh_config)];
        if p.str_of("kind") == "agent-update" {
            let legacy = self.live.lock().unwrap().get(m.str_of("id")).filter(|l| l.trust(now_ms()).1)
                .and_then(|l| l.snap.as_ref()).map(|s| s["legacyInstall"] == true);
            let master = self.master.lock().unwrap().clone();
            let (true, Some(legacy), Some(master)) = (has(m, "agentFp"), legacy, master) else { return Err(bad("This machine isn't online in Hunt right now. Try again once it is.")) };
            base.push(if legacy { Self::reinstall_command(c, &master, m, true)? } else { UPDATE_COMMAND.replace("{key}", &key_code(m.str_of("agentFp"))) });
            return Ok(Some(TermSpec { keep: true, ..ssh(base) }));
        }
        if p.str_of("kind") == "disk-clean" {
            if !has(m, "agentFp") { return Err(bad("Pair this machine first")); }
            base.push(Self::disk_clean(p.str_of("target"))?);
            return Ok(Some(TermSpec { keep: true, ..ssh(base) }));
        }
        if has(p, "kind") {
            let live = self.live.lock().unwrap();
            let s = live.get(m.str_of("id")).and_then(|l| l.snap.as_ref());
            let ctrs = s.and_then(|s| s["containers"].as_array());
            let (true, true, Some(ctrs)) = (has(m, "agentFp"), m["scope"]["containers"] == json!(true), ctrs) else { return Err(bad("This machine doesn't share its containers")) };
            base.push(docker_command(ctrs, p.str_of("kind"), &js_string(&p["target"]))?);
            return Ok(Some(ssh(base)));
        }
        if !has(m, "agentFp") {
            let master = self.master.lock().unwrap().clone();
            let (true, Some(master)) = (has(m, "token"), master) else { return Ok(None) };
            base.push(Self::install_command(c, &master, m, true)?);
            return Ok(Some(TermSpec { input: Some(format!("{}\n", m.str_of("token"))), input_when: Some(READY.into()), keep: true, ..ssh(base) }));
        }
        if !has(p, "mux") { return Ok(Some(ssh(base))); }
        if cfg!(windows) { return Err(bad("Hunt can't attach to a machine's sessions from Windows yet")); }
        let session = p.str_of("session");
        if !re(SESSION).is_match(session) { return Ok(None); }
        let cmd = match p.str_of("mux") { "tmux" => format!("tmux -u attach -t '={session}'"), "zellij" => format!("zellij attach '{session}'"), _ => return Ok(None) };
        base.push(cmd);
        Ok(Some(ssh(base)))
    }

    pub fn picture_path(&self, id: &str) -> Option<PathBuf> {
        if !re("^[0-9a-f]{12}$").is_match(id) { return None; }
        let f = paths(&crate::state::ctx().data).pics.join(format!("{id}.png"));
        f.exists().then_some(f)
    }
}

/// Without our own copy there is nothing to check the download against, so nothing is sent
fn installer_sha(res: &Path) -> ApiResult<String> {
    #[cfg(target_os = "linux")]
    if let Some(b) = crate::desktop::kept(&res.join(INSTALLER_RESOURCE)) { return Ok(sha256_hex(&b)); }
    std::fs::read(res.join(INSTALLER_RESOURCE)).map(|b| sha256_hex(&b)).map_err(|_| ApiErr::new(500, "This copy of Hunt is missing the agent's installer. Install Hunt again, then retry."))
}

/// String(x) for what the page sent
fn js_string(v: &Value) -> String { match v { Value::Null => String::new(), Value::String(s) => s.clone(), v => v.to_string() } }

/// "Host alias" followed by its "HostName": (hostname, alias). Patterns and multi-name hosts are skipped.
pub fn ssh_config_hosts(cfg: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut alias: Option<String> = None;
    for line in cfg.split('\n') {
        let mut f = line.split_whitespace();
        let key = f.next().unwrap_or("").to_lowercase();
        let v: Vec<&str> = f.collect();
        if key == "match" { alias = None; }
        if key == "host" { alias = (v.len() == 1 && !v[0].contains(['*', '?', '!'])).then(|| v[0].to_string()); }
        if key == "hostname" { if let Some(a) = alias.take() { out.push((v.first().copied().unwrap_or("").to_string(), a)); } }
    }
    out
}

/// What to do about ssh's own failure (exit code 255)
fn ssh_error(e: &str) -> String {
    if re("(?i)Host key|known_hosts").is_match(e) { "Open a shell once to trust its SSH key".into() }
    else if re("(?i)denied").is_match(e) { "SSH needs a key here: set who to connect as, or add your key to the machine".into() }
    else { format!("SSH couldn't connect: {}", e.trim().split('\n').next_back().unwrap_or("")) }
}

/// Multiplexer sessions, over SSH with keys only: no prompt can hang it
async fn remote_sessions(c: &Ctx, p: &Value) -> ApiResult<Value> {
    let mut list = load(&c.data);
    let m = find(&mut list, p.str_of("id"))?;
    let r = run(ssh().as_ref(), &["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "--", &ssh_target(m, ssh_config),
        "tmux -u ls -F \"tmux #{session_name} #{session_windows} #{session_attached}\" 2>/dev/null; zellij ls -n -s 2>/dev/null | sed \"s/^/zellij /\""], secs(12)).await;
    if r.code == 255 {
        return Ok(json!({ "error": ssh_error(&r.stderr) }));
    }
    Ok(json!({ "sessions": parse_sessions(&r.stdout) }))
}

/// Races every address of host:port. Err: "dns", "refused", "unreachable" or "timeout"; each step gets `t`,
/// and a refusal or unreachable seen before the time runs out beats "timeout"
async fn connect_any(host: &str, port: u16, t: Duration) -> Result<(), &'static str> {
    use futures_util::stream::{FuturesUnordered, StreamExt};
    let addrs = tokio::time::timeout(t, tokio::net::lookup_host((host, port))).await.map_err(|_| "timeout")?.map_err(|_| "dns")?;
    let mut attempts: FuturesUnordered<_> = addrs.map(tokio::net::TcpStream::connect).collect();
    let mut why = "timeout";
    let up = tokio::time::timeout(t, async {
        while let Some(r) = attempts.next().await {
            match r {
                Ok(_) => return true,
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => why = "refused",
                Err(_) => if why == "timeout" { why = "unreachable" },
            }
        }
        false
    }).await;
    if up == Ok(true) { Ok(()) } else { Err(why) }
}

/// Advisory hint for "Open Shell": a TCP connect to where ssh would go, never a login.
/// `ssh -G` still evaluates Match exec, so the page runs this once per open and per target change
async fn ssh_check(c: &Ctx, p: &Value) -> ApiResult<Value> {
    let mut list = load(&c.data);
    let m = find(&mut list, p.str_of("id"))?;
    let g = run(ssh().as_ref(), &["-G", "--", &ssh_target(m, ssh_config)], secs(3)).await;
    let Some((host, port)) = (g.code == 0).then(|| ssh_g_dest(&g.stdout)).flatten() else { return Ok(json!({ "reason": null })) };
    Ok(json!({ "reason": ssh_reason(connect_any(&host, port, secs(4)).await.err(), port) }))
}

/// hostname and port out of `ssh -G`; None when it goes through a proxy (we can't see past it)
pub fn ssh_g_dest(out: &str) -> Option<(String, u16)> {
    let field = |k: &str| out.lines().find_map(|l| l.strip_prefix(k).map(str::trim).filter(|v| !v.is_empty()));
    if ["proxyjump ", "proxycommand "].iter().any(|k| field(k).is_some_and(|v| v != "none")) { return None; }
    Some((field("hostname ")?.to_string(), field("port ")?.parse().ok()?))
}

pub fn ssh_reason(failure: Option<&str>, port: u16) -> Option<String> {
    Some(match failure? {
        "refused" => format!("SSH port {port} closed"),
        "dns" => "Unknown host".into(),
        "unreachable" => "Host unreachable".into(),
        _ => format!("SSH port {port} not answering"),
    })
}

pub fn parse_sessions(out: &str) -> Vec<Value> {
    let ok = re(SESSION);
    out.split('\n').map(|l| l.split(' ').collect::<Vec<_>>()).filter(|f| f.len() >= 2 && (f[0] == "tmux" || f[0] == "zellij") && ok.is_match(f[1]))
        .map(|f| {
            let w = f.get(2).and_then(|x| x.parse::<f64>().ok()).filter(|x| *x != 0.0).unwrap_or(1.0);
            let a = f.get(3).copied().unwrap_or("");
            json!({ "mux": f[0], "name": f[1], "windows": num(w), "attached": a == "1" || a.parse::<f64>().is_ok_and(|x| x > 0.0) })
        }).collect()
}

/// One look at a time: a brand icon, an emoji or a picture; choosing one drops the others
fn customize(c: &Ctx, p: &Value) -> ApiResult<Value> {
    if c.demo { return Ok(json!({})); }
    let mut list = load(&c.data);
    let id = p.str_of("id").to_string();
    let pic = paths(&c.data).pics.join(format!("{id}.png"));
    let m = find(&mut list, &id)?;
    let given = |k: &str| p.get(k).filter(|v| !v.is_null());
    let plain = |m: &mut Value| { let _ = std::fs::remove_file(&pic); m["picture"] = Value::Null; };
    if let Some(name) = given("name") {
        let s: String = js_string(name).trim().chars().take(40).collect();
        if !s.is_empty() { m["name"] = json!(s); }
    }
    if let Some(e) = given("emoji") {
        m["emoji"] = json!(first_grapheme(&js_string(e))); // one emoji, ZWJ ones too
        if !m.str_of("emoji").is_empty() { m.as_object_mut().unwrap().remove("icon"); plain(m); }
    }
    match p.get("icon") {
        Some(Value::Null) => { m.as_object_mut().unwrap().remove("icon"); }
        Some(icon) => {
            let (slug, hex, d) = (icon.str_of("slug"), icon.str_of("hex"), &icon["path"]);
            let path_ok = d.as_str().is_some_and(|d| d.len() <= 30000 && re(r"^[MmLlHhVvCcSsQqTtAaZz0-9.,\s-]+$").is_match(d));
            if !re("^[a-z0-9]{1,64}$").is_match(slug) || !re("^[0-9A-Fa-f]{6}$").is_match(hex) || !path_ok { return Err(bad("That icon looks wrong")); }
            let title = match &icon["title"] { Value::String(s) if !s.is_empty() => s.clone(), _ => slug.to_string() };
            m["icon"] = json!({ "slug": slug, "title": title.chars().take(64).collect::<String>(), "hex": hex, "path": d });
            m["emoji"] = json!("");
            plain(m);
        }
        None => {}
    }
    if let Some(col) = given("color").and_then(|v| v.as_str()) { if re("(?i)^#[0-9a-f]{6}$").is_match(col) { m["color"] = json!(col); } }
    if let Some(ssh) = given("ssh") {
        let s = js_string(ssh);
        if !s.is_empty() && !re(SSH).is_match(&s) { return Err(bad("SSH target looks wrong: use host, user@host or an ~/.ssh/config name")); }
        if s.is_empty() { m.as_object_mut().unwrap().remove("ssh"); } else { m["ssh"] = json!(s); }
    }
    save(c, &list)?;
    Ok(json!({}))
}

/// A small picture, already resized by the page; stored as a file, served by /api/machines/:id/picture
fn picture(c: &Ctx, p: &Value) -> ApiResult<Value> {
    if c.demo { return Ok(json!({})); }
    let mut list = load(&c.data);
    let id = p.str_of("id").to_string();
    let pics = paths(&c.data).pics;
    let file = pics.join(format!("{id}.png"));
    let m = find(&mut list, &id)?;
    if p.get("dataUrl") == Some(&Value::Null) {
        let _ = std::fs::remove_file(&file);
        m["picture"] = Value::Null;
        save(c, &list)?;
        return Ok(json!({}));
    }
    let url = p.str_of("dataUrl");
    let b64 = re(r"^data:image/(png|jpeg|webp);base64,([A-Za-z0-9+/=]+)$").captures(url).map(|x| x[2].to_string());
    let bytes = b64.filter(|b| b.len() <= 700_000).and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok()).ok_or_else(|| bad("Use a PNG, JPEG or WebP under 500 KB"))?;
    mkdir(&pics).and_then(|_| write_private(&file, &bytes)).map_err(|e| ApiErr::new(500, e.to_string()))?;
    m["picture"] = json!(now_ms()); // also busts the page's cache
    m.as_object_mut().unwrap().remove("icon");
    m["emoji"] = json!("");
    save(c, &list)?;
    Ok(json!({}))
}

fn pair_proof_ok(token: &str, agent_fp: &str, master_fp: &str, proof: &str) -> bool {
    let Some(got) = hex_decode(proof) else { return false };
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).unwrap();
    mac.update(format!("{}{agent_fp}|{master_fp}", crate::migration::PAIR_DOMAIN).as_bytes());
    mac.verify_slice(&got).is_ok() // constant time
}

fn record(st: &mut Live, s: &Value, now: i64) {
    let (rx, tx) = s["net"].as_array().into_iter().flatten().filter(|i| i["virtual"] != true).fold((0.0, 0.0), |(r, t), i| (r + finite_number(&i["rx"]), t + finite_number(&i["tx"])));
    let total = finite_number(&s["mem"]["total"]);
    st.hist.push(Hist { t: now, cpu: finite_number(&s["cpu"]["usage"]), mem: if total > 0.0 { finite_number(&s["mem"]["used"]) / total * 100.0 } else { 0.0 }, rx, tx });
    st.hist.retain(|h| now - h.t <= KEEP);
}

/// history for the top processes and the running containers the agent reports
fn watch_procs(st: &mut Live, s: &Value, now: i64) {
    let mut seen = HashSet::new();
    let procs = s["processes"].as_array().into_iter().flatten().map(|p| (format!("{}:{}", p["pid"], p.str_of("name")), p));
    let ctrs = s["containers"].as_array().into_iter().flatten().filter(|c| c.str_of("state") == "running").map(|c| (format!("c:{}", c.str_of("id")), c));
    for (key, p) in procs.chain(ctrs) {
        let l = st.procs.entry(key.clone()).or_default();
        l.push(Sample { t: now, cpu: finite_number(&p["cpu"]), mem: finite_number(&p["mem"]) / 1048576.0 });
        l.retain(|x| now - x.t <= KEEP);
        seen.insert(key);
    }
    st.procs.retain(|k, _| seen.contains(k)); // ponytail: history covers up to 40 CPU/memory leaders plus coding agents
}

/// Seconds a machine's clock is ahead of this Mac's. A few are only the time its answer took
fn clock_ahead(st: &Live) -> i64 {
    st.at.zip(st.snap.as_ref().and_then(|s| s["at"].as_i64()).filter(|t| *t > 0)).map(|(at, theirs)| theirs - at / 1000).filter(|s| s.abs() > 5).unwrap_or(0)
}

/// The samples since the last time nobody was reading: nothing "held for 5 minutes" across a hole.
/// With no page open a machine is read once a minute
fn unbroken<T>(list: &[T], t: fn(&T) -> i64) -> &[T] {
    let start = (1..list.len()).rev().find(|i| t(&list[*i]) - t(&list[i - 1]) > 150_000).unwrap_or(0);
    &list[start..]
}

/// % of a disk used before it gets an item
const DISK_AT: f64 = 85.0;
fn disk_pct(d: &Value) -> f64 {
    let total = finite_number(&d["total"]);
    if total != 0.0 { finite_number(&d["used"]) / total * 100.0 } else { 0.0 }
}

/// Only what needs you, like Home: each rule waits for its condition to hold
fn attention(m: &Value, st: &mut Live, status: &str, now: i64) -> Vec<Value> {
    let mut items = vec![];
    let mid = m.str_of("id").to_string();
    let mut add = |ty: &str, severity: &str, key: String, more: Value| {
        let mut v = json!({ "id": format!("{mid}:{ty}:{key}"), "type": ty, "severity": severity });
        for (k, x) in more.as_object().unwrap() { v[k] = x.clone(); }
        items.push(v);
    };
    if status == "offline" { if let Some(at) = st.at { add("offline", "critical", String::new(), json!({ "since": at, "error": st.error })); } }
    let Some(s) = st.snap.clone().filter(|_| status == "online") else { return items };
    let empty = vec![];
    let arr = |k: &str| s[k].as_array().unwrap_or(&empty).clone();
    for p in arr("processes") {
        let l = st.procs.get(&format!("{}:{}", p["pid"], p.str_of("name"))).cloned().unwrap_or_default();
        let subject = json!({ "pid": p["pid"], "name": p["name"], "user": p["user"], "start": p["start"] });
        let seen = unbroken(&l, |x| x.t);
        if let Some(r) = runaway(seen, now) {
            add("cpu", "critical", p["pid"].to_string(), json!({ "subject": subject, "since": r.since, "value": r.value, "spark": l.iter().map(|x| x.cpu.round() as i64).collect::<Vec<_>>() }));
        }
        if let Some(k) = leak(seen, now) {
            add("mem", "critical", p["pid"].to_string(), json!({ "subject": subject, "since": k.since, "from": k.from, "value": k.value, "rate": k.rate, "spark": l.iter().map(|x| x.mem.round() as i64).collect::<Vec<_>>() }));
        }
    }
    coding(st, &arr("processes"), now, &mut add);
    let ctrs = arr("containers");
    let stopped: Vec<&Value> = ctrs.iter().filter(|c| matches!(c.str_of("state"), "exited" | "dead" | "created")).collect();
    if !stopped.is_empty() {
        let mut ids: Vec<&str> = stopped.iter().map(|c| c.str_of("id")).collect();
        ids.sort();
        add("stopped", "tidy", ids.join(","), json!({ "subjects": stopped.iter().map(|c| json!({ "id": c["id"], "name": c["name"], "status": c["status"] })).collect::<Vec<_>>() }));
    }
    for c in ctrs.iter().filter(|c| c.str_of("state") == "restarting") {
        add("crash", "critical", c.str_of("id").into(), json!({ "subject": { "id": c["id"], "name": c["name"], "image": c["image"] }, "status": c["status"], "value": super::home::restarting_count(c.str_of("status")) }));
    }
    for d in arr("disks") {
        let (total, pct) = (finite_number(&d["total"]), disk_pct(&d));
        if pct >= DISK_AT { add("disk", if pct >= 95.0 { "critical" } else { "warning" }, d.str_of("mount").into(), json!({ "subject": { "mount": d["mount"] }, "value": pct, "free": total - finite_number(&d["used"]) })); }
    }
    // sustained for 5 minutes, not a spike
    let held = |f: fn(&Hist) -> f64, min: f64| -> Option<Vec<f64>> {
        let seen = unbroken(&st.hist, |h| h.t);
        if now - seen.first()?.t < 5 * MIN { return None; }
        let r: Vec<f64> = seen.iter().filter(|h| now - h.t <= 5 * MIN).map(f).collect();
        (!r.is_empty() && r.iter().all(|x| *x >= min)).then_some(r)
    };
    if let Some(mp) = held(|h| h.mem, 90.0) { add("pressure", "critical", String::new(), json!({ "value": mp.last(), "spark": mp.iter().map(|x| x.round() as i64).collect::<Vec<_>>() })); }
    if let Some(cp) = held(|h| h.cpu, 90.0) { add("busy", "warning", String::new(), json!({ "value": cp.last(), "spark": cp.iter().map(|x| x.round() as i64).collect::<Vec<_>>() })); }
    items
}

/// Coding agents on the machine, like Home's: a turn of real work then quiet = just finished;
/// quiet for hours = left behind.
fn coding(st: &mut Live, procs: &[Value], now: i64, add: &mut impl FnMut(&str, &str, String, Value)) {
    let mut live = HashSet::new();
    for p in procs.iter().filter(|p| AGENTS.contains(&p.str_of("name"))) {
        let pid = p["pid"].as_i64().unwrap_or(0);
        live.insert(pid);
        let recent: Vec<f64> = st.procs.get(&format!("{}:{}", p["pid"], p.str_of("name"))).into_iter().flatten().filter(|x| now - x.t <= 15_000).map(|x| x.cpu).collect();
        let busy = !recent.is_empty() && recent.iter().sum::<f64>() / recent.len() as f64 >= 3.0;
        let a = st.agents.entry(pid).or_insert(AgentSt { first_seen: now, ..Default::default() });
        if busy { a.busy_since.get_or_insert(now); a.idle_since = None; } else {
            if a.busy_since.is_some_and(|b| now - b >= 30_000) { a.finished_at = Some(now); }
            a.busy_since = None;
            a.idle_since.get_or_insert(now);
        }
        let a = *a;
        let subject = json!({ "pid": p["pid"], "name": p["name"], "user": p["user"], "mem": p["mem"], "start": p["start"] });
        if let Some(f) = a.finished_at.filter(|f| now - f < 30 * MIN) { add("finished", "done", format!("{}:{f}", p["pid"]), json!({ "subject": subject, "since": f })); }
        if let Some(i) = a.idle_since.filter(|i| now - i >= 2 * 60 * MIN) { add("idle-agent", "tidy", p["pid"].to_string(), json!({ "subject": subject, "since": i })); }
    }
    st.agents.retain(|k, _| live.contains(k));
}

#[cfg(test)]
mod tests {
    #[test]
    fn update_action_label() {
        assert_eq!(super::action_label("agent-update"), Some("Update agent"));
        assert_eq!(super::action_label("agent-update-extra"), None);
    }
    use super::*;

    #[test]
    fn a_list_that_cannot_be_read_is_kept_before_a_new_one_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = paths(dir.path()).file;
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let (one, two) = ([json!({ "id": "a" })], [json!({ "id": "b" })]);
        save_locked(dir.path(), &one, &mut None).unwrap();
        save_locked(dir.path(), &two, &mut None).unwrap();
        assert!(!file.with_extension("json.bad").exists() && load(dir.path()) == two);
        std::fs::write(&file, "[{ half").unwrap();
        save_locked(dir.path(), &one, &mut None).unwrap();
        assert_eq!(std::fs::read_to_string(file.with_extension("json.bad")).unwrap(), "[{ half");
        assert!(load(dir.path()) == one);
    }

    #[test]
    fn process_actions_name_the_process_you_saw() {
        let snap = |new: bool| clean(&json!({ "pidStart": new, "processes": [{ "pid": 7, "start": 1000 }, { "pid": 8 }], "ports": [{ "pid": 9, "start": 500 }] })).unwrap();
        let sent = |target: &'static str, new| process_target(target, &snap(new)).ok();
        assert_eq!([sent("7:1000", true), sent("7:1002", true), sent("9:500", true), sent("5:1", true)], [Some("7:1000"), Some("7:1002"), Some("9:500"), Some("5:1")]);
        assert_eq!([sent("7:1000", false), sent("8:3", false), sent("5:1", false)], [Some("7"), Some("8"), Some("5")], "an older agent takes the pid alone");
        assert_eq!([sent("7:900", true), sent("7:900", false), sent("9:900", false), sent("7:", true), sent("7:1:2", true)], [None; 5]);
        assert_eq!(sent("8", true), Some("8"), "no start known");
    }

    #[test]
    fn polls_share_one_refresh_and_return_the_cached_version() {
        let mut cache = AgentReleaseCache::default();
        assert_eq!(cache.poll(0), (None, true));
        assert_eq!(cache.poll(3_000), (None, false));
        cache.store(Some(json!({"version": "1.2", "expires": "1970-01-02T00:00:00Z"})), 0);
        let six_hours = 6 * 3_600_000;
        assert_eq!(cache.poll(six_hours - 1), (Some("1.2".into()), false));
        assert_eq!(cache.poll(six_hours), (Some("1.2".into()), true));
        assert_eq!(cache.poll(six_hours + 3_000), (Some("1.2".into()), false));
        assert_eq!(cache.poll(24 * 3_600_000), (None, false));
    }

    #[test]
    fn failed_refresh_retries_after_backoff_and_preserves_release_until_expiry() {
        let mut cache = AgentReleaseCache::default();
        let six_hours = 6 * 3_600_000;
        cache.store(Some(json!({"version": "1.2", "expires": "1970-01-01T06:06:00Z"})), 0);
        assert_eq!(cache.poll(six_hours), (Some("1.2".into()), true));
        cache.store(None, six_hours);
        assert_eq!(cache.poll(six_hours + 299_999), (Some("1.2".into()), false));
        assert_eq!(cache.poll(six_hours + 300_000), (Some("1.2".into()), true));
        cache.store(Some(json!({"expires": "bad"})), six_hours + 300_000);
        assert_eq!(cache.poll(six_hours + 359_999), (Some("1.2".into()), false));
        assert_eq!(cache.poll(six_hours + 360_000), (None, false));
    }

    #[test]
    fn manifest_expiry_caps_the_cache_and_invalid_manifests_back_off() {
        let mut cache = AgentReleaseCache::default();
        let manifest = json!({"version": "1.2", "expires": "1970-01-01T01:00:01.500+01:00"});
        cache.store(Some(manifest.clone()), 1_000);
        assert_eq!(cache.poll(1_499), (Some("1.2".into()), false));
        assert_eq!(cache.poll(1_500), (None, true));
        for invalid in [manifest, json!({"version": "1.2"}), json!({"version": "1.2", "expires": "bad"})] {
            cache.store(Some(invalid), 1_500);
            assert_eq!(cache.poll(1_501), (None, false));
            assert_eq!(cache.poll(301_500), (None, true));
        }
    }

    #[test]
    fn agent_manifest_needs_a_valid_signature() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let b64 = base64::engine::general_purpose::STANDARD;
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let key = b64.encode(pair.public_key().as_ref());
        let body = br#"{"version":"1.2","expires":"2099-01-01T00:00:00Z"}"#;
        let sig = format!("{}\n", b64.encode(pair.sign(body).as_ref()));
        assert_eq!(verified_manifest(body, sig.as_bytes(), &key).unwrap()["version"], "1.2");
        let tampered = br#"{"version":"9.9","expires":"2099-01-01T00:00:00Z"}"#;
        assert!(verified_manifest(tampered, sig.as_bytes(), &key).is_none());
        assert!(verified_manifest(body, b"", &key).is_none());
        assert!(verified_manifest(body, sig.as_bytes(), AGENT_RELEASE_KEY).is_none());
    }

    #[test]
    fn rejected_clears_the_cached_release_transient_keeps_it() {
        let mut cache = AgentReleaseCache::default();
        cache.store(Some(json!({"version": "1.2", "expires": "2099-01-01T00:00:00Z"})), 1_000);
        assert_eq!(cache.poll(1_001).0, Some("1.2".into()));
        cache.apply(Err(status_err(503)), 1_500);
        assert_eq!(cache.poll(1_501).0, Some("1.2".into()), "5xx keeps the badge");
        assert!(matches!(status_err(404), Rejected(_)));
        let bad = br#"{"version":"1.3","expires":"2099-01-01T00:00:00Z"}"#;
        cache.apply(check_manifest(bad, b"AAAA", 2_000), 2_000);
        assert_eq!(cache.poll(2_001).0, None);
    }

    #[cfg(not(windows))] // a link in the repo, which git writes as a text file there
    #[test]
    fn bundled_installer_matches_the_release_asset_and_development_copy() {
        let config: Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let resources = config["bundle"]["resources"].as_object().unwrap();
        let (source, _) = resources.iter().find(|(_, dest)| **dest == INSTALLER_RESOURCE).unwrap();
        let tauri = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let release = include_bytes!("../../../agent/install-agent.sh").as_slice();
        assert_eq!(std::fs::read(tauri.join(source)).unwrap(), release);
        assert_eq!(std::fs::read(tauri.parent().unwrap().join(INSTALLER_RESOURCE)).unwrap(), release);
        for own in [include_str!("../../tauri.macos.conf.json"), include_str!("../../tauri.linux.conf.json"), include_str!("../../tauri.windows.conf.json")] {
            let own: Value = serde_json::from_str(own).unwrap();
            assert_eq!(own["bundle"]["resources"].get(source), None, "a system's own settings take the installer out");
        }
    }

    #[test]
    fn a_missing_installer_is_said_here_not_on_the_machine() {
        assert_eq!(installer_sha(&crate::util::repo()).unwrap(), sha256_hex(include_bytes!("../../../agent/migration/v2/install-agent.sh")));
        assert!(installer_sha(std::path::Path::new("/nowhere")).unwrap_err().msg.contains("missing the agent's installer"));
    }

    #[cfg(not(windows))] // a link in the repo, which git writes as a text file there
    #[test]
    fn embedded_agent_key_matches_install_script() {
        let script = include_str!("../../../agent/install-agent.sh");
        let line = script.lines().find_map(|l| l.strip_prefix("RELEASE_KEY=\"ssh-ed25519 ")).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD;
        let blob = b64.decode(line.trim_end_matches('"')).unwrap();
        assert_eq!(b64.encode(&blob[blob.len() - 32..]), AGENT_RELEASE_KEY);
    }

    #[test]
    fn caps_simultaneous_port_checks() {
        let slots: Vec<_> = (0..8).map(|_| PORT_CHECKS.try_acquire().unwrap()).collect();
        assert!(PORT_CHECKS.try_acquire().is_err());
        drop(slots);
        assert_eq!(PORT_CHECKS.available_permits(), 8);
    }

    #[test]
    fn a_hostile_snapshot_comes_out_typed_and_harmless() {
        let x = "<img src=x onerror=alert(1)>";
        let s = clean(&json!({ "host": { "cores": x, "distro": 7 }, "cpu": { "usage": x, "load": x }, "processes": { "pid": 1 },
            "ports": [{ "port": x, "pid": x }], "containers": [{ "state": "\"><script>", "id": "a" }], "net": [{ "addrs": [x, 5] }], "disks": "nope", "extra": x })).unwrap();
        assert_eq!(s["host"]["cores"], 0);
        assert_eq!(s["host"]["distro"], "");
        assert_eq!(s["cpu"]["usage"], 0);
        assert_eq!(s["processes"], json!([]));
        assert_eq!(s["ports"][0]["port"], 0);
        assert!(s["ports"][0].get("pid").is_none());
        assert_eq!(s["containers"][0]["state"], "script");
        assert_eq!(s["net"][0]["addrs"], json!([x, ""])); // strings stay strings: the UI escapes them
        assert_eq!(s["disks"], json!([]));
        assert!(s.get("extra").is_none());
        assert_eq!(clean(&json!("junk")), None);
        assert_eq!(clean(&json!({ "processes": vec![json!({ "pid": 2 }); 600] })).unwrap()["processes"].as_array().unwrap().len(), 64);
        assert_eq!(finite_number(&json!("12")), 12.0);
        assert_eq!(finite_number(&json!(" 0x1A ")), 26.0);
        assert_eq!(finite_number(&json!("0x-1A")), 0.0);
        assert_eq!(finite_number(&json!("0x+1A")), 0.0);
        assert_eq!(finite_number(&json!(true)), 1.0);
        assert_eq!(finite_number(&json!(f64::MAX)), f64::MAX);
        assert_eq!(finite_number(&json!("Infinity")), 0.0);
    }

    #[test]
    fn remote_metrics_are_optional_and_bounded() {
        let absent = clean(&json!({"mem":{"total":100}, "processes":[{}], "containers":[{}]})).unwrap();
        assert!(absent["mem"].get("cache").is_none());
        assert_eq!(absent["services"], json!([]));
        assert!(absent["diskIO"].is_null() && absent["dockerDisk"].is_null());
        assert_eq!(absent["processes"][0]["ppid"], 0);
        assert_eq!(absent["processes"][0]["start"], 0);
        assert_eq!(absent["containers"][0]["finishedAt"], 0);

        for (n, large) in [(7.0, false), (1e24, true)] {
            let bucket = json!({"total":n,"reclaimable":n});
            let svc = json!({"name":"a".repeat(300),"cpu":n,"mem":n,"pids":n});
            let s = clean(&json!({"mem":{"cache":n}, "services":vec![svc; 50], "diskIO":{"read":n,"write":n}, "processes":[{"ppid":n,"start":n}], "ports":[{"pid":1,"cpu":n,"mem":n},{"pid":2}],
                "containers":[{"finishedAt":n}], "dockerDisk":{"images":bucket,"containers":bucket,"buildCache":bucket}})).unwrap();
            let bytes = if large { 9_007_199_254_740_991.0 } else { n };
            let count = if large { i32::MAX as f64 } else { n };
            let stamp = if large { 253_402_300_799.0 } else { n };
            assert_eq!(s["mem"]["cache"], num(n));
            assert_eq!(s["services"].as_array().unwrap().len(), 40);
            let service = &s["services"][0];
            assert_eq!(service["name"].as_str().unwrap().len(), 256);
            assert_eq!(service["cpu"], num(if large { 6_553_600.0 } else { n }));
            assert_eq!(service["mem"], num(bytes));
            assert_eq!(s["ports"][0]["cpu"], service["cpu"]);
            assert_eq!(s["ports"][0]["mem"], num(bytes));
            assert_eq!(s["ports"][1]["cpu"], 0);
            assert_eq!(s["ports"][1]["mem"], 0);
            assert_eq!(service["pids"], num(count));
            assert_eq!(s["processes"][0]["ppid"], num(count));
            assert_eq!(s["processes"][0]["start"], num(stamp));
            assert_eq!(s["containers"][0]["finishedAt"], num(stamp));
            assert_eq!(s["diskIO"], json!({"read":num(bytes),"write":num(bytes)}));
            for k in ["images","containers","buildCache"] {
                assert_eq!(s["dockerDisk"][k], json!({"total":num(bytes),"reclaimable":num(bytes)}));
            }
        }
    }

    #[test]
    fn legacy_install_status_accepts_older_agent_snapshots() {
        for (snapshot, expected) in [(json!({}), true), (json!({"binary":crate::migration::OLD_AGENT}), true),
            (json!({"binary":"hunt-agent"}), false), (json!({"legacyInstall":true}), true)] {
            assert_eq!(clean(&snapshot).unwrap()["legacyInstall"], expected);
        }
    }

    #[test]
    fn agent_updates_run_a_fixed_command_over_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let c = crate::state::test_ctx(dir.path());
        std::fs::create_dir_all(dir.path().join(INSTALLER_RESOURCE).parent().unwrap()).unwrap();
        std::fs::write(dir.path().join(INSTALLER_RESOURCE), "a complete install has one").unwrap();
        let machine = json!({"id":"abcdefabcdef","host":"box.local","ssh":"me@box","agentFp":"a".repeat(64)});
        std::fs::create_dir_all(paths(&c.data).file.parent().unwrap()).unwrap();
        std::fs::write(&paths(&c.data).file, json!([machine]).to_string()).unwrap();
        let ms = Machines::default();
        *ms.master.lock().unwrap() = Some(Arc::new(Master { key: String::new(), cert: String::new(), fp: "b".repeat(64), action_key: None }));
        let ask = json!({"id":"abcdefabcdef","kind":"agent-update","target":"; reboot"});
        assert!(ms.terminal(&c, &ask).unwrap_err().msg.contains("isn't online"));
        let report = |snap| {
            let mut live = ms.live.lock().unwrap();
            let l = live.entry("abcdefabcdef".into()).or_default();
            (l.snap, l.at, l.error) = (clean(&snap), Some(now_ms()), None);
        };
        report(json!({"binary":"hunt-agent"}));
        let spec = ms.terminal(&c, &ask).unwrap().unwrap();
        assert_eq!(spec.args, ["-t", "--", "me@box", &UPDATE_COMMAND.replace("{key}", "AAAA AAAA AAAA AAAA")]);
        assert_eq!(UPDATE_COMMAND.matches('\'').count(), 2);
        assert!(spec.keep && spec.input.is_none());
        report(json!({"binary":crate::migration::OLD_AGENT}));
        let spec = ms.terminal(&c, &ask).unwrap().unwrap();
        assert!(spec.args[3].contains(&format!("--reinstall {} --master {}", "a".repeat(64), "b".repeat(64))));
        assert!(spec.input.is_none() && !spec.args[3].contains("read -r t"));
        ms.live.lock().unwrap().get_mut("abcdefabcdef").unwrap().error = Some("This machine's key changed".into());
        assert!(ms.terminal(&c, &ask).is_err());
        report(json!({"binary":"hunt-agent"}));
        ms.live.lock().unwrap().get_mut("abcdefabcdef").unwrap().at = Some(now_ms() - 15_000);
        assert!(ms.terminal(&c, &ask).is_err());
    }

    #[test]
    fn listener_metadata_survives_cleaning() {
        let s = clean(&json!({ "ports": [{"user":"svc","addr":"::1","unit":"x".repeat(150),"pid":1,"start":123}, {}], "containers": [{"ports":[{"publicPort":8080,"type":"tcp","ip":"::1","extra":1}]}, {}] })).unwrap();
        assert_eq!(s["ports"][0]["unit"], "x".repeat(128));
        assert_eq!(s["ports"][0]["start"], 123);
        assert_eq!(s["ports"][0]["user"], "svc");
        assert_eq!(s["ports"][1]["user"], "");
        assert_eq!(s["ports"][0]["addr"], "::1");
        assert_eq!(s["ports"][1]["addr"], "");
        assert_eq!(s["containers"][0]["ports"], json!([{"publicPort":8080,"type":"tcp","ip":"::1"}]));
        assert_eq!(s["containers"][1]["ports"], json!([]));
    }

    #[test]
    fn docker_commands_for_ssh_refuse_names_that_could_escape_the_remote_shell() {
        let ok = json!({ "id": "a".repeat(64), "name": "web", "state": "running", "project": "shop", "dir": "/srv/shop" });
        assert!(re("exec -it a{64} sh -c").is_match(&docker_command(std::slice::from_ref(&ok), "container-shell", ok.str_of("id")).unwrap()));
        assert!(docker_command(std::slice::from_ref(&ok), "stack-update", "shop").unwrap().contains("cd '/srv/shop' && $C -p 'shop' pull"));
        let with = |k: &str, v: &str| { let mut c = ok.clone(); c[k] = json!(v); c };
        let evil = [with("id", "a1;rm -rf /"), with("project", "x';reboot;'"), with("dir", "/srv/$(reboot)"), with("dir", "/srv/`reboot`"), with("dir", "/srv/a'b")];
        for c in &evil {
            for (kind, target) in [("container-shell", c.str_of("id")), ("stack-update", c.str_of("project"))] {
                if let Ok(cmd) = docker_command(std::slice::from_ref(c), kind, target) { assert!(!cmd.contains("reboot") && !cmd.contains("rm -rf"), "{kind} let through: {cmd}"); }
            }
        }
        let stopped = with("state", "exited");
        assert!(docker_command(&[stopped], "container-shell", ok.str_of("id")).unwrap_err().msg.contains("isn't running"));
    }

    #[test]
    fn pairing_proof_matches_the_agents_hmac() {
        // Golden v1 pairing proof shared with the Go agent.
        let proof = "42e11d207e7851fa3abe35d6bc73f4a3b224a7fd77332a47ea642ac8cc787740";
        assert!(pair_proof_ok("tok", "aa", "bb", proof));
        assert!(!pair_proof_ok("tok", "aa", "bc", proof));
        assert!(!pair_proof_ok("tok", "aa", "bb", &proof[..10]));
        assert!(!pair_proof_ok("tok", "aa", "bb", "zz"));
        assert_eq!(key_code("abcdef0123456789ffff"), "ABCD EF01 2345 6789");
    }

    #[test]
    fn ssh_reasons() {
        assert_eq!(ssh_reason(None, 22), None);
        assert_eq!(ssh_reason(Some("refused"), 2222).as_deref(), Some("SSH port 2222 closed"));
        assert_eq!(ssh_reason(Some("dns"), 22).as_deref(), Some("Unknown host"));
        assert_eq!(ssh_reason(Some("timeout"), 22).as_deref(), Some("SSH port 22 not answering"));
        assert_eq!(ssh_reason(Some("unreachable"), 22).as_deref(), Some("Host unreachable"));
        assert_eq!(ssh_g_dest("user me\nhostname example.local\nport 2222\n"), Some(("example.local".into(), 2222)));
        assert_eq!(ssh_g_dest("hostname x\n"), None);
        assert_eq!(ssh_g_dest("hostname x\nport 22\nproxyjump bastion\n"), None);
        assert_eq!(ssh_g_dest("hostname x\nport 22\nproxycommand nc %h %p\n"), None);
        assert_eq!(ssh_g_dest("hostname x\nport 22\nproxycommand none\n"), Some(("x".into(), 22)));
    }

    #[test]
    fn targets_use_only_a_unique_literal_alias() {
        let m = json!({ "host": "Example.local" });
        let cfg = "Host ignored\n Match all\n HostName example.local\nHost *.local\n HostName example.local\nHost a b\n HostName example.local\n";
        assert_eq!(ssh_target(&m, || cfg.into()), "Example.local");
        let cfg = format!("{cfg}Host lab\n HostName example.local\n");
        assert_eq!(ssh_target(&m, || cfg.clone()), "lab");
        assert_eq!(ssh_target(&m, || format!("{cfg}Host other\n HostName example.local")), "Example.local");
        assert_eq!(ssh_target(&json!({"ssh":"admin@lab","host":"10.0.0.5"}), || panic!("config read")), "admin@lab");
    }

    #[test]
    fn install_shell_keeps_status_and_token_local() {
        for ssh in [false, true] {
            let cmd = Machines::install_shell("example", "abcd", "--port 7337", "sampletoken", ssh);
            assert!(!re(r"\bfunction\s|\b\w+\s*\(\s*\)").is_match(&cmd));
            assert!(cmd.contains(r#"if [ "$(id -u)" = 0 ]; then set -- sh"#));
            assert!(cmd.contains("then set -- sudo sh") && cmd.contains("then set -- doas sh"));
            assert!(cmd.contains(r#"rc=$?; rm -rf "$d"; exit "$rc""#));
            assert!(cmd.contains(r#"printf "%s\n" "$t" | "$@" "$d/i.sh" --port 7337"#));
            if ssh {
                assert!(cmd.starts_with("sh -c '") && cmd.ends_with('\'') && !cmd.contains("sampletoken"));
            } else {
                assert!(cmd.starts_with("(t=sampletoken; ") && cmd.ends_with(')'));
                assert_eq!(cmd.matches("sampletoken").count(), 1);
            }
        }
    }

    #[test]
    fn default_names_keep_ip_addresses() {
        for host in ["192.0.2.10", "2001:db8::10", "2001:db8::192.0.2.10", "[2001:db8::192.0.2.10]"] { assert_eq!(default_name(host), host); }
        assert_eq!(default_name("lab.example"), "lab");
    }

    #[test]
    fn small_parsers() {
        assert_eq!(first_grapheme("👩‍💻 dev"), "👩‍💻");
        assert_eq!(first_grapheme("🇪🇬x"), "🇪🇬");
        assert_eq!(first_grapheme("👍🏽!"), "👍🏽");
        assert_eq!(first_grapheme("ab"), "a");
        assert_eq!(first_grapheme(""), "");
        assert_eq!(ssh_config_hosts("Host nas\n  HostName 192.168.1.20\nHost *.corp\n  HostName x\nHost a b\n HostName y\n"), [("192.168.1.20".to_string(), "nas".to_string())]);
        assert_eq!(parse_sessions("tmux main 3 1\nzellij dev\ntmux bad;name 1 0\nnoise\n"), [
            json!({ "mux": "tmux", "name": "main", "windows": 3, "attached": true }), json!({ "mux": "zellij", "name": "dev", "windows": 1, "attached": false })]);
        assert_eq!(series(&(0..100).map(|x| x as f64 / 3.0).collect::<Vec<_>>()).len(), 51);
    }

    #[test]
    fn disk_alerts_use_the_reported_available_space() {
        for (used, severity) in [(85, "warning"), (95, "critical")] {
            let mut st = Live::default();
            st.snap = clean(&json!({"disks": [{"mount": "/", "total": 100, "used": used}]}));
            let items = attention(&json!({"id": "m"}), &mut st, "online", 0);
            assert_eq!(items[0]["severity"], severity);
            assert_eq!(items[0]["free"], json!((100 - used) as f64));
        }
    }

    #[test]
    fn rules_for_a_remote_machine() {
        let m = json!({ "id": "m1" });
        let mut st = Live::default();
        let mut now = 1_000_000_000_000;
        // a server busy 4 cores for 6 minutes, memory at 95%, a stopped container
        for _ in 0..(6 * 12) {
            let s = json!({ "cpu": { "usage": 50 }, "mem": { "total": 100, "used": 95 }, "processes": [{ "pid": 7, "name": "postgres", "user": "pg", "cpu": 400, "mem": 1048576 }],
                "containers": [{ "id": "c2", "name": "old", "state": "exited" }, { "id": "c1", "name": "web", "state": "running", "cpu": 1, "mem": 0 }], "disks": [{ "mount": "/", "total": 100, "used": 96 }] });
            record(&mut st, &s, now);
            watch_procs(&mut st, &s, now);
            st.snap = Some(s);
            now += 5000;
        }
        let types: Vec<String> = attention(&m, &mut st, "online", now - 5000).iter().map(|i| i.str_of("id").to_string()).collect();
        assert_eq!(types, ["m1:cpu:7", "m1:stopped:c2", "m1:disk:/", "m1:pressure:"]);
        st.snap = Some(json!({"containers":[{"state":"restarting","id":"web","status":"Restarting (5) 3 seconds ago"}]}));
        let crash = &attention(&m, &mut st, "online", now)[0];
        assert_eq!(crash["value"], 5);
        assert_eq!(crash["severity"], "critical");
        st.at = Some(now);
        assert_eq!(attention(&m, &mut st, "offline", now)[0]["type"], "offline");
    }

    #[test]
    fn nothing_held_for_minutes_nobody_read() {
        let s = json!({ "cpu": { "usage": 95 }, "mem": { "total": 100, "used": 95 }, "processes": [{ "pid": 7, "name": "build", "cpu": 400 }],
            "net": [{ "name": "eth0", "rx": 10, "tx": 1 }, { "name": "wg0", "rx": 9, "tx": 1, "virtual": true }] });
        assert_eq!(clean(&s).unwrap()["net"].as_array().unwrap().iter().map(|i| i["virtual"] == true).collect::<Vec<_>>(), [false, true]);
        let ahead = |theirs: i64| clock_ahead(&Live { at: Some(1_000_000_000), snap: Some(json!({ "at": theirs })), ..Default::default() });
        assert_eq!([992_800, 1_003_600, 999_998, 0].map(ahead), [-7200, 3600, 0, 0], "2 s is the answer's own delay; 0 is an agent that sent no time");
        let types = |ages: &[i64]| {
            let (mut st, now) = (Live::default(), 1_000_000_000_000);
            for a in ages { record(&mut st, &s, now - a * 1000); watch_procs(&mut st, &s, now - a * 1000); }
            assert_eq!((st.hist[0].rx, st.hist[0].tx), (10.0, 1.0), "traffic through wg0 is already in eth0");
            st.snap = Some(clean(&s).unwrap());
            attention(&json!({ "id": "m" }), &mut st, "online", now).iter().map(|i| i.str_of("type").to_string()).collect::<Vec<_>>()
        };
        assert_eq!(types(&[840, 837, 3, 0]), Vec::<String>::new(), "two short looks, 14 minutes apart");
        assert_eq!(types(&(0..=14).rev().map(|m| m * 60).collect::<Vec<_>>()), ["cpu", "pressure", "busy"], "read every minute with no page open");
    }

    #[test]
    fn a_long_hostname_still_fits_a_certificate() {
        assert_eq!(subject("mac.local"), "/CN=hunt-master mac.local");
        assert_eq!(subject(&"h".repeat(200)).len(), "/CN=".len() + 64);
    }

    #[cfg(not(windows))] // no openssl to play the agent
    #[tokio::test(flavor = "multi_thread")]
    async fn machines_that_never_answer_hold_up_nothing() {
        use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("pending-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = crate::state::test_ctx(&dir);
        let src = &c.sources.machines;
        let master = src.master(&c).await.map_err(|e| e.msg).unwrap();
        let listen = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = |l: &std::net::TcpListener| l.local_addr().unwrap().port();
        let (silent, agent) = ([listen(), listen()], listen());
        let closed = port(&listen());
        // an agent that holds the token
        let (key, cert) = pin::tests::keypair(&dir, "agent", true);
        let agent_fp = pin::pem_fingerprint(&cert).unwrap();
        let config = Arc::new(rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![CertificateDer::from_pem_slice(cert.as_bytes()).unwrap()],
            PrivateKeyDer::from_pem_slice(pin::normalize_key(&key).as_bytes()).unwrap()).unwrap());
        let token = "ab".repeat(32);
        let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).unwrap();
        mac.update(format!("{}{}|{}", crate::migration::PAIR_DOMAIN, agent_fp, master.fp).as_bytes());
        let proof: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let body = json!({ "agentFp": agent_fp, "proof": proof }).to_string();
        let pending = |id: &str, port: u16| json!({ "id": id, "name": id, "host": "127.0.0.1", "port": port, "token": token, "scope": {}, "addedAt": 1 });
        let list = json!([pending("silent1", port(&silent[0])), pending("silent2", port(&silent[1])), pending("ready", port(&agent)),
            { "id": "paired", "name": "paired", "host": "127.0.0.1", "port": closed, "agentFp": "00", "scope": {}, "addedAt": 1 }]);
        std::fs::write(paths(&dir).file, list.to_string()).unwrap();
        std::thread::spawn(move || {
            let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(config).unwrap(), agent.accept().unwrap().0);
            let (mut req, mut buf) = (vec![], [0u8; 1024]);
            while !req.ends_with(b"}") { match tls.read(&mut buf) { Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]), _ => break } }
            let _ = tls.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            tls.conn.send_close_notify();
            let _ = tls.flush();
        });
        let status = |v: &Value, id: &str| v["machines"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap().str_of("status").to_string();
        let at = std::time::Instant::now();
        let first = src.scan(&c).await.map_err(|e| e.msg).unwrap();
        assert!(at.elapsed() < secs(2), "the paired machine waited {:?}", at.elapsed());
        assert_eq!([status(&first, "silent1"), status(&first, "paired")], ["pending", "offline"]);
        // the attempt saves its own result: the agent won't take the token twice
        for _ in 0..100 {
            if load(&dir).iter().any(|m| m["id"] == "ready" && has(m, "agentFp")) { break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let next = src.scan(&c).await.map_err(|e| e.msg).unwrap();
        assert_eq!([status(&next, "ready"), status(&next, "silent2")], ["confirm", "pending"]);
        assert!(at.elapsed() < secs(8), "{:?}", at.elapsed());
        // with nothing paired to keep waiting, both are asked at once and the answer is in this scan
        std::fs::write(paths(&dir).file, json!([list[0], list[1]]).to_string()).unwrap();
        let at = std::time::Instant::now();
        let last = src.scan(&c).await.map_err(|e| e.msg).unwrap();
        assert!(at.elapsed() < secs(7), "one after the other: {:?}", at.elapsed());
        assert_ne!(last["machines"][0]["note"], "Waiting for the agent…");
        drop(silent);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pairing_preserves_concurrent_edits_and_removals() {
        let result = |id| (json!({"id":id,"token":"original"}), json!({"id":id,"agentFp":"fp","confirmed":false}));
        let mut list = vec![json!({"id":"keep","token":"original","name":"renamed"}), json!({"id":"retry","token":"new"})];
        merge_pairings(&mut list, vec![result("gone"), result("keep"), result("retry")]);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"], "renamed");
        assert_eq!(list[0]["agentFp"], "fp");
        assert!(list[0].get("token").is_none());
        assert_eq!(list[1], json!({"id":"retry","token":"new"}));
    }

    #[test]
    fn the_saved_machines_still_load() {
        // read-only: the file the Node app wrote parses, and each paired machine has a pin to check against
        let f = home().join("Library/Application Support/Hunt/machines.json");
        let Ok(text) = std::fs::read_to_string(&f) else { return };
        let list: Vec<Value> = serde_json::from_str(&text).expect("machines.json parses");
        for m in list.iter().filter(|m| has(m, "agentFp")) {
            let cert = m.str_of("agentCert");
            assert_eq!(pin::pem_fingerprint(cert).as_deref(), Some(m.str_of("agentFp")), "agentCert hashes to agentFp");
        }
        let dir = home().join("Library/Application Support/Hunt");
        if let (Ok(key), Ok(cert)) = (std::fs::read_to_string(dir.join("master-key.pem")), std::fs::read_to_string(dir.join("master-cert.pem"))) {
            let master = Master { fp: pin::pem_fingerprint(&cert).unwrap(), key, cert, action_key: None };
            pin::client(&master, Some("00")).expect("the master key loads into rustls");
        }
    }
}

#[cfg(test)]
#[test]
fn snapshot_coercion_keeps_singleton_numbers_and_caps_before_filtering() {
    let services = [vec![json!(false); 39], vec![json!([]), json!({"name":"late"})]].concat();
    let s = clean(&json!({
        "version": "é".repeat(33), "uptime": [" 0X20 "], "at": [[5]],
        "cpu": {"usage": [true], "load": ["3e2", {}, "NaN", 4]},
        "services": services
    })).unwrap();
    assert_eq!(s["version"], "é".repeat(32));
    assert_eq!(s["uptime"], 32);
    assert_eq!(s["at"], 0);
    assert_eq!(s["cpu"], json!({"usage":1,"load":[300,0,0]}));
    assert_eq!(s["services"], json!([{"name":"","mem":0,"cpu":0,"pids":0}]));
}
