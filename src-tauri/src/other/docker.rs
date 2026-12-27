//! Reaching Docker or Podman on Linux and Windows, for sources/containers.rs.
use super::*;

/// Where they listen when neither DOCKER_HOST nor the docker context says: Docker's places, then Podman's
#[cfg(target_os = "linux")]
fn sockets() -> Vec<String> {
    let h = home().to_string_lossy().into_owned();
    let run = std::env::var("XDG_RUNTIME_DIR").ok().filter(|r| !r.is_empty());
    let mine = |p: &str| run.iter().map(|r| format!("{r}/{p}")).collect::<Vec<_>>();
    [vec!["/var/run/docker.sock".into()], mine("docker.sock"), ["desktop", "run"].map(|d| format!("{h}/.docker/{d}/docker.sock")).to_vec(),
        vec![format!("{h}/.rd/docker.sock"), format!("{h}/.colima/default/docker.sock")], mine("podman/podman.sock"), vec!["/run/podman/podman.sock".into()]].concat()
}
#[cfg(windows)]
fn sockets() -> Vec<String> { ["docker_engine", "dockerDesktopLinuxEngine", "podman-machine-default"].map(|p| format!("//./pipe/{p}")).to_vec() }

const SCHEME: &str = if cfg!(windows) { "npipe://" } else { "unix://" };

/// What `docker -H` takes
pub(super) fn host(socket: &str) -> String { format!("{SCHEME}{socket}") }

/// The docker command, or Podman's, which takes the same arguments
pub(super) fn cli() -> Option<String> { find_bin("docker").or_else(|| find_bin("podman")) }

/// Why there is nothing to list. Someone who isn't in the docker group sees a socket that turns them away
pub(super) fn reason() -> &'static str {
    #[cfg(target_os = "linux")] // asked without connecting: see asleep
    if unsafe { libc::access(DOCKER.as_ptr(), libc::W_OK) } != 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied { return "Your user isn't allowed to use Docker"; }
    "Neither Docker nor Podman is running"
}

#[cfg(target_os = "linux")]
const DOCKER: &std::ffi::CStr = c"/var/run/docker.sock";

/// systemd keeps Docker's socket open while Docker is stopped, and starts it for whoever connects. Looking
/// must not start it, so this asks systemd first. Podman is left alone: its service comes and goes with each
/// caller by design, and starting it starts no containers
#[cfg(target_os = "linux")]
async fn asleep(socket: &str) -> bool {
    let real = |p: &str| std::fs::canonicalize(p).ok();
    if real(socket).is_none_or(|s| Some(s) != real(&DOCKER.to_string_lossy())) { return false; }
    match unit("docker_2eservice").await.as_deref() {
        Some("deactivating") => {} // it still runs, but a call it no longer takes would start it again
        Some("inactive" | "failed") => {
            // someone may run it by hand instead
            let pid = std::fs::read_to_string("/var/run/docker.pid").unwrap_or_default();
            if !pid.trim().is_empty() && std::fs::read_to_string(format!("/proc/{}/comm", pid.trim())).is_ok_and(|c| c.trim() == "dockerd") { return false; }
        }
        _ => return false, // running, or no systemd
    }
    unit("docker_2esocket").await.as_deref() == Some("active")
}
#[cfg(windows)]
async fn asleep(_: &str) -> bool { false }

/// What systemd says of a unit: active, inactive, deactivating... over D-Bus, so no program starts every few seconds
#[cfg(target_os = "linux")]
async fn unit(name: &str) -> Option<String> {
    static BUS: tokio::sync::OnceCell<zbus::Connection> = tokio::sync::OnceCell::const_new();
    let ask = async {
        let bus = BUS.get_or_try_init(zbus::Connection::system).await.ok()?;
        let path = format!("/org/freedesktop/systemd1/unit/{name}");
        let m = bus.call_method(Some("org.freedesktop.systemd1"), path.as_str(), Some("org.freedesktop.DBus.Properties"), "Get", &("org.freedesktop.systemd1.Unit", "ActiveState")).await.ok()?;
        m.body().deserialize::<zbus::zvariant::OwnedValue>().ok()?.try_into().ok()
    };
    tokio::time::timeout(secs(2), ask).await.ok()?
}

fn client(socket: &str) -> Option<reqwest::Client> {
    let b = reqwest::Client::builder().no_proxy();
    #[cfg(windows)]
    let b = b.windows_named_pipe(socket.replace('/', "\\"));
    #[cfg(not(windows))]
    let b = b.unix_socket(socket).tls_certs_only([]); // nothing on a socket is https, and looking for certificates fails where there are none
    b.build().ok()
}

/// A Windows pipe takes one new client at a time and tells the rest to come back in a moment
pub(super) async fn send(req: reqwest::RequestBuilder) -> reqwest::Result<reqwest::Response> {
    fn busy(e: &reqwest::Error) -> bool {
        const ERROR_PIPE_BUSY: i32 = 231;
        std::iter::successors(Some(e as &(dyn std::error::Error + 'static)), |e| e.source())
            .any(|e| e.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(ERROR_PIPE_BUSY)))
    }
    for _ in 0..100 {
        let Some(again) = req.try_clone().filter(|_| cfg!(windows)) else { break };
        match again.send().await { Err(e) if busy(&e) => tokio::time::sleep(Duration::from_millis(20)).await, r => return r }
    }
    req.send().await
}

/// A Windows container reports no system CPU time and counts its own in 100 ns steps. In the shape of a
/// Linux one, against the clock: 100% is one busy core, and memory is what it holds alone, like `docker stats`.
/// Podman gives the CPU time every program used as the system's, not the time there was: the clock there too
pub(super) fn stats(mut s: Value, podman: bool) -> Value {
    let mem = s["memory_stats"]["privateworkingset"].clone();
    let Some(read) = s["read"].as_str().and_then(parse_time).filter(|_| podman || mem.is_number()) else { return s };
    s["cpu_stats"]["system_cpu_usage"] = json!(read as f64 * 1e6);
    s["cpu_stats"]["online_cpus"] = json!(1);
    if podman { return s; }
    s["cpu_stats"]["cpu_usage"]["total_usage"] = json!(num(&s["cpu_stats"]["cpu_usage"]["total_usage"]) * 100.0);
    s["memory_stats"]["usage"] = mem;
    s
}

/// Podman's disk usage has an image's tag without its name, so the name comes from its list of images
pub(super) async fn tagged(conn: &Conn, mut d: Value) -> Value {
    let bare = |i: &Value| i["RepoTags"].as_array().into_iter().flatten().any(|t| t.as_str().is_some_and(|t| !t.contains(':')));
    if !d["Images"].as_array().is_some_and(|a| a.iter().any(bare)) { return d; }
    let (_, list) = api(conn, "GET", "/images/json", 30).await;
    let id = |i: &Value| i.str_of("Id").trim_start_matches("sha256:").to_string();
    let names: HashMap<String, &Value> = list.as_array().into_iter().flatten().map(|i| (id(i), i)).collect();
    for i in d["Images"].as_array_mut().into_iter().flatten() {
        let named = names.get(&id(i));
        i["RepoTags"] = named.map_or(Value::Null, |n| n["RepoTags"].clone());
        if let Some(n) = named { i["Id"] = n["Id"].clone(); } // spelled as its containers have it
    }
    d
}

impl Containers {
    /// DOCKER_HOST, then the active docker context, then the usual places: the first that answers.
    /// ponytail: sockets and pipes only, as on a Mac; a tcp:// or ssh:// host is passed over.
    pub(super) async fn connect(&self) -> Option<Conn> {
        let known = self.conn.lock().unwrap().clone().filter(|c| cfg!(windows) || Path::new(&c.socket).exists());
        if let Some(c) = known { if !asleep(&c.socket).await { return Some(c); } }
        *self.conn.lock().unwrap() = None;
        let mut host = std::env::var("DOCKER_HOST").unwrap_or_default();
        if host.is_empty() {
            if let Some(d) = find_bin("docker") { host = run(&d, &["context", "inspect", "--format", "{{.Endpoints.docker.Host}}"], secs(10)).await.stdout.trim().to_string(); }
        }
        for socket in host.strip_prefix(SCHEME).map(String::from).into_iter().chain(sockets()) {
            if !cfg!(windows) && !Path::new(&socket).exists() || asleep(&socket).await { continue; }
            let Some(http) = client(&socket) else { continue };
            let mut conn = Conn { socket, prefix: String::new(), http, podman: false };
            let (status, v) = request(&conn, "GET", "/version", 10).await;
            if status != 200 { continue; }
            conn.podman = v["Components"].as_array().into_iter().flatten().any(|c| c.str_of("Name").contains("Podman"));
            conn.prefix = prefix(v.str_of("ApiVersion"));
            *self.conn.lock().unwrap() = Some(conn.clone());
            return Some(conn);
        }
        None
    }
}

#[cfg(test)]
#[test]
fn a_windows_container_reads_like_a_linux_one() {
    let body = |at: &str, cpu: u64| stats(json!({ "read": at, "num_procs": 4, "cpu_stats": { "cpu_usage": { "total_usage": cpu } },
        "memory_stats": { "commitbytes": 9e9, "privateworkingset": 3 * 1048576 }, "networks": { "nat": { "rx_bytes": 0, "tx_bytes": 0 } } }), false);
    let first = rate(&body("2026-11-26T16:21:36.000000000Z", 10_000_000), None, 0).0;
    let u = rate(&body("2026-11-26T16:21:38.0000000Z", 25_000_000), first, 2000).1.unwrap(); // 1.5 s of CPU in 2 s
    assert!((u.cpu - 75.0).abs() < 0.01 && u.mem == 3.0 && u.limit == 0.0, "{u:?}");
    let linux = json!({ "read": "2026-11-26T16:21:36Z", "cpu_stats": { "system_cpu_usage": 5 }, "memory_stats": { "usage": 7 } });
    assert_eq!(stats(linux.clone(), false), linux);
    let podman = |at: &str, cpu: u64| stats(json!({ "read": at, "cpu_stats": { "cpu_usage": { "total_usage": cpu }, "system_cpu_usage": cpu, "online_cpus": 4 } }), true);
    let first = rate(&podman("2026-11-26T16:21:36Z", 1), None, 0).0;
    assert!((rate(&podman("2026-11-26T16:21:38Z", 1_000_000_001), first, 2000).1.unwrap().cpu - 50.0).abs() < 0.01);
}
