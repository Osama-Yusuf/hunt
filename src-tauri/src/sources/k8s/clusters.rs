//! Kubernetes clusters on this Mac: made, started, stopped and deleted with kind, k3d, minikube or
//! OrbStack. Checked against kind 0.33, k3d 5.9, minikube 1.39 and `orbctl` 2.
//!
//! What exists is read from Docker's own labels, so nothing here can name a remote cluster, and it is
//! read only when a page asks. Tools run with a KUBECONFIG of their own in a folder that is thrown
//! away: the user's kubeconfig is changed only by kubeconfig.rs, once the new cluster answers.
use super::kubeconfig::{self as kubecfg, Entry};
use super::{kubeconfigs, K8s};
use crate::sources::containers::encode;
use crate::state::Ctx;
use crate::util::{find_bin, home, now_ms, run_env, search_path, secs, shq, ApiErr, ApiResult, Get, Out};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;

/// The tools Hunt drives, each also its Homebrew formula
const TOOLS: [&str; 3] = ["kind", "k3d", "minikube"];
/// Versions offered for each tool, newest first; any other can be typed.
/// ponytail: bumped by hand with the tools. kind's carry the digests its 0.33 release was built for.
const KIND: [(&str, &str); 4] = [
    ("1.37.0", "a1ed56cfb0e7b93589bdf97c8cd566405a265939e3620fc4f5de89adff580ae5"),
    ("1.36.4", "099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed"),
    ("1.35.8", "07b2536e30b803ed61d1677a79df6115f798ce64c80f9e22f6ed45afd09323c0"),
    ("1.34.11", "44e222ee2132dab25ff87301682f89eb82c7880ea3a1bf543bfe9708fd08d67d"),
];
const K3S: [&str; 4] = ["1.37.4", "1.36.8", "1.35.12", "1.34.13"];
const FILE: &str = "cluster.yaml";
/// The tool's own kubeconfig, in the run's throwaway folder
const OWN: &str = "new.kubeconfig";
const LIMIT: std::time::Duration = secs_const(20 * 60);
const LOG: usize = 400;
const fn secs_const(n: u64) -> std::time::Duration { std::time::Duration::from_secs(n) }

fn bad(m: impl Into<String>) -> ApiErr { ApiErr::bad(m) }

/// The context each tool names after a cluster
fn context(tool: &str, name: &str) -> String {
    match tool { "kind" => format!("kind-{name}"), "k3d" => format!("k3d-{name}"), "orbstack" => "orbstack".into(), _ => name.into() }
}

// ── what the page asks for ───────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
struct Form { tool: &'static str, name: String, version: Option<String>, servers: u64, workers: u64, ports: Vec<(u16, u16)>, ingress: bool, metrics: bool, config: Option<String>, default: bool }

fn dns(s: &str) -> bool { s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !s.starts_with('-') && !s.ends_with('-') && !s.is_empty() }

fn form(p: &Value) -> ApiResult<Form> {
    if p["tool"] == "orbstack" { return Ok(Form { tool: "orbstack", name: "orbstack".into(), version: None, servers: 1, workers: 0, ports: vec![], ingress: false, metrics: false, config: None, default: p.bool_of("default") }); }
    let tool = *TOOLS.iter().find(|t| p["tool"] == **t).ok_or_else(|| bad("Pick a tool to make the cluster with"))?;
    let name = p.str_of("name").trim().to_string();
    if !dns(&name) || name.len() > 32 { return Err(bad("Use a name of up to 32 lowercase letters, digits and dashes")); }
    let version = Some(p.str_of("version").trim().trim_start_matches('v')).filter(|v| !v.is_empty()).map(String::from);
    if let Some(v) = &version {
        let n: Vec<_> = v.split('.').collect();
        if n.len() != 3 || !n.iter().all(|x| (1..=3).contains(&x.len()) && x.bytes().all(|b| b.is_ascii_digit())) { return Err(bad("Write the Kubernetes version like 1.36.4")); }
    }
    let count = |k: &str, or: u64| p.get(k).map_or(Some(or), Value::as_u64);
    let servers = count("servers", 1).filter(|n| [1, 3].contains(n)).ok_or_else(|| bad("Use 1 or 3 control planes"))?;
    let workers = count("workers", 0).filter(|n| *n <= 9).ok_or_else(|| bad("Use up to 9 workers"))?;
    let mut ports = vec![];
    for x in p["ports"].as_array().into_iter().flatten() {
        let n = |k: &str| x[k].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0).ok_or_else(|| bad("Ports are numbers from 1 to 65535"));
        let pair = (n("host")?, n("node")?);
        if ports.iter().any(|(h, _)| *h == pair.0) { return Err(bad(format!("Port {} is mapped twice", pair.0))); }
        ports.push(pair);
    }
    if ports.len() > 20 { return Err(bad("Map up to 20 ports, or use your own config")); }
    let config = p["config"].as_str().filter(|c| !c.trim().is_empty() && tool != "minikube").map(String::from);
    if config.as_ref().is_some_and(|c| c.len() > 64 << 10) { return Err(bad("The config is over 64 KB")); }
    Ok(Form { tool, name, version, servers, workers, ports, ingress: p.bool_of("ingress") && tool == "k3d", metrics: p.bool_of("metrics") && tool == "minikube", config, default: p.bool_of("default") })
}

/// The config file (kind and k3d) and the arguments: what the page shows is what runs
fn plan(f: &Form) -> (Option<String>, Vec<String>) {
    let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let n = &f.name;
    match f.tool {
        "kind" => {
            let image = f.version.as_ref().map(|v| match KIND.iter().find(|k| k.0 == v) { Some((v, d)) => format!("  image: kindest/node:v{v}@sha256:{d}\n"), None => format!("  image: kindest/node:v{v}\n") }).unwrap_or_default();
            let mut y = String::from("kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnodes:\n");
            for i in 0..f.servers + f.workers {
                y += &format!("- role: {}\n{image}", if i < f.servers { "control-plane" } else { "worker" });
                if i == 0 && !f.ports.is_empty() {
                    y += "  extraPortMappings:\n";
                    for (h, c) in &f.ports { y += &format!("  - hostPort: {h}\n    containerPort: {c}\n    listenAddress: 127.0.0.1\n"); }
                }
            }
            (Some(f.config.clone().unwrap_or(y)), args(&format!("create cluster --name {n} --config {FILE} --kubeconfig {OWN} --wait 5m")))
        }
        "k3d" => {
            let mut y = format!("apiVersion: k3d.io/v1alpha5\nkind: Simple\nservers: {}\nagents: {}\n", f.servers, f.workers);
            if let Some(v) = &f.version { y += &format!("image: rancher/k3s:v{v}-k3s1\n"); }
            y += "kubeAPI:\n  hostIP: 127.0.0.1\n";
            if !f.ports.is_empty() {
                y += "ports:\n";
                for (h, c) in &f.ports { y += &format!("- port: 127.0.0.1:{h}:{c}\n  nodeFilters: [loadbalancer]\n"); }
            }
            if !f.ingress { y += "options:\n  k3s:\n    extraArgs:\n    - arg: --disable=traefik\n      nodeFilters: [\"server:*\"]\n"; }
            (Some(f.config.clone().unwrap_or(y)), args(&format!("cluster create {n} --config {FILE} --kubeconfig-update-default=false --kubeconfig-switch-context=false --wait --timeout 300s")))
        }
        "minikube" => {
            let mut a = args(&format!("start -p {n} --driver=docker --keep-context --interactive=false"));
            if f.servers > 1 { a.push("--ha".into()); }
            if f.servers + f.workers > 1 { a.push(format!("--nodes={}", f.servers + f.workers)); }
            if let Some(v) = &f.version { a.push(format!("--kubernetes-version=v{v}")); }
            for (h, c) in &f.ports { a.push(format!("--ports=127.0.0.1:{h}:{c}")); }
            if f.metrics { a.push("--addons=metrics-server".into()); }
            (None, a)
        }
        _ => (None, args("start k8s")),
    }
}

fn shown(bin: &str, args: &[String]) -> String {
    let word = |a: &String| if a.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=./:,@".contains(&b)) { a.clone() } else { shq(a) };
    std::iter::once(bin.to_string()).chain(args.iter().map(word)).collect::<Vec<_>>().join(" ")
}

// ── what is there ────────────────────────────────────────────────────

/// Clusters among Docker's containers, by the labels each tool puts on its nodes
fn group(containers: &Value, orbstack: bool) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for c in containers.as_array().into_iter().flatten() {
        let l = &c["Labels"];
        let (tool, name, role) = if !l["io.x-k8s.kind.cluster"].is_null() { ("kind", l.str_of("io.x-k8s.kind.cluster"), l.str_of("io.x-k8s.kind.role")) }
            else if !l["k3d.cluster"].is_null() { ("k3d", l.str_of("k3d.cluster"), l.str_of("k3d.role")) }
            else if !l["mode.minikube.sigs.k8s.io"].is_null() { // the profile; name is the node's own (dev, dev-m02)
                let p = l.str_of("mode.minikube.sigs.k8s.io");
                ("minikube", p, if l["name.minikube.sigs.k8s.io"] == p { "control-plane" } else { "worker" })
            }
            else { continue };
        if name.is_empty() || name.starts_with('-') { continue; }
        let i = out.iter().position(|x| x["tool"] == tool && x["name"] == name).unwrap_or_else(|| {
            out.push(json!({ "tool": tool, "name": name, "context": context(tool, name), "nodes": 0, "up": 0, "total": 0, "ids": [], "api": [], "version": null, "createdAt": null }));
            out.len() - 1
        });
        let x = &mut out[i];
        let node = matches!(role, "control-plane" | "worker" | "server" | "agent");
        let up = c["State"] == "running";
        for (k, yes) in [("nodes", node), ("up", up), ("total", true)] { if yes { x[k] = json!(x[k].as_u64().unwrap_or(0) + 1); } }
        // control planes start first
        let ids = x["ids"].as_array_mut().unwrap();
        if matches!(role, "control-plane" | "server") { ids.insert(0, c["Id"].clone()); } else { ids.push(c["Id"].clone()); }
        for p in c["Ports"].as_array().into_iter().flatten() { // where the API is published on this Mac
            if [6443, 8443].iter().any(|n| p["PrivatePort"] == *n) && p["PublicPort"].is_u64() { x["api"].as_array_mut().unwrap().push(p["PublicPort"].clone()); }
        }
        for p in ["6443/tcp", "8443/tcp"].iter().flat_map(|k| c["Bind"][*k].as_array().into_iter().flatten()) { // the same from docker inspect, which knows it while stopped
            if let Some(n) = p.str_of("HostPort").parse::<u64>().ok().filter(|n| *n > 0) { x["api"].as_array_mut().unwrap().push(json!(n)); }
        }
        if node && x["version"].is_null() && tool != "minikube" {
            let tag = c.str_of("Image").split('@').next().unwrap_or("").rsplit(':').next().unwrap_or("");
            if tag.starts_with('v') { x["version"] = json!(tag.split("-k3s").next()); }
        }
        let at = c["Created"].as_i64().unwrap_or(0) * 1000;
        if x["createdAt"].as_i64().is_none_or(|t| at < t) { x["createdAt"] = json!(at); }
    }
    for x in &mut out { x["state"] = json!(if x["up"] == 0 { "stopped" } else if x["up"] == x["total"] { "running" } else { "partial" }); }
    if orbstack {
        let up = containers.as_array().into_iter().flatten().any(|c| c["State"] == "running" && !c["Labels"]["io.kubernetes.pod.name"].is_null());
        out.push(json!({ "tool": "orbstack", "name": "orbstack", "context": "orbstack", "nodes": 1, "state": if up { "running" } else { "stopped" } }));
    }
    out.sort_by_key(|x| (x["tool"] == "orbstack", -x["createdAt"].as_i64().unwrap_or(0)));
    out
}

/// Is Docker OrbStack's? /var/run/docker.sock is often a link to its socket.
fn orbstack(c: &Ctx) -> bool { std::fs::canonicalize(c.sources.containers.socket()).is_ok_and(|p| p.to_string_lossy().contains("/.orbstack/")) }

/// Does the kubeconfig's context of that name lead to this cluster, and not to another one named alike?
fn linked(cfg: &Value, x: &Value) -> bool {
    let Some(e) = Entry::of(cfg, x.str_of("context")) else { return false };
    let port = e.cluster["cluster"].str_of("server").trim_end_matches('/').rsplit(':').next().and_then(|p| p.parse::<u64>().ok());
    let api = x["api"].as_array().map(Vec::as_slice).unwrap_or_default(); // none while it's stopped
    kubecfg::local(&e.cluster) && (api.is_empty() || api.iter().any(|p| p.as_u64() == port))
}

/// The same, certain enough to delete the entry by: the port has to match. minikube takes a new one
/// on each start, but its keys sit in the profile's own folder.
/// Two engines can share a name and a port: `Env::vouched` tells those apart.
fn owns(cfg: &Value, x: &Value) -> bool {
    let key = Entry::of(cfg, x.str_of("context")).map(|e| e.user["user"].str_of("client-key").to_string()).unwrap_or_default();
    linked(cfg, x) && if x["tool"] == "minikube" { key.contains(&format!("/profiles/{}/", x.str_of("name"))) } else { x["api"].as_array().is_some_and(|a| !a.is_empty()) }
}

/// minikube keeps a profile per cluster, on whatever driver: a VM of that name isn't in Docker's list
fn minikube_profile(name: &str) -> bool {
    let root = std::env::var_os("MINIKUBE_HOME").map(PathBuf::from).unwrap_or_else(home);
    let root = if root.ends_with(".minikube") { root } else { root.join(".minikube") };
    root.join("profiles").join(name).exists()
}

fn port_busy(port: u16) -> bool {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    // a listener on every address lets 127.0.0.1 be bound too, so ask it first
    TcpStream::connect_timeout(&at, std::time::Duration::from_millis(300)).is_ok() || port >= 1024 && (TcpListener::bind(at).is_err() || TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_err())
}

/// One preflight line: ok, warn or bad, with what to do about it
fn check(id: &str, level: &str, text: impl Into<String>, fix: impl Into<String>) -> Value { json!({ "id": id, "level": level, "text": text.into(), "fix": fix.into() }) }

fn memory(f: &Form, info: &Value) -> Value {
    let gb = info["MemTotal"].as_f64().unwrap_or(0.0) / f64::from(1 << 30);
    let need = 2.0 + 0.5 * (f.servers + f.workers - 1) as f64;
    let has = format!("Docker has {gb:.1} GB of memory");
    let fix = "Give Docker more memory in its settings (OrbStack: System, Docker Desktop: Resources), or ask for fewer nodes.";
    if gb < 1.8 { check("memory", "bad", format!("{has}, too little for a cluster"), fix) }
    else if gb < need { check("memory", "warn", format!("{has}; this cluster is happier with {need:.1} GB"), fix) }
    else { check("memory", "ok", has, "") }
}

fn disk(free_gb: f64) -> Value {
    let has = format!("{free_gb:.0} GB free on this Mac");
    let fix = "The first cluster downloads 0.5 to 1.5 GB. Free some space in Hunt's Storage tab.";
    if free_gb < 3.0 { check("disk", "bad", format!("Only {free_gb:.1} GB free on this Mac"), fix) } else if free_gb < 8.0 { check("disk", "warn", has, fix) } else { check("disk", "ok", has, "") }
}

// ── one job at a time ────────────────────────────────────────────────

/// A step, and the words in the tool's output that say it began
type Steps = &'static [(&'static str, &'static [&'static str])];
const KIND_STEPS: Steps = &[("Download Kubernetes", &["Ensuring node image"]), ("Prepare the nodes", &["Preparing nodes", "Configuring the external load balancer", "Writing configuration"]), ("Start the control plane", &["Starting control-plane"]),
    ("Set up networking and storage", &["Installing CNI", "Installing StorageClass"]), ("Join the other nodes", &["Joining more control-plane", "Joining worker"]), ("Wait for the nodes", &["Waiting"])];
const K3D_STEPS: Steps = &[("Download Kubernetes", &["Prep:", "Pulling image"]), ("Prepare the nodes", &["Using the k3d-tools"]), ("Start the control plane", &["Starting servers"]),
    ("Join the other nodes", &["Starting agents"]), ("Set up networking", &["Starting helpers"]), ("Wait for the nodes", &["created successfully"])];
const MINIKUBE_STEPS: Steps = &[("Download Kubernetes", &["Pulling base image", "Downloading"]), ("Prepare the nodes", &["Creating docker container", "Restarting existing"]), ("Start Kubernetes", &["Preparing Kubernetes"]),
    ("Set up networking", &["Configuring"]), ("Join the other nodes", &["worker node"]), ("Check its parts", &["Verifying Kubernetes", "Enabled addons"]), ("Wait for the nodes", &["Done!"])];

struct Run { stop: watch::Sender<bool>, view: Mutex<Value>, steps: Steps }

impl Run {
    fn new(id: u64, op: &str, tool: &str, name: &str, steps: Steps, last: &[&str]) -> Arc<Run> {
        let labels: Vec<&str> = steps.iter().map(|s| s.0).chain(last.iter().copied()).collect();
        Arc::new(Run { stop: watch::channel(false).0, steps, view: Mutex::new(json!({ "id": id, "op": op, "tool": tool, "name": name, "context": context(tool, name), "state": "running", "steps": labels, "at": 0, "detail": "", "log": [], "startedAt": now_ms() })) })
    }
    fn set(&self, k: &str, v: Value) { self.view.lock().unwrap()[k] = v; }
    fn view(&self) -> Value { self.view.lock().unwrap().clone() }
    fn running(&self) -> bool { self.view.lock().unwrap()["state"] == "running" }
    fn stopped(&self) -> bool { *self.stop.borrow() }
    /// Go to a step by its label, never backwards
    fn step(&self, label: &str) {
        let mut v = self.view.lock().unwrap();
        let at = v["steps"].as_array().unwrap().iter().position(|s| s == label).unwrap_or(0) as u64;
        if v["at"].as_u64().unwrap_or(0) < at { v["at"] = json!(at); v["detail"] = json!(""); }
    }
    fn line(&self, raw: &str) {
        let l = clean(raw);
        if l.is_empty() { return; }
        if let Some(d) = percent(&l) {
            self.set("detail", json!(d));
            // the bar never ends its line, so the next message can sit right after it
            return if let Some(i) = l.find("* ") { self.line(&l[i..]) };
        }
        if let Some(s) = self.steps.iter().rev().find(|s| s.1.iter().any(|w| l.contains(w))) { self.step(s.0); }
        let mut v = self.view.lock().unwrap();
        let log = v["log"].as_array_mut().unwrap();
        log.push(json!(l));
        if log.len() > LOG { log.remove(0); }
    }
}

/// Output without colours, trailing spaces or a stray half-escape
fn clean(l: &str) -> String {
    let mut out = String::new();
    let mut it = l.chars();
    while let Some(c) = it.next() {
        if c == '\x1b' { if it.next() == Some('[') { for x in it.by_ref() { if x.is_ascii_alphabetic() { break; } } } }
        else if c == '\t' { out.push(' '); } else if !c.is_control() { out.push(c); }
    }
    out.trim_end().to_string()
}

/// minikube's download bar, as "443 MiB / 471 MiB"
fn percent(l: &str) -> Option<String> {
    let (_, r) = l.trim_start().strip_prefix("> ")?.split_once(": ")?;
    let mut w = r.split_whitespace();
    let (a, au, slash, b, bu) = (w.next()?, w.next()?, w.next()?, w.next()?, w.next()?);
    let whole = |n: &str| n.parse::<f64>().ok().map(|n| n.round());
    Some(if slash == "/" { format!("{} {au} of {} {bu}", whole(a)?, whole(b)?) } else { String::new() })
}

/// What a tool's failure means and what to do, from its own words
fn explain(log: &[String]) -> (String, String) {
    let marks = ["ERROR:", "FATA[", "X Exiting", "error:", "Error:", "ERRO["];
    let line = marks.iter().find_map(|m| log.iter().rev().find(|l| l.contains(m))).or(log.last()).cloned().unwrap_or_else(|| "It stopped without saying why".into());
    let mut line = line.trim_start_matches(|c: char| c == ' ' || c == '*').to_string();
    if let Some((_, r)) = line.split_once("] ").filter(|(l, _)| l.starts_with("FATA[") || l.starts_with("ERRO[")) { line = r.to_string(); }
    let line = line.trim_start_matches("ERROR: ").trim_start_matches("X ").chars().take(300).collect();
    let all = log.join("\n").to_lowercase();
    let has = |w: &[&str]| w.iter().any(|x| all.contains(x));
    let hint = if has(&["no space left on device"]) { "Docker's disk is full. Clean up in the Containers tab, or give Docker more disk in its settings." }
        else if has(&["port is already allocated", "address already in use", "ports are not available"]) { "Another program took a port this cluster needs. Pick another port, or stop that program in the Ports tab." }
        else if has(&["toomanyrequests", "rate limit"]) { "Docker Hub is limiting downloads from your network. Sign in with docker login, or try again later." }
        else if has(&["manifest unknown", "manifest for", "failed to resolve reference", "not found: manifest"]) { "There is no image for that Kubernetes version. Pick one from the list." }
        else if has(&["no such host", "tls handshake timeout", "i/o timeout", "network is unreachable", "connection reset"]) { "The download failed. Check your network or VPN, then try again." }
        else if has(&["cannot connect to the docker daemon", "docker daemon is not running", "is the docker daemon running"]) { "Docker stopped. Start it, then try again." }
        else if has(&["too many open files", "inotify"]) { "Docker's Linux ran out of file watchers. Stop another cluster, then try again." }
        else if has(&["oomkilled", "out of memory", "insufficient_memory", "rsrc_insufficient"]) { "Docker has too little memory or CPU for this. Give it more in its settings, or ask for fewer nodes." }
        else { "" };
    (line, hint.into())
}

/// Everything a job needs, copied out of the app so it can outlive the request
#[derive(Clone)]
struct Env { tool: &'static str, bin: String, name: String, kc: String, host: String, http: Docker, data: PathBuf, dir: Arc<tempfile::TempDir>, files: Vec<PathBuf> }

/// The Docker calls a job makes: `docker` on the same socket Hunt reads
#[derive(Clone)]
struct Docker { bin: String, host: String }
impl Docker {
    async fn list(&self) -> Result<Value, String> {
        let get = |args: Vec<String>| async move {
            let a: Vec<&str> = ["-H", &self.host].into_iter().chain(args.iter().map(String::as_str)).collect();
            let o = crate::util::run(&self.bin, &a, secs(60)).await;
            if o.code == 0 { Ok(o.stdout) } else { Err(format!("Docker didn't answer: {}", o.stderr.trim())) }
        };
        let ids = get(vec!["ps".into(), "-aq".into(), "--no-trunc".into()]).await?;
        if ids.trim().is_empty() { return Ok(json!([])); }
        let mut a: Vec<String> = ["inspect", "--type", "container", "--format", "{\"Id\":{{json .Id}},\"State\":{{json .State.Status}},\"Labels\":{{json .Config.Labels}},\"Bind\":{{json .HostConfig.PortBindings}}}"].map(String::from).to_vec();
        a.extend(ids.split_whitespace().map(String::from));
        Ok(Value::Array(get(a).await?.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()))
    }
    async fn all(&self, job: &Run, op: &str, ids: &[String]) -> Result<(), String> {
        let mut stop = job.stop.subscribe();
        for id in ids {
            let args = ["-H", &self.host, op, id];
            let o = tokio::select! { biased; _ = stop.wait_for(|s| *s) => return Err(String::new()), o = crate::util::run(&self.bin, &args, secs(120)) => o };
            if o.code != 0 { return Err(format!("docker {op} failed: {}", o.stderr.trim())); }
        }
        Ok(())
    }
}

impl Env {
    fn own(&self) -> PathBuf { self.dir.path().join(OWN) }
    fn vars(&self) -> Vec<(&'static str, String)> {
        vec![("KUBECONFIG", self.own().to_string_lossy().into_owned()), ("DOCKER_HOST", self.host.clone()), ("DOCKER_CONTEXT", String::new()), ("NO_COLOR", "1".into()), ("MINIKUBE_IN_STYLE", "false".into()), ("KIND_EXPERIMENTAL_PROVIDER", "docker".into())]
    }

    /// Run the tool, its output into the job. Cancel ends its whole process group.
    async fn exec(&self, job: &Arc<Run>, args: &[String], cancels: bool) -> Result<(), String> {
        job.line(&format!("$ {}", shown(self.bin.rsplit('/').next().unwrap_or(self.tool), args)));
        let mut cmd = tokio::process::Command::new(&self.bin); // on Linux, before this runs there: desktop::clean(cmd.as_std_mut())
        cmd.args(args).current_dir(self.dir.path()).env("PATH", search_path()).envs(self.vars())
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't run {}: {e}", self.tool))?;
        let group = child.id().unwrap_or(0) as i32;
        let reads = [tokio::spawn(drain(child.stdout.take().unwrap(), job.clone())), tokio::spawn(drain(child.stderr.take().unwrap(), job.clone()))];
        let mut stop = job.stop.subscribe();
        let halt = async { if !cancels || stop.wait_for(|s| *s).await.is_err() { std::future::pending::<()>().await } };
        let ended = tokio::select! {
            s = child.wait() => Some(s.map_err(|e| e.to_string())?),
            _ = halt => None,
            _ = tokio::time::sleep(LIMIT) => { job.line("ERROR: Hunt stopped it after 20 minutes"); None }
        };
        if ended.is_none() && group > 0 {
            // SAFETY: the group is this child's own (process_group(0)) and the child isn't reaped yet
            unsafe { libc::killpg(group, libc::SIGTERM); }
            if tokio::time::timeout(secs(4), child.wait()).await.is_err() { unsafe { libc::killpg(group, libc::SIGKILL); } let _ = child.wait().await; }
        }
        for r in reads { let _ = tokio::time::timeout(secs(2), r).await; }
        match ended { Some(s) if s.success() => Ok(()), _ => Err(String::new()) }
    }

    async fn ask(&self, bin: &str, args: &[&str], t: u64) -> Out {
        let vars = self.vars();
        let env: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
        run_env(bin, args, secs(t), &env).await
    }

    /// The cluster's own kubeconfig, written fresh into the run's folder
    async fn kubeconfig(&self) -> Result<Entry, String> {
        let args = match self.tool { "kind" => vec!["get", "kubeconfig", "--name", &self.name], "k3d" => vec!["kubeconfig", "get", &self.name], _ => vec![] };
        if !args.is_empty() {
            let o = self.ask(&self.bin, &args, 60).await;
            if o.code != 0 { return Err(format!("{} gave no kubeconfig: {}", self.tool, clean(o.stderr.trim()))); }
            write_private(&self.own(), &o.stdout).map_err(|e| e.to_string())?;
        } else if !self.own().exists() {
            let o = self.ask(&self.bin, &["update-context", "-p", &self.name], 60).await;
            if o.code != 0 { return Err(format!("minikube gave no kubeconfig: {}", clean(o.stderr.trim()))); }
        }
        let v = kubecfg::read(&self.kc, &self.own()).await.map_err(|e| e.msg)?;
        Entry::of(&v, &context(self.tool, &self.name)).ok_or_else(|| "The new cluster's kubeconfig has no context".into())
    }

    /// Is the context of this name in `cfg` this very cluster's, by its certificate authority?
    /// ponytail: a stopped one can't say, so there `owns` alone decides; read the authority from its container if that ever fools it
    async fn vouched(&self, cfg: &Value) -> bool {
        if self.tool == "minikube" { return true; }
        match (Entry::of(cfg, &context(self.tool, &self.name)), self.kubeconfig().await) {
            (Some(theirs), Ok(own)) => kubecfg::same_cluster(&theirs.cluster, &own.cluster),
            _ => true,
        }
    }

    /// Until every node says Ready, or five minutes
    async fn ready(&self, job: &Run, kubeconfig: Option<&Path>) -> Result<(), String> {
        let ctx = context(self.tool, &self.name);
        let from = now_ms();
        loop {
            if job.stopped() { return Err(String::new()); }
            let args = ["--context", &ctx, "get", "nodes", "-o", "json", "--request-timeout=5s"];
            let own = kubeconfig.map(|p| p.to_string_lossy().into_owned());
            let env: Vec<(&str, &str)> = own.iter().map(|p| ("KUBECONFIG", p.as_str())).collect();
            let o = run_env(&self.kc, &args, secs(15), &env).await;
            let v: Value = serde_json::from_str(&o.stdout).unwrap_or(Value::Null);
            let nodes = v["items"].as_array().cloned().unwrap_or_default();
            let up = nodes.iter().filter(|n| n["status"]["conditions"].as_array().is_some_and(|c| c.iter().any(|c| c["type"] == "Ready" && c["status"] == "True"))).count();
            if !nodes.is_empty() && up == nodes.len() { return Ok(()); }
            job.set("detail", json!(if nodes.is_empty() { "Waiting for the API".to_string() } else { format!("{up} of {} ready", nodes.len()) }));
            if now_ms() - from > 300_000 { return Err("The nodes weren't ready after 5 minutes".into()); }
            let mut stop = job.stop.subscribe();
            tokio::select! { _ = tokio::time::sleep(secs(2)) => {}, _ = stop.wait_for(|s| *s) => {} }
        }
    }

    async fn here(&self) -> Result<Option<Value>, String> { Ok(group(&self.http.list().await?, false).into_iter().find(|x| x["tool"] == self.tool && x["name"] == self.name)) }

    async fn save(&self, e: &Entry, default: bool) -> Result<(), String> {
        let all = kubecfg::merged(&self.kc, &self.files).await.map_err(|e| e.msg)?;
        // nothing is anyone's default yet: this one becomes it
        kubecfg::put(&self.kc, &self.files, &self.data, e, default || all.str_of("current-context").is_empty()).await.map_err(|e| e.msg)
    }

    /// An image as a file holding only this Mac's platform. A pulled image names every platform it exists
    /// for, and the nodes refuse one whose other layers were never downloaded (kind issue 3795).
    /// None on a Docker too old to pick a platform, which has no such images either.
    async fn image(&self, job: &Run, image: &str) -> Option<String> {
        let docker = |args: Vec<String>| async move { crate::util::run(&self.http.bin, &["-H", &self.host].into_iter().chain(args.iter().map(String::as_str)).collect::<Vec<_>>(), secs(300)).await };
        let arch = docker(vec!["version".into(), "--format".into(), "{{.Server.Arch}}".into()]).await.stdout;
        let tar = self.dir.path().join("image.tar").to_string_lossy().into_owned();
        let mut stop = job.stop.subscribe();
        tokio::select! { biased;
            _ = stop.wait_for(|s| *s) => None,
            o = docker(vec!["image".into(), "save".into(), "--platform".into(), format!("linux/{}", arch.trim()), "-o".into(), tar.clone(), image.into()]) => (o.code == 0).then_some(tar),
        }
    }

    async fn remove(&self, job: &Arc<Run>) -> Result<(), String> {
        let args: &[&str] = match self.tool { "kind" => &["delete", "cluster", "--name", &self.name], "k3d" => &["cluster", "delete", &self.name], _ => &["delete", "-p", &self.name] };
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let r = self.exec(job, &args, false).await;
        if self.here().await?.is_some() { return Err(r.err().filter(|e| !e.is_empty()).unwrap_or_else(|| format!("{} left some of its containers behind", self.tool))); }
        r.map_err(|e| if e.is_empty() { format!("{} deleted the nodes, then failed: {}", self.tool, explain(&log_of(job)).0) } else { e })
    }

    async fn create(&self, job: &Arc<Run>, f: &Form, file: Option<String>, args: Vec<String>) -> Result<(), String> {
        if let Some(y) = file { write_private(&self.dir.path().join(FILE), &y).map_err(|e| e.to_string())?; }
        self.exec(job, &args, true).await?;
        job.step("Wait for the nodes");
        let e = self.kubeconfig().await?;
        self.ready(job, Some(&self.own())).await?;
        if job.stopped() { return Err(String::new()); }
        job.step(SAVE);
        self.save(&e, f.default).await
    }

    /// OrbStack writes ~/.kube/config itself and may make its cluster current: put the user's choice back
    async fn orbstack(&self, job: &Arc<Run>, default: bool) -> Result<(), String> {
        let before = kubecfg::merged(&self.kc, &self.files).await.map_err(|e| e.msg)?;
        for p in self.files.iter().filter(|p| p.exists()) {
            let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
            crate::sources::jobs::backup_in(&self.data.join("kube-backup"), "before-orbstack", &bytes).map_err(|e| e.msg)?;
        }
        let r = async {
            self.exec(job, &["start".into(), "k8s".into()], true).await?;
            job.step("Wait for the nodes");
            self.ready(job, None).await
        }.await;
        if r.is_err() && job.stopped() { let _ = self.exec(job, &["stop".into(), "k8s".into()], false).await; }
        job.step(SAVE);
        let (was, now) = (before.str_of("current-context"), kubecfg::merged(&self.kc, &self.files).await.map_err(|e| e.msg)?);
        // undo only OrbStack's own switch: one made in a terminal meanwhile stands
        let want = if default && r.is_ok() { "orbstack" } else if now["current-context"] == "orbstack" { was } else { "" };
        if !want.is_empty() && now.str_of("current-context") != want { kubecfg::set_default(&self.kc, &self.files, &self.data, want).await.map_err(|e| e.msg)?; }
        r
    }
}

const SAVE: &str = "Add it to your kubeconfig";

fn write_private(p: &Path, text: &str) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)?.write_all(text.as_bytes())
}

/// Lines as they come. A download bar never ends its line, so it is cut at each "    > ".
async fn drain(mut r: impl AsyncRead + Unpin, job: Arc<Run>) {
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
    while let Ok(n) = r.read(&mut chunk).await {
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        while let Some(i) = buf.iter().position(|b| *b == b'\n' || *b == b'\r').or_else(|| buf.windows(6).skip(1).position(|w| w == b"    > ").map(|i| i + 1)) {
            let line: Vec<u8> = buf.drain(..i).collect();
            if matches!(buf.first(), Some(b'\n' | b'\r')) { buf.remove(0); }
            job.line(&String::from_utf8_lossy(&line));
        }
        if buf.len() > 64 << 10 { buf.clear(); }
    }
    job.line(&String::from_utf8_lossy(&buf));
}

/// Gives the slot back when a request ends before its job starts: a bad check, or a page that left mid-check
struct Held<'a>(&'a Clusters, bool);
impl Drop for Held<'_> { fn drop(&mut self) { if self.1 { *self.0.job.lock().unwrap() = None; } } }

#[derive(Default)]
pub struct Clusters { job: Mutex<Option<Arc<Run>>>, seq: std::sync::atomic::AtomicU64 }

impl Clusters {
    fn view(&self) -> Value { self.job.lock().unwrap().as_ref().map_or(Value::Null, |j| j.view()) }

    /// Take the only slot, or say what holds it
    fn begin(&self, op: &str, tool: &str, name: &str, steps: Steps, last: &[&str]) -> ApiResult<Arc<Run>> {
        let mut slot = self.job.lock().unwrap();
        if let Some(j) = slot.as_ref().filter(|j| j.running()) {
            let v = j.view();
            return Err(ApiErr::new(409, format!("Hunt is still busy with {}. Wait for it, or cancel it.", v.str_of("name"))));
        }
        let id = self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let j = Run::new(id, op, tool, name, steps, last);
        *slot = Some(j.clone());
        Ok(j)
    }

    async fn containers(&self, c: &Ctx) -> ApiResult<Value> { c.sources.containers.call("GET", "/containers/json?all=1", 20).await }

    async fn env(&self, k: &K8s, c: &Ctx, tool: &str, name: &str) -> ApiResult<Env> {
        let tool = *TOOLS.iter().chain(&["orbstack"]).find(|t| **t == tool).ok_or_else(|| bad("Unknown cluster tool"))?;
        let bin = find_bin(if tool == "orbstack" { "orbctl" } else { tool }).ok_or_else(|| bad(format!("{tool} isn't installed. Install it with brew install {tool}, then try again.")))?;
        c.sources.containers.call("GET", "/_ping", 10).await?; // connects, so the socket is known
        let host = format!("unix://{}", c.sources.containers.socket());
        Ok(Env {
            tool, bin, name: name.into(), http: Docker { bin: find_bin("docker").ok_or_else(|| bad("The docker command isn't installed"))?, host: host.clone() }, host,
            kc: k.kubectl().ok_or_else(|| bad("kubectl isn't installed. Install it with brew install kubectl, then try again."))?, data: c.data.clone(), files: kubeconfigs(),
            dir: Arc::new(tempfile::Builder::new().prefix("hunt-cluster").tempdir().map_err(|e| ApiErr::new(500, format!("Couldn't make a temporary folder: {e}")))?),
        })
    }

    /// Clusters, tools and the engine, read once per ask
    async fn overview(&self, k: &K8s, c: &Ctx) -> ApiResult<Value> {
        let (info, list) = tokio::join!(c.sources.containers.call("GET", "/info", 20), self.containers(c));
        let orb = orbstack(c) && find_bin("orbctl").is_some();
        let list = if info.is_ok() { list? } else { Value::Null }; // no Docker is a state, no list from it an error
        let mut clusters = group(&list, orb);
        let kc = k.kubectl();
        let cfg = match &kc { Some(kc) => kubecfg::merged(kc, &kubeconfigs()).await.unwrap_or_default(), None => Value::Null };
        for x in &mut clusters {
            x["linked"] = json!(linked(&cfg, x));
            for private in ["ids", "api"] { x.as_object_mut().unwrap().remove(private); }
        }
        let mut tools = serde_json::Map::new();
        for t in TOOLS { tools.insert(t.into(), json!(find_bin(t).is_some())); }
        tools.insert("orbstack".into(), json!(orb));
        Ok(json!({
            "clusters": clusters, "tools": tools, "kubectl": kc.is_some(), "brew": find_bin("brew").is_some(), "job": self.view(),
            "engine": info.as_ref().ok().map(|i| json!({ "name": i["OperatingSystem"], "memory": i["MemTotal"], "cpus": i["NCPU"] })),
            "current": cfg["current-context"], "versions": { "kind": KIND.map(|k| k.0), "k3d": K3S, "minikube": KIND.map(|k| k.0) },
        }))
    }

    async fn checks(&self, k: &K8s, c: &Ctx, f: &Form) -> Vec<Value> {
        let mut out = vec![];
        let info = c.sources.containers.call("GET", "/info", 20).await;
        let label = if f.tool == "orbstack" { "orbctl" } else { f.tool };
        out.push(match &info {
            Ok(i) => check("docker", "ok", format!("{} is running", Some(i.str_of("OperatingSystem")).filter(|s| !s.is_empty()).unwrap_or("Docker")), ""),
            Err(_) => check("docker", "bad", "Docker isn't running", "Start OrbStack or Docker Desktop, then check again."),
        });
        if info.is_ok() && find_bin("docker").is_none() { out.push(check("docker-cli", "bad", "The docker command isn't installed", "Install it with brew install docker, then check again.")); }
        for (bin, what) in [(label, "makes the cluster"), ("kubectl", "talks to it")] {
            out.push(if find_bin(bin).is_some() { check(bin, "ok", format!("{bin} is installed"), "") } else { check(bin, "bad", format!("{bin} isn't installed"), format!("It {what}. Install it with Homebrew, then check again.")) });
        }
        let Ok(info) = info else { return out };
        if f.tool == "orbstack" {
            if !kubeconfigs().contains(&home().join(".kube/config")) { out.push(check("kubeconfig", "bad", "Your KUBECONFIG leaves out ~/.kube/config", "That is the file OrbStack writes to. Add it to KUBECONFIG, or make a kind cluster.")); }
            // off beforehand, by OrbStack's own word, is also what lets a cancelled start turn it off again
            let on = match find_bin("orbctl") { Some(b) => crate::util::run(&b, &["config", "get", "k8s.enable"], secs(10)).await.stdout, None => String::new() };
            match on.trim() {
                "false" if orbstack(c) => {}
                "true" => out.push(check("name", "bad", "OrbStack's Kubernetes is already on", "Pick the orbstack context to open it.")),
                _ => out.push(check("name", "bad", "Couldn't tell whether OrbStack's Kubernetes is on", "Check that Hunt is using OrbStack, then try again.")),
            }
            return out;
        }
        out.push(memory(f, &info));
        if f.tool == "minikube" && info["NCPU"].as_u64().is_some_and(|n| n < 2) { out.push(check("cpu", "bad", "minikube needs 2 CPUs and Docker has 1", "Give Docker more CPUs in its settings.")); }
        if let Some((_, free)) = crate::sys::disk(&home().to_string_lossy()) { out.push(disk(free / 1024.0)); }
        out.push(self.name_check(k, c, f).await);
        let ports: Vec<u16> = f.ports.iter().map(|p| p.0).collect();
        if f.config.is_none() && !ports.is_empty() {
            let busy = tokio::task::spawn_blocking(move || ports.into_iter().filter(|p| port_busy(*p)).map(|p| p.to_string()).collect::<Vec<_>>()).await.unwrap_or_default();
            out.push(match busy.len() { 0 => check("ports", "ok", "The ports are free", ""), n => check("ports", "bad", format!("Port{} {} {} in use", if n > 1 { "s" } else { "" }, busy.join(", "), if n > 1 { "are" } else { "is" }), "Pick another port on this Mac, or stop what uses it in the Ports tab.") });
        }
        if f.ingress && f.config.is_none() && !f.ports.iter().any(|p| p.1 == 80) { out.push(check("ingress", "warn", "No port reaches the ingress", "Map a port on this Mac to port 80 to open it in a browser.")); }
        out
    }

    /// A name nothing else uses: not a cluster, a container, a minikube profile or anything in the kubeconfig.
    /// Cleanup deletes by name, so this is what makes a failed run safe to clean.
    async fn name_check(&self, k: &K8s, c: &Ctx, f: &Form) -> Value {
        let ctx = context(f.tool, &f.name);
        let taken = |what: String| check("name", "bad", what, "Pick another name.");
        let list = match self.containers(c).await { Ok(l) => l, Err(e) => return check("name", "bad", format!("Couldn't list your clusters: {}", e.msg), "Check that Docker is running.") };
        if let Some(x) = group(&list, false).iter().find(|x| x["name"] == f.name) { return taken(format!("There is already a {} cluster named {}", x.str_of("tool"), f.name)); }
        let boxes = [f.name.clone(), format!("{}-control-plane", f.name), format!("k3d-{}-server-0", f.name)];
        if let Some(b) = list.as_array().into_iter().flatten().flat_map(|c| c["Names"].as_array().cloned().unwrap_or_default()).filter_map(|n| n.as_str().map(|n| n.trim_start_matches('/').to_string())).find(|n| boxes.contains(n)) { return taken(format!("There is already a container named {b}")); }
        if f.tool == "minikube" && minikube_profile(&f.name) { return taken(format!("minikube already has a profile named {}", f.name)); }
        let Some(kc) = k.kubectl() else { return check("name", "ok", format!("{} is free", f.name), "") };
        if let Err(e) = kubecfg::editable(&kc, &kubeconfigs()).await { return check("kubeconfig", "bad", e.msg, "Fix that file first, so Hunt can add the cluster to it."); }
        match kubecfg::merged(&kc, &kubeconfigs()).await {
            Err(e) => check("name", "bad", e.msg, "Fix your kubeconfig first, so Hunt can add the cluster to it."),
            Ok(v) if ["contexts", "clusters", "users"].iter().any(|l| v[*l].as_array().is_some_and(|a| a.iter().any(|x| x["name"] == ctx))) => taken(format!("Your kubeconfig already has {ctx}")),
            Ok(_) => check("name", "ok", format!("The name {} is free", f.name), ""),
        }
    }

    pub async fn action(&self, k: &K8s, c: &Ctx, name: &str, p: &Value) -> ApiResult<Value> {
        source_action! { name;
            "clusters" => self.overview(k, c).await,
            // what would run, and whether it can
            "clusterPlan" => {
                let f = match form(p) { Ok(f) => f, Err(e) => return Ok(json!({ "checks": [check("form", "bad", e.msg, "")], "ok": false })) };
                let (file, args) = plan(&f);
                let checks = self.checks(k, c, &f).await;
                let target = kubecfg::target(&kubeconfigs()).map(|p| p.to_string_lossy().into_owned());
                Ok(json!({ "command": shown(if f.tool == "orbstack" { "orbctl" } else { f.tool }, &args), "config": file, "context": context(f.tool, &f.name), "kubeconfig": target,
                    "ok": !checks.iter().any(|x| x["level"] == "bad"), "checks": checks }))
            }
            "clusterCreate" => {
                let f = form(p)?;
                let (steps, last): (Steps, &[&str]) = match f.tool { "kind" => (KIND_STEPS, &[SAVE]), "k3d" => (K3D_STEPS, &[SAVE]), "minikube" => (MINIKUBE_STEPS, &[SAVE]), _ => (&[("Start Kubernetes", &[])], &["Wait for the nodes", SAVE]) };
                let job = self.begin("create", f.tool, &f.name, steps, last)?;
                if f.config.is_none() && f.servers + f.workers == 1 { job.view.lock().unwrap()["steps"].as_array_mut().unwrap().retain(|s| s != "Join the other nodes"); }
                // the slot is held while checking, so two clicks can't both find the name free
                let mut held = Held(self, true);
                if let Some(x) = self.checks(k, c, &f).await.iter().find(|x| x["level"] == "bad") { return Err(bad(format!("{}. {}", x.str_of("text"), x.str_of("fix")))); }
                let env = self.env(k, c, f.tool, &f.name).await?;
                held.1 = false;
                let (file, args) = plan(&f);
                tokio::spawn(work(job.clone(), move |job| async move {
                    let r = if f.tool == "orbstack" { env.orbstack(&job, f.default).await } else { env.create(&job, &f, file, args).await };
                    if r.is_err() && f.tool != "orbstack" {
                        // the name was free when this began, so everything under it now is this run's, unless someone took it since
                        let log = log_of(&job);
                        if someone_elses(&log) { return r; }
                        if job.stopped() { job.set("detail", json!("Cleaning up")); }
                        let why = r.as_ref().err().filter(|e| !e.is_empty()).cloned().map(|e| (e, String::new())).unwrap_or_else(|| explain(&log));
                        job.set("error", json!(why.0));
                        job.set("hint", json!(why.1));
                        if let Err(e) = env.remove(&job).await { job.set("left", json!(e)); }
                    }
                    r
                }));
                Ok(job.view())
            }
            "clusterJob" => Ok(json!({ "job": self.view() })),
            "clusterCancel" => {
                let job = self.job.lock().unwrap().clone().filter(|j| j.running() && j.view()["id"] == p["id"]).ok_or_else(|| ApiErr::gone("Nothing is running"))?;
                job.stop.send_replace(true);
                Ok(json!({}))
            }
            "clusterStart" | "clusterStop" | "clusterDelete" | "clusterLink" | "clusterLoad" => self.manage(k, c, name, p).await,
        }
    }

    /// One of the clusters Docker lists right now, never a name from the kubeconfig
    async fn manage(&self, k: &K8s, c: &Ctx, op: &str, p: &Value) -> ApiResult<Value> {
        let orb = p["tool"] == "orbstack";
        let list = group(&self.containers(c).await?, orbstack(c));
        let it = list.iter().find(|x| x["tool"] == p["tool"] && x["name"] == p["name"]).cloned().ok_or_else(|| ApiErr::gone("That cluster is gone"))?;
        let (tool, name) = (it.str_of("tool").to_string(), it.str_of("name").to_string());
        if op == "clusterDelete" && (orb || p["confirm"] != name) { return Err(bad("Type the cluster's name to delete it")); }
        let image = p.str_of("image").trim().to_string();
        if op == "clusterLoad" {
            if orb { return Err(bad("OrbStack's cluster already sees every local image")); }
            if image.is_empty() || image.starts_with('-') || image.len() > 300 { return Err(bad("Name an image, like my-app:latest")); }
            c.sources.containers.call("GET", &format!("/images/{}/json", encode(&image)), 20).await.map_err(|_| ApiErr::gone(format!("There is no local image named {image}")))?;
        }
        let steps: &[&str] = match op { "clusterStart" => &["Start the nodes", "Wait for the nodes", SAVE], "clusterStop" => &["Stop the nodes"], "clusterDelete" => &["Delete the cluster", "Tidy your kubeconfig"], "clusterLink" => &[SAVE], _ => &["Copy the image to the nodes"] };
        let env = self.env(k, c, &tool, &name).await?;
        let job = self.begin(op.trim_start_matches("cluster").to_lowercase().as_str(), &tool, &name, &[], steps)?;
        let op = op.to_string();
        let ids: Vec<String> = it["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(String::from)).collect();
        tokio::spawn(work(job.clone(), move |job| async move {
            let args = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
            let n = env.name.as_str();
            match op.as_str() {
                "clusterStart" if env.tool == "orbstack" => env.orbstack(&job, false).await,
                "clusterStart" => {
                    match env.tool {
                        "kind" => env.http.all(&job, "start", &ids).await?,
                        "k3d" => env.exec(&job, &args(&["cluster", "start", n, "--wait", "--timeout", "300s"]), true).await?,
                        _ => env.exec(&job, &args(&["start", "-p", n, "--keep-context", "--interactive=false"]), true).await?,
                    }
                    job.step("Wait for the nodes");
                    let e = env.kubeconfig().await?;
                    env.ready(&job, Some(&env.own())).await?;
                    job.step(SAVE); // minikube's port changes on every start
                    env.save(&e, false).await
                }
                "clusterStop" => match env.tool {
                    "kind" => env.http.all(&job, "stop", &ids).await,
                    "k3d" => env.exec(&job, &args(&["cluster", "stop", n]), true).await,
                    "orbstack" => env.exec(&job, &args(&["stop", "k8s"]), true).await,
                    _ => env.exec(&job, &args(&["stop", "-p", n]), true).await,
                },
                "clusterDelete" => {
                    // asked before it's gone: is the context of that name this cluster's, or one that only shares it?
                    let cfg = kubecfg::merged(&env.kc, &env.files).await.map_err(|e| e.msg)?;
                    let mine = env.here().await?.is_some_and(|x| owns(&cfg, &x)) && env.vouched(&cfg).await;
                    env.remove(&job).await?;
                    job.step("Tidy your kubeconfig");
                    // a terminal may have linked the name to something else meanwhile
                    let now = kubecfg::merged(&env.kc, &env.files).await.map_err(|e| e.msg)?;
                    let entry = |v: &Value| Entry::of(v, &context(env.tool, n));
                    if !mine || entry(&now) != entry(&cfg) { job.set("kept", json!(entry(&now).is_some())); return Ok(()); }
                    kubecfg::remove(&env.kc, &env.files, &env.data, &context(env.tool, n)).await.map_err(|e| format!("The cluster is deleted, but its context stayed. {}", e.msg))
                }
                "clusterLink" => { let e = env.kubeconfig().await?; env.save(&e, false).await }
                _ => {
                    let file = env.image(&job, &image).await;
                    if job.stopped() { return Err(String::new()); }
                    let from = file.as_deref().unwrap_or(&image);
                    env.exec(&job, &match env.tool {
                        "kind" => args(&["load", if file.is_some() { "image-archive" } else { "docker-image" }, from, "--name", n]),
                        "k3d" => args(&["image", "import", from, "-c", n]),
                        _ => args(&["image", "load", from, "-p", n]),
                    }, true).await
                }
            }
        }));
        Ok(json!({ "job": self.view() }))
    }

    /// `brew install` for a tool a cluster needs, in Hunt's terminal
    pub fn install(p: &Value) -> ApiResult<crate::sources::TermSpec> {
        let formula = *TOOLS.iter().chain(&["kubectl"]).find(|t| p["install"] == **t).ok_or_else(|| bad("Unknown tool"))?;
        let brew = find_bin("brew").ok_or_else(|| bad("Homebrew isn't installed. Get it from brew.sh first."))?;
        Ok(crate::sources::TermSpec { file: brew, args: vec!["install".into(), formula.into()], keep: true, ..Default::default() })
    }
}

/// A create that failed because the name was taken: what is there isn't ours to clean up
fn someone_elses(log: &[String]) -> bool { log.iter().any(|l| l.contains("already exist") && l.contains("cluster") || l.contains("is already in use by container")) }

fn log_of(job: &Run) -> Vec<String> { job.view()["log"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect() }

/// Run a job to its end and write how it went. An empty error means the tool's own output says why.
async fn work<F: Future<Output = Result<(), String>> + Send + 'static>(job: Arc<Run>, f: impl FnOnce(Arc<Run>) -> F) {
    // its own task, so a panic ends the job instead of leaving it running for good
    let r = tokio::spawn(f(job.clone())).await.unwrap_or_else(|_| Err("Hunt hit a bug while doing this".into()));
    let log = log_of(&job);
    let mut v = job.view.lock().unwrap();
    v["endedAt"] = json!(now_ms());
    v["detail"] = json!("");
    match r {
        Ok(()) => { v["at"] = json!(v["steps"].as_array().map_or(0, Vec::len)); v["state"] = json!("done"); }
        Err(_) if *job.stop.borrow() => v["state"] = json!("cancelled"),
        Err(e) => {
            if v["error"].is_null() {
                let (line, hint) = if e.is_empty() { explain(&log) } else { (e, String::new()) };
                v["error"] = json!(line);
                v["hint"] = json!(hint);
            }
            v["state"] = json!("failed");
        }
    }
}

/// Demo mode: made-up clusters, and a real plan with nothing checked
pub fn demo() -> Value {
    json!({
        "clusters": [
            { "tool": "kind", "name": "dev", "context": "kind-dev", "nodes": 1, "up": 1, "total": 1, "state": "running", "version": "v1.37.0", "linked": true, "createdAt": now_ms() - 9 * 86_400_000 },
            { "tool": "k3d", "name": "shop-preview", "context": "k3d-shop-preview", "nodes": 3, "up": 0, "total": 4, "state": "stopped", "version": "v1.35.5", "linked": true, "createdAt": now_ms() - 21 * 86_400_000 }],
        "tools": { "kind": true, "k3d": true, "minikube": false, "orbstack": true }, "kubectl": true, "brew": true, "job": null, "current": "prod",
        "engine": { "name": "OrbStack", "memory": 16_i64 << 30, "cpus": 8 }, "versions": { "kind": KIND.map(|k| k.0), "k3d": K3S, "minikube": KIND.map(|k| k.0) },
    })
}
pub fn demo_plan(p: &Value) -> ApiResult<Value> {
    let f = match form(p) { Ok(f) => f, Err(e) => return Ok(json!({ "checks": [check("form", "bad", e.msg, "")], "ok": false })) };
    let (file, args) = plan(&f);
    Ok(json!({ "command": shown(if f.tool == "orbstack" { "orbctl" } else { f.tool }, &args), "config": file, "context": context(f.tool, &f.name), "kubeconfig": "~/.kube/config", "ok": true,
        "checks": [check("docker", "ok", "OrbStack is running", ""), memory(&f, &json!({ "MemTotal": 16_i64 << 30 })), disk(212.0), check("name", "ok", format!("The name {} is free", f.name), "")] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(p: Value) -> Form { form(&p).unwrap() }

    #[test]
    fn forms_are_checked_before_anything_runs() {
        for p in [json!({}), json!({ "tool": "rm", "name": "a" }), json!({ "tool": "kind", "name": "-x" }), json!({ "tool": "kind", "name": "A b" }), json!({ "tool": "kind", "name": "a".repeat(33) }),
            json!({ "tool": "kind", "name": "a", "version": "latest; rm" }), json!({ "tool": "kind", "name": "a", "servers": 2 }), json!({ "tool": "kind", "name": "a", "workers": 10 }),
            json!({ "tool": "kind", "name": "a", "ports": [{ "host": 70000, "node": 80 }] }), json!({ "tool": "k3d", "name": "a", "ports": [{ "host": 80, "node": 80 }, { "host": 80, "node": 81 }] })] {
            assert!(form(&p).is_err(), "{p}");
        }
    }

    #[test]
    fn plans_say_exactly_what_runs() {
        let (y, a) = plan(&ok(json!({ "tool": "kind", "name": "dev" })));
        assert_eq!(y.unwrap(), "kind: Cluster\napiVersion: kind.x-k8s.io/v1alpha4\nnodes:\n- role: control-plane\n");
        assert_eq!(shown("kind", &a), "kind create cluster --name dev --config cluster.yaml --kubeconfig new.kubeconfig --wait 5m");
        let y = plan(&ok(json!({ "tool": "kind", "name": "dev", "version": "v1.36.4", "workers": 1, "ports": [{ "host": 8080, "node": 30080 }] }))).0.unwrap();
        assert!(y.contains("- role: control-plane\n  image: kindest/node:v1.36.4@sha256:099e") && y.contains("- hostPort: 8080\n    containerPort: 30080\n    listenAddress: 127.0.0.1\n- role: worker\n  image:"), "{y}");
        let (y, a) = plan(&ok(json!({ "tool": "k3d", "name": "dev", "servers": 3, "workers": 2, "version": "1.36.8", "ingress": true, "ports": [{ "host": 8080, "node": 80 }] })));
        let y = y.unwrap();
        assert!(y.contains("servers: 3\nagents: 2\nimage: rancher/k3s:v1.36.8-k3s1") && y.contains("- port: 127.0.0.1:8080:80") && !y.contains("traefik"), "{y}");
        assert!(a.contains(&"--kubeconfig-update-default=false".to_string()) && a.contains(&"--kubeconfig-switch-context=false".to_string()));
        let (y, a) = plan(&ok(json!({ "tool": "minikube", "name": "dev", "servers": 3, "workers": 1, "metrics": true })));
        assert!(y.is_none() && a.contains(&"--keep-context".to_string()) && a.ends_with(&["--ha".into(), "--nodes=4".into(), "--addons=metrics-server".into()]), "{a:?}");
        assert_eq!(plan(&ok(json!({ "tool": "kind", "name": "dev", "workers": 5, "config": "mine" }))).0.unwrap(), "mine", "your own config runs as written");
    }

    #[test]
    fn clusters_come_from_docker_labels_only() {
        let l = group(&json!([
            { "Id": "w", "State": "exited", "Created": 20, "Image": "kindest/node:v1.37.0@sha256:a", "Labels": { "io.x-k8s.kind.cluster": "dev", "io.x-k8s.kind.role": "worker" } },
            { "Id": "c", "State": "running", "Created": 10, "Image": "kindest/node:v1.37.0@sha256:a", "Ports": [{ "PrivatePort": 6443, "PublicPort": 60905 }], "Labels": { "io.x-k8s.kind.cluster": "dev", "io.x-k8s.kind.role": "control-plane" } },
            { "Id": "s", "State": "running", "Created": 30, "Image": "docker.io/rancher/k3s:v1.35.5-k3s1", "Labels": { "k3d.cluster": "dev", "k3d.role": "server", "k3d.cluster.token": "secret" } },
            { "Id": "l", "State": "running", "Created": 31, "Image": "k3d-proxy:5", "Labels": { "k3d.cluster": "dev", "k3d.role": "loadbalancer" } },
            { "Id": "m2", "State": "exited", "Created": 1, "Labels": { "mode.minikube.sigs.k8s.io": "mk", "name.minikube.sigs.k8s.io": "mk-m02" } },
            { "Id": "m1", "State": "exited", "Created": 1, "Labels": { "mode.minikube.sigs.k8s.io": "mk", "name.minikube.sigs.k8s.io": "mk" } },
            { "Id": "x", "State": "running", "Labels": { "com.docker.compose.project": "shop" } }]), false);
        assert_eq!(l.len(), 3);
        assert_eq!((l[2]["name"].as_str(), l[2]["nodes"].as_u64(), l[2]["ids"].clone(), l[2]["state"].as_str()), (Some("mk"), Some(2), json!(["m1", "m2"]), Some("stopped")), "one profile, two nodes");
        assert_eq!(l[1], json!({ "tool": "kind", "name": "dev", "context": "kind-dev", "nodes": 2, "up": 1, "total": 2, "ids": ["c", "w"], "api": [60905], "version": "v1.37.0", "createdAt": 10_000, "state": "partial" }));
        assert_eq!((l[0]["context"].as_str(), l[0]["nodes"].as_u64(), l[0]["version"].as_str(), l[0]["state"].as_str()), (Some("k3d-dev"), Some(1), Some("v1.35.5"), Some("running")));
        assert!(!json!(l).to_string().contains("secret"));
        let at = |server: &str| linked(&json!({ "contexts": [{ "name": "kind-dev", "context": { "cluster": "c", "user": "u" } }], "clusters": [{ "name": "c", "cluster": { "server": server } }], "users": [{ "name": "u", "user": {} }] }), &l[1]);
        assert!(at("https://127.0.0.1:60905") && !at("https://127.0.0.1:7000") && !at("https://prod.example.com:60905"), "a context that only shares the name isn't this cluster");
        let k = |api: Value, key: &str, tool: &str| owns(&json!({ "contexts": [{ "name": "x", "context": { "cluster": "c", "user": "u" } }], "clusters": [{ "name": "c", "cluster": { "server": "https://127.0.0.1:5" } }], "users": [{ "name": "u", "user": { "client-key": key } }] }), &json!({ "tool": tool, "name": "mk", "context": "x", "api": api }));
        assert!(k(json!([5]), "", "kind") && !k(json!([]), "", "kind") && !k(json!([6]), "", "kind"), "nothing is deleted on a guess");
        assert!(k(json!([]), "/u/.minikube/profiles/mk/client.key", "minikube") && !k(json!([]), "/u/.minikube/profiles/mk2/client.key", "minikube"));
        assert_eq!(group(&json!([{ "Id": "a", "State": "exited", "Labels": { "io.x-k8s.kind.cluster": "z", "io.x-k8s.kind.role": "control-plane" }, "Bind": { "6443/tcp": [{ "HostIp": "127.0.0.1", "HostPort": "60905" }] } }]), false)[0]["api"], json!([60905]));
    }

    #[test]
    fn output_moves_the_steps_and_failures_say_what_to_do() {
        let j = Run::new(1, "create", "kind", "dev", KIND_STEPS, &[SAVE]);
        j.line(" \u{1b}[32m✓\u{1b}[0m Ensuring node image (kindest/node:v1.37.0) ");
        j.line(" • Starting control-plane  ...");
        j.line(" ✓ Preparing nodes");
        assert_eq!((j.view()["at"].clone(), j.view()["log"][0].clone()), (json!(2), json!(" ✓ Ensuring node image (kindest/node:v1.37.0)")), "never backwards, no colours");
        j.line("    > gcr.io/k8s-minikube/kicbase:  442.64 MiB / 470.53 MiB  94.07% 7.91 MiB p/s");
        assert_eq!((j.view()["detail"].clone(), j.view()["log"].as_array().unwrap().len()), (json!("443 MiB of 471 MiB"), 3));
        let x = |l: &[&str]| explain(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let (e, h) = x(&["FATA[0012] Failed Cluster Start: write /x: no space left on device", "INFO[0013] rolled back"]);
        assert!(e == "Failed Cluster Start: write /x: no space left on device" && h.contains("disk is full"), "{e} / {h}");
        assert!(x(&["ERROR: failed to create cluster: Bind for 127.0.0.1:80 failed: port is already allocated"]).1.contains("port"));
        assert!(!x(&[]).0.is_empty());
    }

    #[tokio::test]
    async fn a_download_bar_without_line_ends_still_reads() {
        let j = Run::new(1, "create", "minikube", "dev", MINIKUBE_STEPS, &[]);
        drain(&b"* Pulling base image\n    > a/b:  1.00 MiB / 9.00 MiB  1% x    > a/b:  8.00 MiB / 9.00 MiB  88% x* Preparing Kubernetes v1"[..], j.clone()).await;
        assert_eq!((j.view()["detail"].clone(), j.view()["log"].clone()), (json!(""), json!(["* Pulling base image", "* Preparing Kubernetes v1"])));
    }

    // a stand-in tool: cancel ends it and everything it started, and the job says so
    #[tokio::test]
    async fn cancel_ends_the_whole_group() {
        let d = tempfile::tempdir().unwrap();
        let env = Env { tool: "kind", bin: "/bin/sh".into(), name: "dev".into(), kc: String::new(), host: String::new(), http: Docker { bin: String::new(), host: String::new() }, data: d.path().into(), dir: Arc::new(tempfile::tempdir().unwrap()), files: vec![] };
        let j = Run::new(1, "create", "kind", "dev", KIND_STEPS, &[]);
        let mark = d.path().join("late");
        let script = format!("echo Preparing nodes; (sleep 3; touch {}) & sleep 60", mark.display());
        let t = tokio::spawn(work(j.clone(), move |j| async move { env.exec(&j, &["-c".into(), script], true).await }));
        while j.view()["at"] != 1 { tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
        j.stop.send_replace(true);
        tokio::time::timeout(secs(10), t).await.expect("cancel returns").unwrap();
        assert_eq!(j.view()["state"], "cancelled");
        tokio::time::sleep(secs(4)).await;
        assert!(!mark.exists(), "its children are gone too");
    }

    #[test]
    fn a_taken_name_is_never_cleaned_up() {
        let x = |l: &str| someone_elses(&[l.to_string()]);
        assert!(x(r#"docker: Error response from daemon: Conflict. The container name "/dev-control-plane" is already in use by container "ab12"."#) && x("ERROR: node(s) already exist for a cluster with the name \"dev\""));
        assert!(!x("Bind for 127.0.0.1:80 failed: port is already allocated") && !x("listen tcp 0.0.0.0:80: bind: address already in use"));
    }

    // stand-ins for kind and kubectl: the tool says which authority is its cluster's
    #[tokio::test]
    async fn another_engines_twin_keeps_its_entry() {
        let d = tempfile::tempdir().unwrap();
        let cfg = |ca: &str| json!({ "contexts": [{ "name": "kind-dev", "context": { "cluster": "kind-dev", "user": "kind-dev" } }], "clusters": [{ "name": "kind-dev", "cluster": { "server": "https://127.0.0.1:6443", "certificate-authority-data": ca } }], "users": [{ "name": "kind-dev", "user": {} }] });
        let bin = |name: &str, body: String| { let p = d.path().join(name); std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap(); std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap(); p.to_string_lossy().into_owned() };
        let env = |kind: String| Env { tool: "kind", bin: kind, name: "dev".into(), kc: bin("kubectl", "cat \"$KUBECONFIG\"".into()), host: String::new(), http: Docker { bin: String::new(), host: String::new() }, data: d.path().into(), dir: Arc::new(tempfile::tempdir().unwrap()), files: vec![] };
        let up = env(bin("kind", format!("echo '{}'", cfg("QQ=="))));
        assert!(up.vouched(&cfg("QQ==")).await && !up.vouched(&cfg("Qg==")).await);
        assert!(env(bin("stopped", "exit 1".into())).vouched(&cfg("QQ==")).await, "one that can't answer is judged by its port");
    }

    #[tokio::test]
    async fn one_job_at_a_time() {
        let c = Clusters::default();
        let j = c.begin("create", "kind", "a", &[], &["x"]).unwrap();
        assert_eq!(c.begin("create", "kind", "b", &[], &["x"]).err().unwrap().status, 409);
        j.set("state", json!("done"));
        assert!(c.begin("create", "kind", "b", &[], &["x"]).is_ok());
        drop(Held(&c, true));
        assert!(c.begin("create", "kind", "c", &[], &["x"]).is_ok(), "a request that never started its job frees the slot");
    }

    #[test]
    fn a_used_port_is_seen_on_any_address() {
        for a in ["127.0.0.1:0", "0.0.0.0:0"] { let l = std::net::TcpListener::bind(a).unwrap(); assert!(port_busy(l.local_addr().unwrap().port()), "{a}"); }
    }
}
