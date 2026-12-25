//! Kubernetes mode of the Containers tab: one resource type of one context and namespace, via kubectl.
//! Reading never writes the kubeconfig: the chosen context and namespace live here and go out as
//! --context / -n by each fetch. Clusters made on this Mac are in k8s/clusters.rs. kubectl runs only when a page asks: no polling, no shared selection.
use crate::state::Ctx;
use crate::util::{find_bin, home, now_ms, run, ApiErr, ApiResult, Get};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

#[cfg_attr(not(target_os = "macos"), path = "../other/clusters.rs")]
mod clusters;
#[cfg(target_os = "macos")]
mod kubeconfig;

const T: Duration = Duration::from_secs(8);
/// describe (several API calls, each up to --request-timeout=12s) and logs
const SLOW: Duration = Duration::from_secs(30);
pub const CAP: usize = 500;
const RECHECK_MS: i64 = 60_000;

#[derive(Default)]
struct Cfg { mtimes: Vec<Option<SystemTime>>, contexts: Vec<Value>, current: String }

#[derive(Default)]
pub struct K8s {
    /// one kubectl scan at a time, across every page
    scan_lock: tokio::sync::Mutex<()>,
    /// (when checked, kubectl's path)
    bin: Mutex<(i64, Option<String>)>,
    cfg: Mutex<Cfg>,
    /// context -> (when listed, its namespaces or the error), kept a minute
    ns: Mutex<HashMap<String, (i64, Result<Vec<String>, String>)>>,
    clusters: clusters::Clusters,
}

fn kubeconfigs() -> Vec<PathBuf> {
    match std::env::var("KUBECONFIG") {
        Ok(v) if !v.is_empty() => std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect(),
        _ => vec![home().join(".kube/config")],
    }
}

/// `kubectl config view -o json`: [{name, namespace}] and the current context
pub fn contexts(v: &Value, aws: &str) -> (Vec<Value>, String) {
    let list = v["contexts"].as_array().map(|a| a.iter().map(|c| {
        let mut x = json!({ "name": c["name"], "namespace": c["context"]["namespace"].as_str().unwrap_or("default") });
        let user = v["users"].as_array().and_then(|u| u.iter().find(|u| u["name"] == c["context"]["user"]));
        if let Some(l) = user.and_then(|u| login(&u["user"]["exec"], aws)) { x["login"] = json!(l); }
        x
    }).collect()).unwrap_or_default();
    (list, v["current-context"].as_str().unwrap_or("").to_string())
}

/// The sign-in command an exec auth plugin needs, when the kubeconfig and ~/.aws/config say it:
/// `aws sso login` only for a profile with sso_ settings, else gcloud. `aws` is ~/.aws/config's text (never credentials).
fn login(exec: &Value, aws: &str) -> Option<String> {
    let cmd = exec["command"].as_str()?;
    if cmd.contains("gcloud") { return Some("gcloud auth login".into()); }
    if !(cmd.ends_with("aws") || cmd.ends_with("aws.exe")) { return None; }
    let args: Vec<&str> = exec["args"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let flag = args.iter().enumerate().find_map(|(i, a)| if *a == "--profile" { args.get(i + 1).copied() } else { a.strip_prefix("--profile=") });
    let env = exec["env"].as_array().and_then(|e| e.iter().find(|e| e["name"] == "AWS_PROFILE")).and_then(|e| e["value"].as_str());
    let own = std::env::var("AWS_PROFILE").ok();
    let profile = flag.or(env).or(own.as_deref()).unwrap_or("default");
    let heads = [format!("[profile {profile}]"), if profile == "default" { "[default]".into() } else { String::new() }];
    let sso = aws.lines().map(str::trim).skip_while(|l| !heads.iter().any(|h| h == l)).skip(1).take_while(|l| !l.starts_with('[')).any(|l| l.starts_with("sso_"));
    sso.then(|| format!("aws sso login --profile {}", crate::util::shq(profile)))
}

fn aws_config() -> String {
    let p = std::env::var_os("AWS_CONFIG_FILE").map(PathBuf::from).unwrap_or_else(|| home().join(".aws/config"));
    std::fs::read_to_string(p).unwrap_or_default()
}

fn when(x: &Value) -> Value { x["metadata"]["creationTimestamp"].clone() }

pub fn pod(p: &Value) -> Value {
    let list = |k: &str| p["status"][k].as_array().cloned().unwrap_or_default();
    let (st, init) = (list("containerStatuses"), list("initContainerStatuses"));
    let specs = p["spec"]["initContainers"].as_array().map_or(&[][..], |a| a);
    let condition = |t: &str| p["status"]["conditions"].as_array().is_some_and(|a| a.iter().any(|c| c["type"] == t && c["status"] == "True"));
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(String::from);
    let reason = |c: &Value| text(&c["state"]["waiting"]["reason"]).or_else(|| {
        let t = Some(&c["state"]["terminated"]).filter(|t| t.is_object())?;
        text(&t["reason"]).or_else(|| Some(match t["signal"].as_i64().unwrap_or(0) { 0 => format!("ExitCode:{}", t["exitCode"]), n => format!("Signal:{n}") }))
    });
    // READY, STATUS and RESTARTS as `kubectl get pods` prints them: Init:CrashLoopBackOff, OOMKilled and friends say more than "Running".
    // Native sidecars (restartPolicy Always) keep running: they never "finish" init, and count with the pod's own containers.
    // An init container that finished no longer counts
    let sidecar = |name: &Value| specs.iter().any(|s| s["name"] == *name && s["restartPolicy"] == "Always");
    let up = |c: &Value| sidecar(&c["name"]) && c["started"] != false && c["state"]["running"].is_object();
    let stuck = init.iter().position(|c| c["state"]["terminated"]["exitCode"] != 0 && !up(c));
    let pending = stuck.filter(|_| !condition("Initialized")); // a sidecar can fail later on
    let restarts = |l: &mut dyn Iterator<Item = &Value>| l.filter_map(|c| c["restartCount"].as_u64()).sum::<u64>();
    let total = p["spec"]["containers"].as_array().map_or(st.len(), |a| a.len()) + specs.iter().filter(|s| sidecar(&s["name"])).count();
    let ready = st.iter().chain(init.iter().filter(|c| up(c))).filter(|c| c["ready"] == true).count();
    let gated = p["status"]["conditions"].as_array().is_some_and(|a| a.iter().any(|c| c["type"] == "PodScheduled" && c["reason"] == "SchedulingGated"));
    let whole = if let Some(i) = stuck { format!("Init:{}", reason(&init[i]).filter(|r| r != "PodInitializing").unwrap_or_else(|| format!("{i}/{}", init.len().max(specs.len())))) }
        else if gated { "SchedulingGated".into() }
        else { text(&p["status"]["reason"]).or_else(|| text(&p["status"]["phase"])).unwrap_or_else(|| "Unknown".into()) };
    let deleting = !p["metadata"]["deletionTimestamp"].is_null();
    let phase = if deleting && p["status"]["reason"] == "NodeLost" { "Unknown".into() }
        else if deleting && p["status"]["phase"] != "Succeeded" && p["status"]["phase"] != "Failed" { "Terminating".into() }
        else if pending.is_some() { whole }
        else { match st.iter().find_map(reason) {
            Some(r) if r == "Completed" && st.iter().any(|c| c["ready"] == true && c["state"]["running"].is_object()) => if condition("Ready") { "Running" } else { "NotReady" }.into(),
            r => r.unwrap_or(whole),
        } };
    let owner = p["metadata"]["ownerReferences"].get(0).map(|o| format!("{}/{}", o["kind"].as_str().unwrap_or(""), o["name"].as_str().unwrap_or("")));
    json!({
        "name": p["metadata"]["name"], "phase": phase, "ready": format!("{ready}/{total}"),
        "restarts": match pending { Some(i) => restarts(&mut init[..=i].iter()), None => restarts(&mut st.iter().chain(init.iter().filter(|c| sidecar(&c["name"])))) },
        "node": p["spec"]["nodeName"], "age": when(p), "owner": owner,
        // what a ReplicaSet appends to its Deployment's name: Hide strips exactly this (js/rowmenu.js k8sWho)
        "hash": p["metadata"]["labels"]["pod-template-hash"],
    })
}

pub fn deployment(d: &Value) -> Value {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    json!({
        "name": d["metadata"]["name"], "ready": n(&d["status"]["readyReplicas"]), "desired": d["spec"]["replicas"].as_u64().unwrap_or(1),
        "updated": n(&d["status"]["updatedReplicas"]), "available": n(&d["status"]["availableReplicas"]), "age": when(d),
    })
}

pub fn daemonset(d: &Value) -> Value {
    let n = |k: &str| d["status"][k].as_u64().unwrap_or(0);
    json!({ "name": d["metadata"]["name"], "desired": n("desiredNumberScheduled"), "current": n("currentNumberScheduled"), "ready": n("numberReady"), "age": when(d) })
}

/// duration is the page's to work out from start and end (end null: still running).
/// A failed job ends when its Failed condition was set.
pub fn job(j: &Value) -> Value {
    let failed = j["status"]["conditions"].as_array().into_iter().flatten().find(|c| c["type"] == "Failed" && c["status"] == "True");
    let end = if j["status"]["completionTime"].is_string() { j["status"]["completionTime"].clone() } else { failed.map_or(Value::Null, |c| c["lastTransitionTime"].clone()) };
    json!({ "name": j["metadata"]["name"], "completions": format!("{}/{}", j["status"]["succeeded"].as_u64().unwrap_or(0), j["spec"]["completions"].as_u64().unwrap_or(1)),
        "failed": failed.is_some(), "start": j["status"]["startTime"], "end": end, "age": when(j) })
}

pub fn cronjob(j: &Value) -> Value {
    json!({ "name": j["metadata"]["name"], "schedule": j["spec"]["schedule"], "suspend": j["spec"]["suspend"].as_bool().unwrap_or(false),
        "lastSchedule": j["status"]["lastScheduleTime"], "age": when(j) })
}

/// load balancer ingress points: ip or hostname
fn lb(x: &Value) -> Vec<String> {
    x["status"]["loadBalancer"]["ingress"].as_array().map(|a| a.iter().filter_map(|i| i["ip"].as_str().or(i["hostname"].as_str()).map(String::from)).collect()).unwrap_or_default()
}

pub fn service(s: &Value) -> Value {
    let mut ext = lb(s);
    if let Some(n) = s["spec"]["externalName"].as_str() { ext.push(n.to_string()); } // type ExternalName
    ext.extend(s["spec"]["externalIPs"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)));
    let ports: Vec<String> = s["spec"]["ports"].as_array().into_iter().flatten().map(|p| {
        let proto = p["protocol"].as_str().unwrap_or("TCP");
        match p["nodePort"].as_u64() { Some(n) => format!("{}:{n}/{proto}", p["port"]), None => format!("{}/{proto}", p["port"]) }
    }).collect();
    let sel: Vec<String> = s["spec"]["selector"].as_object().into_iter().flatten().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect();
    json!({ "name": s["metadata"]["name"], "type": s["spec"]["type"], "clusterIP": s["spec"]["clusterIP"], "externalIP": ext.join(","), "ports": ports.join(","), "selector": sel.join(","), "age": when(s) })
}

pub fn ingress(i: &Value) -> Value {
    let class = i["spec"]["ingressClassName"].as_str().or(i["metadata"]["annotations"]["kubernetes.io/ingress.class"].as_str());
    let hosts: Vec<&str> = i["spec"]["rules"].as_array().into_iter().flatten().filter_map(|r| r["host"].as_str()).collect();
    json!({ "name": i["metadata"]["name"], "class": class, "hosts": hosts.join(","), "address": lb(i).join(","), "age": when(i) })
}

fn keys(x: &Value, fields: &[&str]) -> usize { fields.iter().map(|f| x[*f].as_object().map_or(0, |o| o.len())).sum() }

pub fn configmap(c: &Value) -> Value { json!({ "name": c["metadata"]["name"], "keys": keys(c, &["data", "binaryData"]), "age": when(c) }) }

/// a count of keys, never the values
pub fn secret(s: &Value) -> Value { json!({ "name": s["metadata"]["name"], "type": s["type"], "keys": keys(s, &["data", "stringData"]), "age": when(s) }) }

pub fn node(n: &Value) -> Value {
    let ready = n["status"]["conditions"].as_array().into_iter().flatten().find(|c| c["type"] == "Ready").map_or(false, |c| c["status"] == "True");
    let mut status = if ready { "Ready" } else { "NotReady" }.to_string();
    if n["spec"]["unschedulable"] == true { status += ",SchedulingDisabled"; }
    let roles: Vec<&str> = n["metadata"]["labels"].as_object().into_iter().flatten().filter_map(|(k, _)| k.strip_prefix("node-role.kubernetes.io/")).collect();
    json!({ "name": n["metadata"]["name"], "status": status, "roles": if roles.is_empty() { "<none>".to_string() } else { roles.join(",") }, "version": n["status"]["nodeInfo"]["kubeletVersion"], "age": when(n) })
}

/// when an event last happened: its age column and its sort key
fn last_seen(e: &Value) -> Value {
    [&e["series"]["lastObservedTime"], &e["lastTimestamp"], &e["eventTime"], &e["metadata"]["creationTimestamp"]].into_iter().find(|v| v.is_string()).cloned().unwrap_or(Value::Null)
}

pub fn event(e: &Value) -> Value {
    let o = &e["involvedObject"];
    json!({ "name": e["metadata"]["name"], "type": e["type"], "reason": e["reason"], "object": format!("{}/{}", o["kind"].as_str().unwrap_or(""), o["name"].as_str().unwrap_or("")),
        "message": e["message"], "age": last_seen(e) })
}

/// (kubectl resource, cluster scoped, trimmer)
pub const KINDS: [(&str, bool, fn(&Value) -> Value); 12] = [
    ("pods", false, pod), ("deployments", false, deployment), ("statefulsets", false, deployment), ("daemonsets", false, daemonset),
    ("jobs", false, job), ("cronjobs", false, cronjob), ("services", false, service), ("ingresses", false, ingress),
    ("configmaps", false, configmap), ("secrets", false, secret), ("nodes", true, node), ("events", false, event),
];

/// A `get … -o json` List, trimmed and capped: (rows, truncated). Events newest first, before the cap.
pub fn rows(kind: &str, f: fn(&Value) -> Value, mut v: Value) -> (Vec<Value>, bool) {
    if kind == "events" {
        if let Some(a) = v["items"].as_array_mut() { a.sort_by_cached_key(|e| std::cmp::Reverse(last_seen(e).as_str().unwrap_or("").to_string())); }
    }
    trim(&v, f)
}

/// A `get … -o json` List, trimmed and capped: (rows, truncated)
pub fn trim(v: &Value, f: fn(&Value) -> Value) -> (Vec<Value>, bool) {
    let items = v["items"].as_array().map(|a| a.as_slice()).unwrap_or_default();
    (items.iter().take(CAP).map(f).collect(), items.len() > CAP)
}

#[derive(PartialEq, Debug)]
enum Fail { Timeout, Missing, Forbidden, Config, Unreachable, Network, Auth, NotFound }

/// One reading of a failed kubectl: the server's own reason first, then keywords
fn classify(o: &crate::util::Out) -> Option<Fail> {
    let e = o.stderr.trim();
    let has = |ws: &[&str]| ws.iter().any(|w| e.contains(w));
    // "Error from server (Reason): …" is kubectl relaying the API's verdict: trust it over any keyword
    let reason = e.split("Error from server (").nth(1).and_then(|r| r.split(')').next());
    // any reason means the API answered: no network or auth keyword applies past this
    if let Some(r) = reason {
        return match r {
            "NotFound" => Some(Fail::NotFound), "Forbidden" => Some(Fail::Forbidden), "Unauthorized" => Some(Fail::Auth), "Timeout" | "ServerTimeout" => Some(Fail::Timeout),
            _ if has(&["previous terminated container", "is not valid for pod"]) || (has(&["container"]) && has(&["not found"])) => Some(Fail::NotFound),
            _ => None,
        };
    }
    if e == "timed out" || (o.code == -1 && e.is_empty()) { Some(Fail::Timeout) }
    else if o.code == -1 && has(&["No such file", "not found"]) { Some(Fail::Missing) }
    // a failing exec plugin comes wrapped in "Unable to connect to the server: getting credentials: exec: …"
    else if has(&["getting credentials", "exec:", "exec plugin"]) { Some(Fail::Auth) }
    else if has(&["is forbidden", "(Forbidden)"]) { Some(Fail::Forbidden) }
    else if has(&["context was not found", "no configuration has been provided", "invalid configuration", "error loading config", "No contexts in your kubeconfig"])
        || (has(&["context \""]) && has(&["\" does not exist"])) { Some(Fail::Config) }
    else if has(&["Unauthorized", "token", "provide credentials", "You must be logged in"]) { Some(Fail::Auth) }
    else if has(&["context deadline exceeded", "Client.Timeout exceeded", "TLS handshake timeout"]) { Some(Fail::Timeout) }
    else if has(&["i/o timeout", "connection refused", "was refused - did you specify"]) || cfg!(windows) && has(&["actively refused"]) { Some(Fail::Unreachable) }
    else if has(&["Unable to connect", "x509", "no such host", "proxyconnect", "proxy"]) { Some(Fail::Network) }
    else if has(&["(NotFound)", "doesn't have a resource type", "not found", "is not valid for pod"]) { Some(Fail::NotFound) }
    else if o.code == -1 { Some(Fail::Timeout) } else { None }
}

// klog lines (E0101 12:00:00.000 …) are noise around the real message
fn klog(l: &str) -> bool { let b = l.as_bytes(); b.len() > 4 && b"EIW".contains(&b[0]) && b[1..5].iter().all(u8::is_ascii_digit) }

/// A failed kubectl as the page draws it: {kind, title, detail, hint, raw}. `on` names the context in the title.
fn fail(o: &crate::util::Out, on: &str) -> Value {
    let e = o.stderr.trim();
    let has = |w: &str| e.contains(w);
    let (on, at) = if on.is_empty() { ("the cluster", "The cluster") } else { (on, on) };
    let class = classify(o);
    // the last line that says something: klog noise and Warnings are skipped
    let lines: Vec<&str> = e.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let said: Vec<&str> = lines.iter().copied().filter(|l| !klog(l) && !l.starts_with("Warning:")).collect();
    // a wrapped exec plugin: its own last line ("Token has expired…") says more than kubectl's wrapper
    let plugin = if has("exec:") { said.iter().rev().find(|l| !l.contains("getting credentials") && !l.contains("Unable to connect")).copied() } else { None };
    let detail = plugin.or(said.last().copied()).or(lines.last().copied()).filter(|l| *l != "timed out").unwrap_or(if class == Some(Fail::Timeout) { "kubectl timed out" } else { "" });
    let (kind, title, hint) = match class {
        Some(Fail::Missing) => ("kubectl_missing", "kubectl isn't installed".into(), if cfg!(target_os = "macos") { "Install it with brew install kubectl, then Retry." } else { "Install it, then Retry." }.into()),
        Some(Fail::Forbidden) => ("forbidden", "No access".into(), "Your user can't list this here. Ask for RBAC access, or pick another namespace.".into()),
        Some(Fail::Config) => ("config", "Kubeconfig problem".into(), "Check ~/.kube/config (or KUBECONFIG) for this context.".into()),
        Some(Fail::Auth) => ("auth", format!("Couldn't sign in to {on}"), if has("exec") { "The credentials plugin failed. Sign in again, then Retry." } else { "Your token was rejected or has expired. Sign in again, then Retry." }.into()),
        Some(Fail::NotFound) if has("previous terminated container") => ("notfound", "No previous container".into(), "It hasn't restarted, so there are no earlier logs.".into()),
        Some(Fail::NotFound) if has("is not valid for pod") || (has("container") && has("not found")) => ("notfound", "Container not found".into(), "Pick another container from the list.".into()),
        Some(Fail::NotFound) => ("notfound", "Not found".into(), "It may have been deleted, or this cluster doesn't serve that type.".into()),
        Some(Fail::Timeout) => ("timeout", format!("{at} didn't answer in time"), "The API server is slow, or off your VPN. Retry in a moment.".into()),
        Some(Fail::Unreachable) => ("network", format!("Can't reach {on}"), "Check your VPN. Private endpoints (like EKS) need it.".into()),
        Some(Fail::Network) if has("x509") => ("network", format!("Can't trust {on}"), "Its certificate isn't trusted. Check the CA in your kubeconfig.".into()),
        Some(Fail::Network) => ("network", format!("Can't reach {on}"), "DNS or proxy failed. Check your VPN, network or proxy settings.".into()),
        None => ("other", "kubectl failed".into(), String::new()),
    };
    let detail = if detail.is_empty() { format!("kubectl exited with {}", o.code) } else { detail.to_string() };
    let mut raw = e.to_string();
    if raw.len() > 4096 { let mut i = 4096; while !raw.is_char_boundary(i) { i -= 1; } raw.truncate(i); }
    json!({ "kind": kind, "title": title, "detail": detail, "hint": hint, "raw": raw })
}

/// The one-line form, for hints (namespaces) and the kubeconfig read: the same reading as fail()
fn err(o: &crate::util::Out, on: &str) -> String { let f = fail(o, on); format!("{}: {}", f["title"].as_str().unwrap_or(""), f["detail"].as_str().unwrap_or("")) }

/// A kubeconfig that couldn't be read or has no such context, as a card
/// kubectl config view's raw stderr goes through as is; a timeout or missing kubectl keeps its own kind
fn config_fail(o: &crate::util::Out) -> Value {
    let mut f = fail(o, "");
    if !matches!(f["kind"].as_str(), Some("timeout" | "kubectl_missing")) {
        f["kind"] = json!("config"); f["title"] = json!("Kubeconfig problem"); f["hint"] = json!("Check ~/.kube/config (or KUBECONFIG), then Retry.");
    }
    f
}
fn no_contexts() -> Value { config_fail(&crate::util::Out { code: 1, stderr: "No contexts in your kubeconfig".into(), ..Default::default() }) }

/// Describe, YAML and logs stop here: enough to read, not enough to choke the page
const MAX_TEXT: usize = 1 << 20;
fn cap_text(mut s: String) -> String {
    if s.len() > MAX_TEXT { let mut i = MAX_TEXT; while !s.is_char_boundary(i) { i -= 1; } s.truncate(i); s.push_str("\n… cut at 1 MB"); }
    s
}

/// A Secret never leaves here with its values: data, stringData and the last-applied copy become •••
pub fn mask_secret(v: &mut Value) {
    if v["kind"] != "Secret" { return; }
    for k in ["data", "stringData"] {
        if let Some(m) = v[k].as_object_mut() { for x in m.values_mut() { *x = json!("•••"); } }
    }
    if let Some(a) = v["metadata"]["annotations"].as_object_mut() {
        if let Some(x) = a.get_mut("kubectl.kubernetes.io/last-applied-configuration") { *x = json!("•••"); }
    }
}

/// Safe unquoted in YAML: [A-Za-z0-9._/-] only, and never something a parser could read as a
/// bool, null or number (so nothing that starts with a digit, a dot or a dash)
fn plain(s: &str) -> bool {
    let words = ["true", "false", "yes", "no", "on", "off", "y", "n", "null"];
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        && !s.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '-')
        && !words.contains(&s.to_ascii_lowercase().as_str())
}

/// JSON as block YAML, for reading. Strings that need it go JSON-quoted, which YAML reads the same.
pub fn to_yaml(v: &Value) -> String {
    fn scalar(v: &Value) -> String {
        match v {
            Value::String(s) if plain(s) => s.clone(),
            Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
            Value::Object(_) => "{}".into(), Value::Array(_) => "[]".into(),
            x => x.to_string(),
        }
    }
    fn walk(v: &Value, ind: usize, out: &mut String) {
        let pad = " ".repeat(ind);
        match v {
            Value::Object(m) => for (k, x) in m {
                let empty = x.as_object().is_some_and(|m| m.is_empty()) || x.as_array().is_some_and(|a| a.is_empty());
                if (x.is_object() || x.is_array()) && !empty { out.push_str(&format!("{pad}{k}:\n")); walk(x, if x.is_array() { ind } else { ind + 2 }, out); }
                else { out.push_str(&format!("{pad}{k}: {}\n", scalar(x))); }
            },
            Value::Array(a) => for x in a {
                if x.as_object().is_some_and(|m| !m.is_empty()) {
                    let mut inner = String::new(); walk(x, ind + 2, &mut inner);
                    out.push_str(&format!("{pad}- {}", &inner[ind + 2..]));
                } else if x.as_array().is_some_and(|a| !a.is_empty()) { out.push_str(&format!("{pad}-\n")); walk(x, ind + 2, out); }
                else { out.push_str(&format!("{pad}- {}\n", scalar(x))); }
            },
            x => out.push_str(&format!("{pad}{}\n", scalar(x))),
        }
    }
    let mut out = String::new(); walk(v, 0, &mut out); out
}

/// `kubectl logs` for the page (the last 500 lines, asked again on Refresh) or a terminal (follow).
/// No container named: every container, each line prefixed.
pub fn logs_args(ctx: &str, ns: &str, pod: &str, container: &str, previous: bool, follow: bool) -> Vec<String> {
    let mut a: Vec<String> = ["--context", ctx, "-n", ns, "logs", pod, "--tail=500"].map(String::from).to_vec();
    a.push(if follow { "-f".into() } else { "--request-timeout=12s".into() });
    if container.is_empty() { a.extend(["--all-containers".into(), "--prefix".into()]); } else { a.extend(["-c".into(), container.into()]); }
    if previous { a.push("--previous".into()); }
    a
}

/// The Kind an object of each KINDS entry carries, for event lookups
const SINGULAR: [&str; 12] = ["Pod", "Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob", "Service", "Ingress", "ConfigMap", "Secret", "Node", "Event"];

impl K8s {
    /// kubectl's path, kept a minute; while it's missing, looked for each time
    fn kubectl(&self) -> Option<String> {
        let mut b = self.bin.lock().unwrap();
        if b.1.is_none() || now_ms() - b.0 >= RECHECK_MS { *b = (now_ms(), find_bin("kubectl")); }
        b.1.clone()
    }

    async fn config(&self, kc: &str) -> Result<(Vec<Value>, String), Value> {
        let mtimes: Vec<_> = kubeconfigs().iter().map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect();
        {
            let c = self.cfg.lock().unwrap();
            if c.mtimes == mtimes && !c.contexts.is_empty() { return Ok((c.contexts.clone(), c.current.clone())); }
        }
        let o = run(kc, &["config", "view", "-o", "json"], T).await;
        if o.code != 0 { return Err(config_fail(&o)); }
        let (list, cur) = contexts(&serde_json::from_str(&o.stdout).unwrap_or(Value::Null), &aws_config());
        *self.cfg.lock().unwrap() = Cfg { mtimes, contexts: list.clone(), current: cur.clone() };
        self.ns.lock().unwrap().clear(); // a changed kubeconfig may mean other clusters
        Ok((list, cur))
    }

    async fn namespaces(&self, kc: &str, ctx: &str) -> Result<Vec<String>, String> {
        if let Some((at, n)) = self.ns.lock().unwrap().get(ctx) { if now_ms() - at < RECHECK_MS { return n.clone(); } }
        let o = run(kc, &["--context", ctx, "get", "namespaces", "-o", "json", "--request-timeout=5s"], T).await;
        let n = if o.code != 0 { Err(err(&o, ctx)) } else {
            let v: Value = serde_json::from_str(&o.stdout).unwrap_or(Value::Null);
            Ok(v["items"].as_array().map(|a| a.iter().filter_map(|n| n["metadata"]["name"].as_str().map(String::from)).collect()).unwrap_or_default())
        };
        self.ns.lock().unwrap().insert(ctx.to_string(), (now_ms(), n.clone()));
        n
    }

    /// What every page shares, published: kubectl present and the contexts. Never a kubectl get.
    pub async fn scan(&self, c: &Ctx) -> ApiResult<Value> {
        if c.demo { let d = crate::demo::get("k8s"); return Ok(json!({ "kubectl": true, "demo": true, "contexts": d["contexts"], "current": d["context"] })); }
        let Some(kc) = self.kubectl() else { return Ok(json!({ "kubectl": false })) };
        Ok(match self.config(&kc).await {
            Ok((list, cur)) if list.is_empty() => { let f = no_contexts(); json!({ "kubectl": true, "contexts": [], "none": true, "current": cur, "error": f["detail"], "fail": f }) }
            Ok((list, cur)) => json!({ "kubectl": true, "contexts": list, "current": cur }),
            Err(f) => json!({ "kubectl": true, "contexts": [], "error": f["detail"], "fail": f }),
        })
    }

    /// The context asked for if it exists, else the kubeconfig's current one, else the first
    async fn resolve(&self, kc: &str, want: &str) -> Result<(String, String), Value> {
        let (list, cur) = self.config(kc).await?;
        if list.is_empty() { return Err(no_contexts()); }
        let ctx = [want, cur.as_str()].into_iter().find(|n| list.iter().any(|x| x["name"] == *n)).unwrap_or_else(|| list[0]["name"].as_str().unwrap_or("")).to_string();
        let ns = list.iter().find(|x| x["name"] == ctx).and_then(|x| x["namespace"].as_str()).unwrap_or("default").to_string();
        Ok((ctx, ns))
    }

    /// One scan of one type in the page's own context and namespace: the rows go back in the response, nothing is kept.
    async fn fetch(&self, kc: &str, p: &Value) -> Value {
        let at = now_ms();
        let (kind, cluster, f) = KINDS.iter().find(|k| p["kind"] == k.0).copied().unwrap_or(KINDS[0]);
        if p["retry"] == true { self.cfg.lock().unwrap().mtimes.clear(); } // a Retry after a failure reads the kubeconfig again
        let (ctx, default_ns) = match self.resolve(kc, p["context"].as_str().unwrap_or("")).await {
            Ok(x) => x,
            Err(e) => return json!({ "kind": kind, "context": p["context"], "namespace": p["namespace"], "rows": [], "at": at, "fail": e }),
        };
        let ns = p["namespace"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(String::from).unwrap_or(default_ns);
        if p["refresh"] == true { self.ns.lock().unwrap().remove(&ctx); }
        // Each kubectl runs the exec auth plugin (aws, gcloud…) again: plugins can't be shared across processes.
        // So namespaces (cached per context for a minute) go first, then the one list the page shows.
        // ponytail: whole objects come back; -o jsonpath would cut the payload but loses the JSON we trim here.
        let nss = self.namespaces(kc, &ctx).await;
        let mut args = vec!["--context", &ctx, "get", kind, "-o", "json", "--request-timeout=5s"];
        if !cluster { args.extend(["-n", &ns]); }
        let o = run(kc, &args, T).await;
        let mut out = json!({ "kind": kind, "rows": [], "truncated": false, "context": ctx, "namespace": ns, "at": at });
        if o.code != 0 { out["fail"] = fail(&o, &ctx); } else {
            let (rows, t) = rows(kind, f, serde_json::from_str(&o.stdout).unwrap_or(Value::Null));
            out["rows"] = json!(rows);
            out["truncated"] = json!(t);
        }
        match nss { Ok(n) => out["namespaces"] = json!(n), Err(e) => { out["namespaces"] = Value::Null; out["nsError"] = json!(e); } }
        out
    }

    /// The context must be one the kubeconfig names: never an empty one or a stray flag
    fn known_ctx(&self, ctx: &str) -> ApiResult<()> {
        if ctx.is_empty() { return Err(ApiErr::bad("No Kubernetes context picked yet")); }
        let c = self.cfg.lock().unwrap();
        if ctx.starts_with('-') || !c.contexts.iter().any(|x| x["name"] == ctx) { return Err(ApiErr::bad(format!("'{ctx}' isn't a context in your kubeconfig"))); }
        Ok(())
    }

    /// logs {context, namespace, pod, container?}: `kubectl logs -f`, read-only, pinned to the page's context.
    /// No container known: every container, each line prefixed.
    pub fn terminal(&self, c: &Ctx, p: &Value) -> ApiResult<Option<super::TermSpec>> {
        if c.demo { return Ok(None); }
        if p["install"].is_string() { return clusters::Clusters::install(p).map(Some); }
        if p.str_of("kind") != "logs" { return Ok(None); }
        let (ctx, ns, pod, ct) = (p.str_of("context"), p.str_of("namespace"), p.str_of("pod"), p.str_of("container"));
        self.known_ctx(ctx)?;
        if ![ns, pod].iter().all(|x| crate::sources::containers::k8s_name(x)) || !(ct.is_empty() || crate::sources::containers::k8s_name(ct)) { return Err(ApiErr::bad("Unexpected pod name")); }
        let kc = self.kubectl().ok_or_else(|| ApiErr::bad("The kubectl command isn't installed"))?;
        let args = logs_args(ctx, ns, pod, ct, false, true);
        Ok(Some(super::TermSpec { file: kc, args, keep: true, ..Default::default() }))
    }

    /// object {context, namespace, kind, name, view: overview|describe|yaml|logs, container?, previous?}:
    /// one resource, read once on demand. Secrets come back masked.
    async fn object(&self, c: &Ctx, p: &Value) -> ApiResult<Value> {
        let (ctx, ns, name, view) = (p.str_of("context"), p.str_of("namespace"), p.str_of("name"), p.str_of("view"));
        let (kind, cluster, _) = KINDS.iter().find(|k| p["kind"] == k.0).copied().ok_or_else(|| ApiErr::bad("Unknown kind"))?;
        let names_ok = crate::sources::containers::k8s_name(name) && (cluster || crate::sources::containers::k8s_name(ns));
        let container = p.str_of("container");
        if !names_ok || !(container.is_empty() || crate::sources::containers::k8s_name(container)) { return Err(ApiErr::bad("Unexpected name")); }
        if view == "logs" && kind != "pods" { return Err(ApiErr::bad("Only pods have logs")); }
        if c.demo { return Ok(demo_object(kind, name, view)); }
        let kc = self.kubectl().ok_or_else(|| ApiErr::bad("The kubectl command isn't installed"))?;
        self.config(&kc).await.map_err(|f| ApiErr::bad(f["detail"].as_str().unwrap_or("Kubeconfig problem").to_string()))?;
        self.known_ctx(ctx)?; // no scan_lock: one object read is small and never waits on a list scan
        let mut base = vec!["--context".to_string(), ctx.into()];
        if !cluster { base.extend(["-n".into(), ns.into()]); }
        let go = |extra: &[&str]| { let mut a = base.clone(); a.extend(extra.iter().map(|x| x.to_string())); a };
        let args = match view {
            "describe" => go(&["describe", kind, name, "--request-timeout=12s"]),
            "logs" => logs_args(ctx, ns, name, container, p["previous"] == true, false),
            "overview" | "yaml" => go(&["get", kind, name, "-o", "json", "--request-timeout=5s"]),
            _ => return Err(ApiErr::bad("Unknown view")),
        };
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        // by kind too: a Deployment and its Service often share a name. Cluster-scoped objects log theirs in default.
        let sel = format!("involvedObject.name={name},involvedObject.kind={}", SINGULAR[KINDS.iter().position(|k| k.0 == kind).unwrap_or(0)]);
        let ev_args = ["--context", ctx, "-n", if cluster { "default" } else { ns }, "get", "events", "--field-selector", &sel, "-o", "json", "--request-timeout=5s"];
        // describe makes several API calls, each up to --request-timeout=12s: it gets SLOW, the rest T
        let main = run(&kc, &a, if matches!(view, "describe" | "logs") { SLOW } else { T });
        let (o, ev) = if view == "overview" { tokio::join!(main, run(&kc, &ev_args, T)) } else { (main.await, crate::util::Out { code: 1, stdout: String::new(), stderr: String::new() }) };
        if o.code != 0 { let f = fail(&o, ctx); return Ok(json!({ "error": f["title"], "fail": f })); }
        if view == "describe" || view == "logs" { return Ok(json!({ "text": cap_text(o.stdout) })); }
        let mut v: Value = serde_json::from_str(&o.stdout).unwrap_or(Value::Null);
        mask_secret(&mut v);
        if view == "yaml" { return Ok(json!({ "text": cap_text(to_yaml(&v)) })); }
        let (mut events, _) = if ev.code == 0 { rows("events", event, serde_json::from_str(&ev.stdout).unwrap_or(Value::Null)) } else { (vec![], false) };
        events.truncate(20);
        Ok(json!({ "object": v, "events": events }))
    }

    pub(super) fn quiet(name: &str) -> bool {
        matches!(name, "object" | "fetch" | "namespaces") || name.starts_with("cluster")
    }

    /// fetch {kind, context?, namespace?, refresh?}: one scan, its rows in the answer.
    /// namespaces {context}: that context's list, fresh. probe: the page opened Containers; republish kubectl and contexts.
    pub async fn action(&self, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        source_action! { name;
            "object" => self.object(c, p).await,
            "clusters" if c.demo => Ok(clusters::demo()),
            "clusterPlan" if c.demo => clusters::demo_plan(p),
            n if n.starts_with("cluster") => self.clusters.action(self, c, n, p).await,
            "probe" => { let mut b = self.bin.lock().unwrap(); if b.1.is_none() { b.0 = 0; } Ok(json!({})) }
            "fetch" if c.demo => {
                let d = crate::demo::get("k8s");
                let kind = KINDS.iter().find(|k| p["kind"] == k.0).map_or("pods", |k| k.0);
                let ctx = p["context"].as_str().filter(|x| !x.is_empty()).unwrap_or(d["context"].as_str().unwrap_or(""));
                let ns = p["namespace"].as_str().filter(|x| !x.is_empty()).unwrap_or(d["namespace"].as_str().unwrap_or(""));
                let mut out = json!({ "kind": kind, "rows": d["kinds"][kind], "truncated": false, "context": ctx, "namespace": ns, "namespaces": d["namespaces"], "at": now_ms() });
                // demo-only contexts that fail, so the error states can be seen: demo-error-flaky fails only on Refresh
                let stderr = match ctx {
                    "demo-error-unreachable" => "E1207 09:12:03.123456   4242 memcache.go:265] couldn't get current server API group list: Get \"https://ABC123.gr7.eu-west-1.eks.amazonaws.com/api?timeout=5s\": dial tcp 10.20.3.4:443: i/o timeout\nUnable to connect to the server: dial tcp 10.20.3.4:443: i/o timeout",
                    "demo-error-auth" => "Error when retrieving token from sso: Token has expired and refresh failed\nUnable to connect to the server: getting credentials: exec: executable aws failed with exit code 255",
                    "demo-error-flaky" if p["refresh"] == true => "Unable to connect to the server: dial tcp 10.20.3.4:443: connect: connection refused",
                    _ => "",
                };
                if !stderr.is_empty() {
                    let o = crate::util::Out { code: 1, stderr: stderr.into(), ..Default::default() };
                    out["rows"] = json!([]);
                    out["fail"] = fail(&o, ctx);
                }
                Ok(out)
            }
            "namespaces" if c.demo => Ok(json!({ "namespaces": crate::demo::get("k8s")["namespaces"] })),
            "fetch" | "namespaces" => {
                let Some(kc) = self.kubectl() else { return Ok(json!({ "error": "kubectl not found", "fail": fail(&crate::util::Out { code: -1, stderr: "kubectl not found".into(), ..Default::default() }, "") })) };
                let _one = self.scan_lock.lock().await;
                if name == "fetch" { return Ok(self.fetch(&kc, p).await); }
                let ctx = match self.resolve(&kc, p["context"].as_str().unwrap_or("")).await { Ok(x) => x.0, Err(f) => return Ok(json!({ "nsError": f["detail"] })) };
                self.ns.lock().unwrap().remove(&ctx);
                Ok(match self.namespaces(&kc, &ctx).await { Ok(n) => json!({ "namespaces": n }), Err(e) => json!({ "namespaces": null, "nsError": e }) })
            }
        }
    }
}

/// Demo mode: one made-up object per row, so the detail view has something to show
fn demo_object(kind: &str, name: &str, view: &str) -> Value {
    let k = KINDS.iter().position(|k| k.0 == kind).unwrap_or(0);
    let singular = SINGULAR[k];
    let app = name.split('-').next().unwrap_or(name);
    let mut obj = json!({ "apiVersion": "v1", "kind": singular, "metadata": { "name": name, "namespace": "default", "labels": { "app": app }, "annotations": { "demo.hunt/note": "made up for the demo" }, "creationTimestamp": "2026-12-01T09:00:00Z" } });
    if kind == "pods" {
        obj["spec"] = json!({ "nodeName": "orbstack", "containers": [{ "name": app, "image": format!("ghcr.io/acme/{app}:1.4.2"), "ports": [{ "containerPort": 8080, "protocol": "TCP" }] }, { "name": "envoy", "image": "envoyproxy/envoy:v1.31" }] });
        obj["status"] = json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "True" }, { "type": "PodScheduled", "status": "True" }] });
        obj["metadata"]["ownerReferences"] = json!([{ "kind": "ReplicaSet", "name": format!("{app}-7c9d5") }]);
    }
    if kind == "secrets" { obj["data"] = json!({ "password": "aHVudGVyMg==" }); }
    mask_secret(&mut obj);
    match view {
        "describe" => json!({ "text": format!("Name:         {name}\nNamespace:    default\nLabels:       app={app}\nStatus:       Running\nNode:         orbstack/192.168.139.2\nContainers:\n  {app}:\n    Image:   ghcr.io/acme/{app}:1.4.2\n    Port:    8080/TCP\n    State:   Running\n    Ready:   True\n  envoy:\n    Image:   envoyproxy/envoy:v1.31\nEvents:\n  Type    Reason   Age   From     Message\n  Normal  Pulled   6d    kubelet  Container image already present\n  Normal  Started  6d    kubelet  Started container {app}\n") }),
        "logs" => json!({ "text": (0..40).map(|i| format!("2026-12-07T09:{:02}:{:02}Z {} GET /api/orders/{} 200 {}ms", i / 6, (i * 10) % 60, if i % 9 == 4 { "WARN" } else { "INFO" }, 1000 + i * 7, 3 + i % 11)).collect::<Vec<_>>().join("\n") }),
        "yaml" => json!({ "text": to_yaml(&obj) }),
        _ => json!({ "object": obj, "events": [{ "name": format!("{name}.1"), "type": "Normal", "reason": "Started", "message": format!("Started container {app}"), "age": "2026-12-01T09:00:05Z" }] }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked_in_yaml() {
        let mut v = json!({ "kind": "Secret", "metadata": { "name": "db", "annotations": { "kubectl.kubernetes.io/last-applied-configuration": "{\"data\":{\"password\":\"aHVudGVyMg==\"}}" } }, "data": { "password": "aHVudGVyMg==", "user": "YWRtaW4=" }, "stringData": { "token": "plain" } });
        mask_secret(&mut v);
        let y = to_yaml(&v);
        for s in ["aHVudGVyMg==", "YWRtaW4=", "plain"] { assert!(!y.contains(s), "{s} leaked:\n{y}"); }
        assert!(y.contains("password: \"•••\"") && y.contains("token: \"•••\"") && y.contains("name: db"));
        let mut cm = json!({ "kind": "ConfigMap", "data": { "a": "b" } });
        mask_secret(&mut cm);
        assert_eq!(cm["data"]["a"], "b", "only Secrets are masked");
    }

    #[test]
    fn yaml_quotes_anything_a_parser_could_misread() {
        for s in ["True", "0x1F", "1_000", "- x", "NULL", "on", ".5", "a: b", ""] { assert!(to_yaml(&json!({ "k": s })).starts_with("k: \""), "{s:?} left bare"); }
        assert_eq!(to_yaml(&json!({ "k": "nginx/app-1.2_x" })), "k: nginx/app-1.2_x\n");
    }

    #[test]
    fn yaml_reads_like_kubectl() {
        let y = to_yaml(&json!({ "a": { "b": [ { "c": 1, "d": "x" }, "y" ], "e": {} }, "f": "1", "g": "line\nnext" }));
        assert_eq!(y, "a:\n  b:\n  - c: 1\n    d: x\n  - \"y\"\n  e: {}\nf: \"1\"\ng: \"line\\nnext\"\n");
    }

    #[test]
    fn logs_args_carry_container_previous_and_tail() {
        let a = logs_args("prod", "web", "api-1", "", false, false);
        assert_eq!(a, ["--context", "prod", "-n", "web", "logs", "api-1", "--tail=500", "--request-timeout=12s", "--all-containers", "--prefix"]);
        let a = logs_args("prod", "web", "api-1", "envoy", true, false);
        assert!(a.ends_with(&["-c".to_string(), "envoy".into(), "--previous".into()]));
        assert!(!a.iter().any(|x| x == "-f"), "the page never streams");
        let t = logs_args("prod", "web", "api-1", "envoy", false, true);
        assert!(t.contains(&"-f".to_string()) && t.contains(&"--tail=500".to_string()) && !t.iter().any(|x| x.starts_with("--request-timeout")));
    }

    #[test]
    fn pods_and_deployments_are_trimmed() {
        let v: Value = serde_json::from_str(r#"{"kind":"List","items":[
          {"kind":"Pod","metadata":{"name":"web-1","creationTimestamp":"2026-01-01T00:00:00Z","ownerReferences":[{"kind":"ReplicaSet","name":"web-5d"}]},
           "spec":{"nodeName":"n1","containers":[{},{}]},
           "status":{"phase":"Running","containerStatuses":[{"ready":true,"restartCount":2,"state":{"running":{}}},{"ready":false,"restartCount":1,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}},
          {"kind":"Pod","metadata":{"name":"job-1","deletionTimestamp":"x"},"spec":{"containers":[{}]},"status":{"phase":"Running"}},
          {"kind":"Deployment","metadata":{"name":"web","creationTimestamp":"2026-01-01T00:00:00Z"},"spec":{"replicas":3},"status":{"readyReplicas":2,"updatedReplicas":3,"availableReplicas":2}}]}"#).unwrap();
        let items = v["items"].as_array().unwrap();
        let t = json!({ "pods": items.iter().filter(|i| i["kind"] == "Pod").map(pod).collect::<Vec<_>>(), "deployments": [deployment(&items[2])] });
        assert_eq!(t["pods"][0], json!({ "name": "web-1", "phase": "CrashLoopBackOff", "ready": "1/2", "restarts": 3, "node": "n1", "age": "2026-01-01T00:00:00Z", "owner": "ReplicaSet/web-5d", "hash": null }));
        assert_eq!((t["pods"][1]["phase"].clone(), t["pods"][1]["ready"].clone(), t["pods"][1]["owner"].clone()), (json!("Terminating"), json!("0/1"), Value::Null));
        assert_eq!(t["deployments"][0], json!({ "name": "web", "ready": 2, "desired": 3, "updated": 3, "available": 2, "age": "2026-01-01T00:00:00Z" }));
        let p = |s: &str| pod(&serde_json::from_str(s).unwrap())["phase"].clone();
        assert_eq!(p(r#"{"status":{"phase":"Pending","initContainerStatuses":[{"restartCount":4,"state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}}"#), "Init:CrashLoopBackOff");
        assert_eq!(p(r#"{"status":{"phase":"Pending","initContainerStatuses":[{"state":{"terminated":{"exitCode":0}}},{"state":{"running":{}}}]}}"#), "Init:1/2");
        assert_eq!(p(r#"{"status":{"phase":"Running","containerStatuses":[{"state":{"terminated":{"reason":"OOMKilled","exitCode":137}}}]}}"#), "OOMKilled");
        assert_eq!(p(r#"{"spec":{"initContainers":[{"name":"proxy","restartPolicy":"Always"}]},"status":{"phase":"Running","initContainerStatuses":[{"name":"proxy","state":{"running":{}}}],"containerStatuses":[{"state":{"running":{}}}]}}"#), "Running");
    }

    #[test]
    fn pods_read_as_kubectl_prints_them() {
        let row = |spec: Value, status: Value| { let p = pod(&json!({ "spec": spec, "status": status })); (p["ready"].clone(), p["phase"].clone(), p["restarts"].clone()) };
        let run = |n: u64| json!({ "name": "app", "ready": true, "started": true, "restartCount": n, "state": { "running": {} } });
        let done = |n: u64| json!({ "name": "migrate", "restartCount": n, "state": { "terminated": { "exitCode": 0, "reason": "Completed" } } });
        let mesh = json!({ "name": "mesh", "ready": true, "started": true, "restartCount": 2, "state": { "running": {} } });
        let spec = json!({ "containers": [{}], "initContainers": [{ "name": "migrate" }, { "name": "mesh", "restartPolicy": "Always" }] });
        assert_eq!(row(spec.clone(), json!({ "phase": "Running", "initContainerStatuses": [done(4), mesh], "containerStatuses": [run(1)] })), (json!("2/2"), json!("Running"), json!(3)));
        // still on its first init container: only that one's restarts are on show
        let failing = json!({ "name": "migrate", "restartCount": 4, "state": { "waiting": { "reason": "CrashLoopBackOff" } } });
        let waiting = |name: &str| json!({ "name": name, "ready": false, "restartCount": 0, "state": { "waiting": { "reason": "PodInitializing" } } });
        assert_eq!(row(spec.clone(), json!({ "phase": "Pending", "initContainerStatuses": [failing, waiting("mesh")], "containerStatuses": [waiting("app")] })), (json!("0/2"), json!("Init:CrashLoopBackOff"), json!(4)));
        let starting = json!({ "name": "mesh", "ready": false, "started": false, "restartCount": 0, "state": { "running": {} } });
        assert_eq!(row(spec, json!({ "phase": "Pending", "initContainerStatuses": [done(0), starting], "containerStatuses": [waiting("app")] })), (json!("0/2"), json!("Init:1/2"), json!(0)));
        let two = json!({ "containers": [{}, {}] });
        let mix = json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "False" }], "containerStatuses": [done(0), run(0)] });
        assert_eq!(row(two, mix), (json!("1/2"), json!("NotReady"), json!(0)));
        assert_eq!(row(json!({ "containers": [{}] }), json!({ "phase": "Failed", "reason": "Evicted" })), (json!("0/1"), json!("Evicted"), json!(0)));
        // a sidecar that fails once the pod is up
        let up = json!([{ "type": "Initialized", "status": "True" }]);
        let spec = json!({ "containers": [{}], "initContainers": [{ "name": "mesh", "restartPolicy": "Always" }] });
        let with = |state: Value, app: Value| json!({ "phase": "Running", "conditions": up, "containerStatuses": [app],
            "initContainerStatuses": [{ "name": "mesh", "ready": false, "started": false, "restartCount": 5, "state": state }] });
        let backoff = json!({ "waiting": { "reason": "CrashLoopBackOff" } });
        assert_eq!(row(spec.clone(), with(backoff.clone(), run(1))), (json!("1/2"), json!("Init:CrashLoopBackOff"), json!(6)));
        assert_eq!(row(spec.clone(), with(json!({ "terminated": { "exitCode": 1, "reason": "Error" } }), run(0))).1, "Init:Error");
        assert_eq!(row(spec.clone(), with(json!({ "terminated": { "exitCode": 137, "signal": 9 } }), run(0))).1, "Init:Signal:9");
        assert_eq!(row(spec, with(backoff, json!({ "restartCount": 1, "state": { "terminated": { "exitCode": 1, "reason": "Error" } } }))).1, "Error", "the app's own reason comes first");
        let ended = |t: Value| row(json!({ "containers": [{}] }), json!({ "phase": "Failed", "containerStatuses": [{ "state": { "terminated": t } }] })).1;
        assert_eq!((ended(json!({ "exitCode": 3 })), ended(json!({ "exitCode": 137, "signal": 9 }))), (json!("ExitCode:3"), json!("Signal:9")));
        assert_eq!(row(json!({}), json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False", "reason": "SchedulingGated" }] })).1, "SchedulingGated");
        let deleted = |status: Value| pod(&json!({ "metadata": { "deletionTimestamp": "x" }, "status": status }))["phase"].clone();
        assert_eq!(deleted(json!({ "phase": "Succeeded", "containerStatuses": [done(0)] })), "Completed");
        assert_eq!(deleted(json!({ "phase": "Running", "containerStatuses": [run(0)] })), "Terminating");
        assert_eq!(deleted(json!({ "phase": "Running", "reason": "NodeLost" })), "Unknown");
    }

    #[test]
    fn failures_come_back_structured_per_kind() {
        let f = |code, stderr: &str| fail(&crate::util::Out { code, stderr: stderr.into(), ..Default::default() }, "prod");
        let k = |code, stderr: &str| f(code, stderr)["kind"].as_str().unwrap().to_string();
        // EKS private endpoint off the VPN: klog noise first, then the dial timeout
        let eks = f(1, "E1207 09:12:03.123456   4242 memcache.go:265] couldn't get current server API group list: Get \"https://ABC.gr7.eu-west-1.eks.amazonaws.com/api?timeout=5s\": dial tcp 10.20.3.4:443: i/o timeout\nUnable to connect to the server: dial tcp 10.20.3.4:443: i/o timeout");
        assert_eq!((eks["kind"].as_str(), eks["title"].as_str()), (Some("network"), Some("Can't reach prod")));
        assert_eq!(eks["detail"], "Unable to connect to the server: dial tcp 10.20.3.4:443: i/o timeout", "klog stripped");
        assert!(eks["hint"].as_str().unwrap().contains("VPN"));
        assert!(eks["raw"].as_str().unwrap().contains("memcache.go"), "raw keeps everything");
        assert_eq!(k(1, "Unable to connect to the server: dial tcp: lookup api.example.com: no such host"), "network");
        assert_eq!(k(1, "dial tcp 10.0.0.1:443: connect: connection refused"), "network");
        assert_eq!(k(1, "The connection to the server 127.0.0.1:60905 was refused - did you specify the right host or port?"), "network");
        assert_eq!(f(1, "Unable to connect to the server: tls: failed to verify certificate: x509: certificate signed by unknown authority")["title"], "Can't trust prod");
        let t = f(-1, "");
        assert_eq!((t["kind"].as_str(), t["detail"].as_str()), (Some("timeout"), Some("kubectl timed out")));
        assert_eq!(k(1, "Unable to connect to the server: net/http: request canceled (Client.Timeout exceeded while awaiting headers)"), "timeout");
        assert_eq!(k(-1, "context deadline exceeded"), "timeout");
        // a wrapped exec plugin: the plugin's own line comes first
        let a = f(1, "Error when retrieving token from sso: Token has expired and refresh failed\nUnable to connect to the server: getting credentials: exec: executable aws failed with exit code 255");
        assert_eq!((a["kind"].as_str(), a["title"].as_str()), (Some("auth"), Some("Couldn't sign in to prod")));
        assert_eq!(a["detail"], "Error when retrieving token from sso: Token has expired and refresh failed", "the plugin's own words");
        assert_eq!(k(1, "Unable to connect to the server: getting credentials: exec: executable kubelogin not found"), "auth");
        assert_eq!(k(1, "error: You must be logged in to the server (Unauthorized)"), "auth");
        assert_eq!(k(1, "Error from server (Forbidden): pods is forbidden: User \"dev@acme.com\" cannot list resource \"pods\" in API group \"\" in the namespace \"kube-system\""), "forbidden");
        assert_eq!(k(1, "Error from server (NotFound): pods \"web-1\" not found"), "notfound");
        assert_eq!(k(1, "error: the server doesn't have a resource type \"ingresses\""), "notfound");
        assert_eq!(k(1, "error: context \"gone\" does not exist"), "config");
        assert_eq!(k(1, "error: error loading config file \"/Users/x/.kube/config\": yaml: line 3: did not find expected key"), "config");
        assert_eq!(k(-1, "No such file or directory (os error 2)"), "kubectl_missing");
        let o = f(1, "");
        assert_eq!((o["kind"].as_str(), o["detail"].as_str()), (Some("other"), Some("kubectl exited with 1")));
    }

    #[test]
    fn server_reasons_win_over_keywords() {
        let f = |stderr: &str| fail(&crate::util::Out { code: 1, stderr: stderr.into(), ..Default::default() }, "");
        let k = |stderr: &str| f(stderr)["kind"].as_str().unwrap().to_string();
        assert_eq!(k("Error from server (NotFound): pods \"kube-proxy-abc\" not found"), "notfound", "proxy in the name is no network error");
        assert_eq!(k("Error from server (NotFound): secrets \"default-token-x\" not found"), "notfound", "token in the name is no auth error");
        assert_eq!(k("Error from server (Unauthorized): the server has asked for the client to provide credentials"), "auth");
        assert_eq!(k("Error from server (Timeout): the server was unable to return a response in the time allotted"), "timeout");
        assert_eq!(k("Error from server (Forbidden): pods \"x\" is forbidden"), "forbidden");
        let p = f("Error from server (BadRequest): previous terminated container \"app\" in pod \"web-1\" not found");
        assert_eq!(format!("{}: {}", p["title"].as_str().unwrap(), p["hint"].as_str().unwrap()), "No previous container: It hasn't restarted, so there are no earlier logs.");
        assert_eq!(f("Error from server (BadRequest): container sidecar is not valid for pod web-1")["title"], "Container not found");
        let kp = f("Error from server (BadRequest): previous terminated container \"kube-proxy\" in pod \"kube-proxy-abc\" not found");
        assert_eq!((kp["kind"].as_str(), kp["title"].as_str()), (Some("notfound"), Some("No previous container")), "proxy in the text is no network error");
        let tc = f("Error from server (BadRequest): container \"auth-token\" in pod \"web-1\" not found");
        assert_eq!((tc["kind"].as_str(), tc["title"].as_str()), (Some("notfound"), Some("Container not found")), "token in the text is no auth error");
        assert_eq!(k("Error from server (BadRequest): Unable to connect proxy token"), "other", "a server reason skips the keyword checks");
        assert_eq!(fail(&crate::util::Out { code: -1, stderr: "kubectl not found".into(), ..Default::default() }, "")["kind"], "kubectl_missing");
        assert_eq!(f("Warning: only a warning")["detail"], "Warning: only a warning", "all filtered: the last raw line");
        let c = config_fail(&crate::util::Out { code: 1, stderr: "error: error loading config file \"/x\": yaml: line 3\nmore context".into(), ..Default::default() });
        assert_eq!((c["kind"].as_str(), c["title"].as_str(), c["raw"].as_str()), (Some("config"), Some("Kubeconfig problem"), Some("error: error loading config file \"/x\": yaml: line 3\nmore context")));
        assert_eq!(c["detail"], "more context");
    }

    #[test]
    fn login_command_from_the_kubeconfig_exec() {
        let v = json!({ "contexts": [{ "name": "eks", "context": { "user": "u1" } }, { "name": "eks2", "context": { "user": "u2" } }, { "name": "gke", "context": { "user": "u3" } }, { "name": "plain", "context": { "user": "u4" } }, { "name": "keys", "context": { "user": "u5" } }, { "name": "dflt", "context": { "user": "u6" } }],
            "users": [{ "name": "u1", "user": { "exec": { "command": "aws.exe", "args": ["eks", "get-token"], "env": [{ "name": "AWS_PROFILE", "value": "Prod Admin" }] } } },
                { "name": "u2", "user": { "exec": { "command": "/opt/homebrew/bin/aws", "args": ["eks", "get-token", "--profile=stg"], "env": [{ "name": "AWS_PROFILE", "value": "ignored" }] } } },
                { "name": "u3", "user": { "exec": { "command": "gke-gcloud-auth-plugin" } } }, { "name": "u4", "user": { "token": "x" } },
                { "name": "u5", "user": { "exec": { "command": "aws", "args": ["--profile", "keys"] } } },
                { "name": "u6", "user": { "exec": { "command": "aws", "args": ["--profile", "default"] } } }] });
        let aws = "[profile Prod Admin]\nsso_session = acme\nregion = eu-west-1\n[profile stg]\nsso_start_url = https://x\n[profile keys]\nregion = us-east-1\n[profile ignored]\nsso_session = y\n[default]\nsso_session = d\n";
        let (l, _) = contexts(&v, aws);
        let logins: Vec<_> = l.iter().map(|c| c["login"].as_str()).collect();
        assert_eq!(logins, [Some("aws sso login --profile 'Prod Admin'"), Some("aws sso login --profile 'stg'"), Some("gcloud auth login"), None, None, Some("aws sso login --profile 'default'")], "flag beats env; no sso_ means no suggestion");
    }

    #[test]
    fn kubectl_errors_read_plainly() {
        let e = |code, stderr: &str| err(&crate::util::Out { code, stderr: stderr.into(), ..Default::default() }, "");
        assert_eq!(e(-1, ""), "The cluster didn't answer in time: kubectl timed out");
        assert_eq!(e(0, "timed out"), "The cluster didn't answer in time: kubectl timed out");
        assert_eq!(e(1, "Warning: v1 ComponentStatus is deprecated\nUnable to connect to the server: dial tcp 10.0.0.1:443: i/o timeout\nWarning: x"), "Can't reach the cluster: Unable to connect to the server: dial tcp 10.0.0.1:443: i/o timeout");
        assert_eq!(e(1, "Unable to connect to the server: getting credentials: exec: plugin: error: context \"x\" does not exist"), "Couldn't sign in to the cluster: Unable to connect to the server: getting credentials: exec: plugin: error: context \"x\" does not exist", "exec wins over config");
        assert_eq!(e(1, "Error from server (Forbidden): secrets \"token-x\" is forbidden: User cannot get"), "No access: Error from server (Forbidden): secrets \"token-x\" is forbidden: User cannot get", "forbidden before the token word");
        assert_eq!(fail(&crate::util::Out { code: 1, stderr: "Error from server (NotFound): namespaces \"x\" does not exist".into(), ..Default::default() }, "")["kind"], "notfound");
    }

    #[test]
    fn each_kind_is_trimmed_to_its_columns() {
        let t = |k: &str, v: Value| (KINDS.iter().find(|x| x.0 == k).unwrap().2)(&v);
        let age = "2026-01-01T00:00:00Z";
        let m = |name: &str| json!({ "name": name, "creationTimestamp": age });
        assert_eq!(t("statefulsets", json!({ "metadata": m("db"), "spec": { "replicas": 3 }, "status": { "readyReplicas": 3, "updatedReplicas": 3, "availableReplicas": 3 } })),
            json!({ "name": "db", "ready": 3, "desired": 3, "updated": 3, "available": 3, "age": age }));
        assert_eq!(t("daemonsets", json!({ "metadata": m("log"), "status": { "desiredNumberScheduled": 2, "currentNumberScheduled": 2, "numberReady": 1 } })),
            json!({ "name": "log", "desired": 2, "current": 2, "ready": 1, "age": age }));
        assert_eq!(t("jobs", json!({ "metadata": m("mig"), "spec": { "completions": 1 }, "status": { "succeeded": 1, "startTime": "a", "completionTime": "b" } })),
            json!({ "name": "mig", "completions": "1/1", "failed": false, "start": "a", "end": "b", "age": age }));
        let f = t("jobs", json!({ "metadata": m("bad"), "status": { "failed": 6, "startTime": "a", "conditions": [{ "type": "Failed", "status": "True", "lastTransitionTime": "z" }] } }));
        assert_eq!((f["failed"].clone(), f["end"].clone(), f["completions"].clone()), (json!(true), json!("z"), json!("0/1")), "a failed job has a fixed end");
        assert_eq!(t("cronjobs", json!({ "metadata": m("nightly"), "spec": { "schedule": "0 3 * * *", "suspend": true }, "status": { "lastScheduleTime": "c" } })),
            json!({ "name": "nightly", "schedule": "0 3 * * *", "suspend": true, "lastSchedule": "c", "age": age }));
        assert_eq!(t("services", json!({ "metadata": m("web"), "spec": { "type": "LoadBalancer", "clusterIP": "10.0.0.1", "selector": { "app": "web" }, "ports": [{ "port": 80, "protocol": "TCP", "nodePort": 30080 }, { "port": 53, "protocol": "UDP" }] },
            "status": { "loadBalancer": { "ingress": [{ "hostname": "lb.example.com" }] } } })),
            json!({ "name": "web", "type": "LoadBalancer", "clusterIP": "10.0.0.1", "externalIP": "lb.example.com", "ports": "80:30080/TCP,53/UDP", "selector": "app=web", "age": age }));
        assert_eq!(t("services", json!({ "metadata": m("ext"), "spec": { "type": "ExternalName", "externalName": "db.example.com" } }))["externalIP"], "db.example.com");
        assert_eq!(last_seen(&json!({ "series": { "lastObservedTime": "s" }, "lastTimestamp": "l", "eventTime": "e" })), "s", "a repeating event is as new as its series");
        assert_eq!(t("ingresses", json!({ "metadata": m("web"), "spec": { "ingressClassName": "nginx", "rules": [{ "host": "a.io" }, { "host": "b.io" }] }, "status": { "loadBalancer": { "ingress": [{ "ip": "1.2.3.4" }] } } })),
            json!({ "name": "web", "class": "nginx", "hosts": "a.io,b.io", "address": "1.2.3.4", "age": age }));
        assert_eq!(t("configmaps", json!({ "metadata": m("cfg"), "data": { "a": "1", "b": "2" }, "binaryData": { "c": "AA==" } })), json!({ "name": "cfg", "keys": 3, "age": age }));
        assert_eq!(t("nodes", json!({ "metadata": { "name": "n1", "creationTimestamp": age, "labels": { "node-role.kubernetes.io/control-plane": "" } }, "spec": { "unschedulable": true },
            "status": { "conditions": [{ "type": "Ready", "status": "True" }], "nodeInfo": { "kubeletVersion": "v1.31.0" } } })),
            json!({ "name": "n1", "status": "Ready,SchedulingDisabled", "roles": "control-plane", "version": "v1.31.0", "age": age }));
        let ev = |n: &str, ts: &str| json!({ "metadata": m(n), "type": "Warning", "reason": "BackOff", "involvedObject": { "kind": "Pod", "name": "web-1" }, "message": "restarting", "lastTimestamp": ts });
        let (r, _) = rows("events", event, json!({ "items": [ev("old", "2026-01-01T00:00:00Z"), ev("new", "2026-01-02T00:00:00Z")] }));
        assert_eq!(r[0], json!({ "name": "new", "type": "Warning", "reason": "BackOff", "object": "Pod/web-1", "message": "restarting", "age": "2026-01-02T00:00:00Z" }), "events come newest first");
        assert_eq!(KINDS.iter().filter(|k| k.1).map(|k| k.0).collect::<Vec<_>>(), ["nodes"], "only nodes skip -n");
    }

    #[test]
    fn secrets_never_carry_their_values() {
        let v = json!({ "items": [{ "metadata": { "name": "db", "creationTimestamp": "t", "annotations": { "kubectl.kubernetes.io/last-applied-configuration": "{\"data\":{\"password\":\"aHVudGVyMg==\"}}" } },
            "type": "Opaque", "data": { "password": "aHVudGVyMg==", "user": "YWRtaW4=" }, "stringData": { "note": "plain-value" } }] });
        let (r, _) = rows("secrets", secret, v);
        assert_eq!(r[0], json!({ "name": "db", "type": "Opaque", "keys": 3, "age": "t" }));
        let out = serde_json::to_string(&r).unwrap();
        for leak in ["aHVudGVyMg==", "YWRtaW4=", "plain-value", "password", "\"data\"", "stringData", "annotations"] { assert!(!out.contains(leak), "{leak} leaked: {out}"); }
    }

    #[test]
    fn lists_are_capped_at_500() {
        let items: Vec<Value> = (0..CAP + 1).map(|i| json!({ "kind": "Pod", "metadata": { "name": format!("p{i}") } })).collect();
        let (rows, t) = trim(&json!({ "items": items }), pod);
        assert_eq!((rows.len(), t), (CAP, true));
        assert!(!trim(&json!({ "items": [] }), pod).1);
    }

    #[test]
    fn contexts_come_with_their_namespace() {
        let v = json!({ "current-context": "b", "contexts": [{ "name": "a", "context": { "cluster": "a" } }, { "name": "b", "context": { "namespace": "web" } }] });
        let (list, cur) = contexts(&v, "");
        assert_eq!(cur, "b");
        assert_eq!(json!(list), json!([{ "name": "a", "namespace": "default" }, { "name": "b", "namespace": "web" }]));
    }
}
